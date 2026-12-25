pub(super) mod chrome;
pub(super) mod display_clock;

mod options;
mod pointer;
mod recovery;
mod review;
#[cfg(feature = "hud-bench")] mod snapshot_window;
mod text_input;
mod toast;
mod view;

pub(super) use recovery::Recovery;

use std::{
	cell::{Cell, OnceCell},
	rc::Rc,
	sync::{Arc, atomic::Ordering},
	time::{Duration, Instant},
};

#[cfg(feature = "hud-bench")] use async_channel::Receiver;
use color_eyre::eyre::{self, Result};
#[cfg(feature = "hud-bench")] use gpui::{AsyncWindowContext, FutureExt as _, WeakEntity};
use gpui::{
	Context, EntityInputHandler, FocusHandle, KeyDownEvent, Keystroke, Pixels, Point, Task, Window,
};
use objc2::{
	Message,
	rc::Retained,
	runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSApplicationActivationOptions, NSPasteboard};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGDisplayBounds, CGImage, CGMainDisplayID};
use objc2_foundation::{NSActivityOptions, NSProcessInfo};

use crate::macos::{
	capture::{self, DesktopFrame, SnapshotSampler, StreamPurpose, WindowShape, window_image},
	center,
	editor::{self, RenderJob},
	export::{Delivery, Export, PngOptions, ScreenshotFormat},
	frame_effect::FrameEffect,
	hdr,
	material::Frame,
	ocr,
	platform::{self, hover},
	scroll::{self, Hint, ScrollFrames, ScrollImages},
	settings::{self, SelectionKeys},
	stream::LiveFeed,
};
use pointer::PendingPointer;
use review::{Finish, Review};
use rsnap_capture_core::{
	CaptureFrameSourceKind, CaptureMode, CaptureSessionCore, DisplayPointRect,
	FrozenOverlayEditStyle, FrozenSelectionTransformInput, GlobalPoint, GlobalRect, HostEffectKind,
	HostEvent, HostReport, HostRequest, RectPoints, RgbaExportImage, SessionConfig,
	ToolbarItemKind,
};

pub(super) struct Overlay {
	activity: Option<CaptureActivity>,
	presented: bool,
	display_clock: Option<Rc<display_clock::DisplayClock>>,
	capture_id: u64,
	window_id: u32,
	displayed: Rc<Cell<Option<CaptureMode>>>,
	ime: text_input::Composition,
	previous: Option<Retained<objc2_app_kit::NSRunningApplication>>,
	#[cfg(feature = "hud-bench")]
	live_task: Option<Task<()>>,
	live: Option<LiveFeed>,
	sampler: Option<SnapshotSampler>,
	core: CaptureSessionCore,
	frame: DesktopFrame,
	window_shape: Option<WindowShape>,
	focus: FocusHandle,
	editor: Option<super::editor::Editor>,
	review: Review,
	queued_export: Option<HostEffectKind>,
	style: FrozenOverlayEditStyle,
	size_drag: Option<(Pixels, f64)>,
	edit_task: Option<Task<()>>,
	undo_frames: Vec<(GlobalRect, Option<super::editor::Editor>)>,
	redo_frames: Vec<(GlobalRect, Option<super::editor::Editor>)>,
	source: CaptureFrameSourceKind,
	scroll: Option<super::scroll::ScrollCapture>,
	scroll_task: Option<Task<()>>,
	scroll_wait: Option<Duration>,
	transform: Option<FrozenSelectionTransformInput>,
	input: Option<platform::DragInput>,
	pending_pointer: Rc<PendingPointer>,
	material: Option<super::material::Material>,
	#[cfg(feature = "hud-bench")]
	halo_only: bool,
	selection_input: Option<(SelectionKeys, Recovery)>,
	#[cfg(feature = "hud-bench")]
	bench_backdrop: Option<snapshot_window::SnapshotWindow>,
	toolbar_above: bool,
	hud_hint: bool,
	hud_size: OnceCell<(f32, f32)>,
	display_top: f64,
	inward_handles: bool,
	busy: bool,
	pointer: Point<Pixels>,
}
impl Overlay {
	pub fn new(
		frame: DesktopFrame,
		previous: Option<Retained<objc2_app_kit::NSRunningApplication>>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> Self {
		let toolbar_above = platform::preference("toolbarPlacement").as_deref() == Some("top");
		let mut core = CaptureSessionCore::with_config(SessionConfig {
			prefers_toolbar_above_selection: toolbar_above,
			..Default::default()
		});

		core.enter_live();

		let _ = core.pop_host_request();
		let focus = cx.focus_handle();

		window.focus(&focus, cx);

		static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

		let capture_id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
		let window_id = platform::native_view(window)
			.and_then(|view| view.window())
			.expect("A macOS overlay needs an AppKit window")
			.windowNumber() as u32;
		let (hud_hint, inward_handles) = chrome::preferences();

		Self {
			activity: Some(CaptureActivity::begin()),
			presented: false,
			display_clock: None,
			ime: Default::default(),
			capture_id,
			window_id,
			displayed: Default::default(),
			previous,
			#[cfg(feature = "hud-bench")]
			live_task: None,
			live: None,
			sampler: None,
			core,
			frame,
			window_shape: None,
			input: None,
			pending_pointer: Default::default(),
			material: None,
			editor: None,
			review: Default::default(),
			queued_export: None,
			style: Default::default(),
			size_drag: None,
			edit_task: None,
			undo_frames: Vec::new(),
			redo_frames: Vec::new(),
			source: CaptureFrameSourceKind::Unknown,
			scroll: None,
			scroll_task: None,
			scroll_wait: None,
			transform: None,
			focus,
			selection_input: None,
			#[cfg(feature = "hud-bench")]
			bench_backdrop: None,
			#[cfg(feature = "hud-bench")]
			halo_only: false,
			toolbar_above,
			display_top: CGDisplayBounds(CGMainDisplayID()).size.height,
			hud_hint,
			hud_size: OnceCell::new(),
			inward_handles,
			busy: false,
			pointer: window.mouse_position(),
		}
	}

	pub(super) fn prepare_selection(
		&mut self,
		frame: DesktopFrame,
		input: Option<(SelectionKeys, Recovery)>,
	) {
		self.hud_size.take();

		self.sampler = SnapshotSampler::new(&frame);
		self.frame = frame;
		self.selection_input = input;
	}

	// The performance harness can measure the pointer halo without the sampler.
	fn shows_sampler(&self) -> bool {
		#[cfg(feature = "hud-bench")]
		{
			!self.halo_only
		}
		#[cfg(not(feature = "hud-bench"))]
		{
			true
		}
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn set_benchmark_source(&mut self, halo_only: bool, feed: Option<LiveFeed>) {
		self.halo_only = halo_only;
		self.live = feed;
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn benchmark_first_sample(
		&mut self,
		pixels: super::stream::ScreenPixels,
		cx: &mut Context<Self>,
	) {
		let view = &self.material.as_ref().expect("overlay material").foreground;

		assert!(view.displayed_sample().is_none());

		if self.live.is_none() {
			self.frame.pixels = Some(pixels);
			self.sampler = SnapshotSampler::new(&self.frame);
		}
		if self.halo_only {
			self.show_snapshot();

			assert!(view.isHidden());
		} else {
			self.refresh_sample(cx);

			assert!(view.displayed_sample().is_some());
		}
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn benchmark_rendered_color(&self) -> Option<rsnap_capture_core::Rgb> {
		self.material.as_ref()?.foreground.rendered_sample()
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn benchmark_hud(&self) -> (bool, Option<rsnap_capture_core::Rgb>, bool) {
		let foreground = &self.material.as_ref().expect("overlay material").foreground;

		(
			!foreground.isHidden(),
			foreground.displayed_sample(),
			self.core.scene_model().hud.loupe_visible,
		)
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn benchmark_initial_pointer(&self) -> Option<Point<Pixels>> {
		let scene = self.core.scene_model();
		let monitor = self.frame.monitor;
		let point = GlobalPoint::new(
			monitor.origin.x + f32::from(self.pointer.x).floor() as i32,
			monitor.origin.y + f32::from(self.pointer.y).floor() as i32,
		);

		(scene.hud.pointer == Some(point)
			&& scene.active_monitor == Some(monitor)
			&& scene.highlighted_window == self.frame.window_at(point))
		.then_some(self.pointer)
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn benchmark_marks(&self) {
		self.material.as_ref().expect("native material").live_chrome.tracking_marks();
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn benchmark_submit(
		&mut self,
		point: Point<Pixels>,
		w: &mut Window,
		cx: &mut Context<Self>,
	) -> Instant {
		assert!(self.apply_pointer(point, Phase::Move, w, cx));

		self.update_live(w);

		let ready = Instant::now();

		objc2_quartz_core::CATransaction::flush();

		ready
	}

	pub fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		#[cfg(feature = "hud-bench")]
		if self.trace_path().is_some() {
			display_clock::start_trace();
		}

		let submit = self.native_pointer(window, cx);

		self.input = platform::DragInput::install(
			window,
			self.frame.monitor,
			self.material.is_some().then_some(self.pointer),
			submit,
		);
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn start_live_samples(
		&mut self,
		purpose: StreamPurpose,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		let id = self.frame.monitor.id;
		let window_id = self.window_id;
		let open = cx.background_executor().spawn(capture::opened_feed(id, purpose, window_id));

		self.live_task = Some(cx.spawn_in(window, async move |this, cx| {
			let result = open
				.with_timeout(Duration::from_secs(3), cx.background_executor())
				.await
				.map_err(|e| e.to_string())
				.and_then(|r| r);
			let wake = this.update_in(cx, |this, w, cx| {
				if this.core.scene_model().mode != CaptureMode::Live {
					return None;
				}

				match result {
					Ok(feed) => {
						let wake = feed.wake.clone();

						this.live = Some(feed);

						this.request_live_frame(display_clock::Change::Sample, w, cx);

						Some(wake)
					},
					Err(error) => {
						tracing::warn!(%error,"Live color stream did not start");

						this.core.handle_host_report(HostReport::StatusMessage {
							message: t!("Color sampling unavailable. Try again.").into(),
						});
						cx.notify();

						None
					},
				}
			});

			if let Ok(Some(wake)) = wake {
				Self::watch_live_samples(wake, this, cx).await;
			}
		}));
	}

	#[cfg(feature = "hud-bench")]
	fn trace_path(&self) -> Option<std::ffi::OsString> {
		std::env::var_os(if self.halo_only { "RSNAP_QUICK_TRACE" } else { "RSNAP_LIVE_TRACE" })
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn benchmark_live_watcher(
		&self,
		w: &Window,
		cx: &mut Context<Self>,
	) -> Option<Task<()>> {
		let wake = self.live.as_ref()?.wake.clone();

		Some(cx.spawn_in(w, async move |this, cx| Self::watch_live_samples(wake, this, cx).await))
	}

	#[cfg(feature = "hud-bench")]
	async fn watch_live_samples(
		wake: Receiver<()>,
		this: WeakEntity<Self>,
		cx: &mut AsyncWindowContext,
	) {
		while wake.recv().await.is_ok() {
			if this
				.update_in(cx, |this, w, cx| {
					if this.core.scene_model().mode != CaptureMode::Live {
						return false;
					}

					this.request_live_frame(display_clock::Change::Sample, w, cx);

					true
				})
				.ok()
				!= Some(true)
			{
				break;
			}
		}
	}

	pub fn present(&mut self, window: &Window, cx: &mut Context<Self>) {
		let sampling_scale =
			self.shows_sampler().then(|| f64::from(self.frame.monitor.scale_factor()));

		self.material = super::material::Material::new(window, sampling_scale);

		if let Some(mat) = &mut self.material {
			mat.begin_live(window);
		}

		self.display_clock = platform::native_view(window)
			.and_then(|v| v.window()?.screen())
			.map(|screen| Rc::new(display_clock::DisplayClock::new(&screen, window, cx)));

		#[cfg(feature = "hud-bench")]
		if self.halo_only
			&& self.material.is_some()
			&& let Some(image) = &self.frame.native_image
		{
			self.bench_backdrop = snapshot_window::SnapshotWindow::new(window, image);
		}

		self.show_snapshot();

		self.presented = true;
		// GPUI caches the last input position. A hidden capture window can move and
		// resize before it receives its first mouse event.
		self.pointer = platform::native_view(window).and_then(|v| v.window()).map_or_else(
			|| window.mouse_position(),
			|native| hover::position(&native, self.frame.monitor),
		);

		let hover = self.live_pointer_event(self.pointer, Phase::Move);

		self.core.handle_host_event(hover);
		cx.notify();
	}

	fn request_live_frame(
		&self,
		change: display_clock::Change,
		window: &Window,
		cx: &mut Context<Self>,
	) {
		let dragging = self.core.scene_model().live_selection_preview.is_some();

		// Only the regional sampling benchmark can submit sample-only updates.
		if !change.needs_frame(self.busy, dragging) {
			return;
		}

		if let Some(clock) = &self.display_clock {
			clock.request(change);
		} else {
			match change {
				display_clock::Change::Pointer if self.material.is_none() => cx.notify(),
				display_clock::Change::Pointer => self.update_live(window),
				#[cfg(feature = "hud-bench")]
				display_clock::Change::Sample => self.refresh_sample(cx),
			}
		}
	}

	pub(super) fn pointer_event(
		&mut self,
		pos: Point<Pixels>,
		phase: Phase,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		if self.apply_pointer(pos, phase, window, cx) {
			self.request_live_frame(display_clock::Change::Pointer, window, cx);
		}
	}

	fn apply_pointer(
		&mut self,
		pos: Point<Pixels>,
		phase: Phase,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> bool {
		if self.busy {
			return false;
		}
		if self.core.scene_model().mode == CaptureMode::Frozen {
			self.pointer = pos;

			if let Some((start, value)) = self.size_drag.take()
				&& matches!(phase, Phase::Drag | Phase::Up)
			{
				if matches!(phase, Phase::Drag) {
					self.size_drag = Some((start, value));
				}

				if let Some(tool) = self.style_tool() {
					let steps = (f64::from(f32::from(pos.x - start)) / 3.).round();

					self.adjust_size(tool, value, steps, window, cx);
				}
			} else {
				self.edit_pointer(pos, phase, window, cx);
			}

			return false;
		}

		#[cfg(feature = "hud-bench")]
		display_clock::record_input(f32::from(pos.x));

		self.pointer = pos;

		let event = self.live_pointer_event(pos, phase);
		let native_motion = phase.is_motion() && self.material.is_some();

		if native_motion {
			self.core.handle_host_event(event);
		} else {
			self.dispatch(event, window, cx);
		}

		native_motion
	}

	fn live_pointer_event(&self, pos: Point<Pixels>, phase: Phase) -> HostEvent {
		let m = self.frame.monitor;
		let (x, y) = (f32::from(pos.x), f32::from(pos.y));
		let sample = GlobalPoint::new(m.origin.x + x.floor() as i32, m.origin.y + y.floor() as i32);
		let point = m.drag_endpoint(x, y);
		let active_monitor = Some(m);
		let highlighted_window = self.frame.window_at(sample);

		match phase {
			Phase::Move => HostEvent::PointerMoved {
				point: sample,
				rgb: None,
				active_monitor,
				highlighted_window,
			},
			Phase::Down =>
				HostEvent::PrimaryInteractionStarted { point, active_monitor, highlighted_window },
			Phase::Drag =>
				HostEvent::PrimaryInteractionUpdated { point, active_monitor, highlighted_window },
			Phase::Up =>
				HostEvent::PrimaryInteractionCompleted { point, active_monitor, highlighted_window },
		}
	}

	pub(super) fn dispatch(
		&mut self,
		event: HostEvent,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		if matches!(event, HostEvent::CancelRequested) && self.scroll_wait.take().is_some() {
			// Cancel only the pending stream. Keep the frozen selection for editing or retry.
			self.scroll_task.take();

			self.busy = false;

			cx.notify();

			return;
		}

		let toggle_loupe = matches!(event, HostEvent::ToggleLoupe);

		if !self.shows_sampler() && toggle_loupe {
			return;
		}

		self.core.handle_host_event(event);

		while let Some(request) = self.core.pop_host_request() {
			match request {
				HostRequest::RequestFreezeSnapshot { selection, selection_editable, window_id } =>
					self.freeze(selection, selection_editable, window_id, window, cx),
				HostRequest::StopLiveCapture => {
					window.remove_window();
				},
				HostRequest::StartScrollCapture => self.start_scroll(window, cx),
				HostRequest::PerformHostEffect(effect) => self.export(effect, window, cx),
				_ => {},
			}
		}

		let scene = self.core.scene_model();

		// The native update path can move the loupe without a GPUI redraw.
		if toggle_loupe
			&& self.displayed.get() == Some(CaptureMode::Live)
			&& scene.mode == CaptureMode::Live
			&& self.material.is_some()
			&& !self.busy
			&& scene.live_selection_preview.is_none()
			&& scene.status_message.is_none()
		{
			self.update_live(window);
		} else {
			cx.notify();
		}
	}

	fn freeze(
		&mut self,
		selection: GlobalRect,
		editable: bool,
		window_id: Option<u32>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		self.source = if editable {
			CaptureFrameSourceKind::DragRegion
		} else if window_id.is_none()
			&& selection.width == self.frame.monitor.width
			&& selection.height == self.frame.monitor.height
		{
			CaptureFrameSourceKind::FullScreen
		} else {
			CaptureFrameSourceKind::Window
		};
		// A window click requests one still for its native contour. Region and
		// display selections have no window ID and reuse the initial pixels alone.
		self.window_shape = window_id
			.map(|id| WindowShape::request(id, selection, self.frame.monitor, self.frame.format));

		self.activity.take();
		self.input.take();
		self.sampler.take();

		if let Some((keys, _)) = &mut self.selection_input {
			keys.release_loupe();
		}
		if let Some(mat) = &mut self.material {
			mat.end_live();
		}

		#[cfg(feature = "hud-bench")]
		if self.bench_backdrop.take().is_some() {
			self.show_snapshot();
		}

		self.core.handle_host_report(HostReport::FreezeSnapshotCommitted { selection });
		self.focus_editor(window, cx);
	}

	// A hidden panel can outlive its Space. Never reuse its stale desktop image
	// for a new selection, but keep an existing edit or export intact.
	pub(super) fn resume_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
		if self.busy {
			return true;
		}

		if let Some(native) = platform::native_view(window).and_then(|v| v.window()) {
			if native.isVisible() && native.isOnActiveSpace() {
				return true;
			}
			if self.core.scene_model().mode == CaptureMode::Frozen {
				native.orderFrontRegardless();
				self.focus_editor(window, cx);

				return true;
			}
		}

		self.selection_input.take();
		self.previous.take();
		window.remove_window();

		false
	}

	fn focus_editor(&self, window: &Window, cx: &Context<Self>) {
		let Some(view) = platform::native_view(window) else { return };
		let view = Message::retain(view);
		let Some(native) = view.window() else { return };

		// Register the editor for mouse input before Scroll Capture can reveal
		// transparent pixels. The native window keeps the hit region across frames.
		native.setIgnoresMouseEvents(false);

		// AppKit can synchronously call back into GPUI while making the editor key.
		cx.spawn(async move |this, cx| {
			if !native.isVisible() || !native.isOnActiveSpace() {
				return;
			}
			if platform::focus_overlay(&native, &view) {
				let _ = this.update(cx, |overlay, _| overlay.selection_input.take());
			}
		})
		.detach();
	}

	pub(super) fn selection_key(
		&mut self,
		event: HostEvent,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		if self.selection_input.is_none() {
			return;
		}
		if matches!(event, HostEvent::CancelRequested) && self.review.cutting {
			self.tool(ToolbarItemKind::Pointer, window, cx);

			return;
		}
		if matches!(event, HostEvent::ToggleLoupe) {
			// A queued mouse release can commit the selection before Tab arrives.
			self.drain_native_pointer(window, cx);

			if self.core.scene_model().mode != CaptureMode::Live {
				return;
			}
		}

		self.dispatch(event, window, cx);
	}

	fn show_snapshot(&self) {
		#[cfg(feature = "hud-bench")]
		if self.bench_backdrop.is_some() {
			return;
		}

		if let (Some(material), Some(image)) = (&self.material, self.frame.native_image.as_deref())
		{
			material.freeze(image);
		}
	}

	fn editable(&self) -> bool {
		self.source == CaptureFrameSourceKind::DragRegion
	}

	fn capture_source(&self) -> CaptureFrameSourceKind {
		if self.editor.as_ref().is_some_and(editor::Editor::stitched) || self.scroll.is_some() {
			CaptureFrameSourceKind::ScrollCapture
		} else {
			self.source
		}
	}

	fn png_options(&self, w: &Window) -> PngOptions {
		PngOptions {
			scale: self.frame.monitor.scale_factor_x1000,
			compression: settings::png_compression(),
			framing: FrameEffect::for_export(self.capture_source(), w),
		}
	}

	fn export(&mut self, effect: HostEffectKind, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			// Return may still be draining the final scroll frame when the user
			// immediately asks to copy or save. Deliver once the range is fixed.
			if self.scroll.is_some() && self.editor.as_ref().is_some_and(|e| !e.stitched()) {
				self.queued_export.get_or_insert(effect);
			}

			return;
		}

		let Some(rect) = self.core.scene_model().frozen_selection else { return };

		if self.editor.as_ref().is_some_and(|e| e.dragging()) {
			return;
		}
		if self.review.pending() {
			self.message(t!("Finish or cancel the edit first."), cx);

			return;
		}
		if self.scroll.is_some() {
			self.finish_scroll(Finish::Export(effect), window, cx);

			return;
		}

		if let Some(editor) = &self.editor {
			if editor.rendering {
				self.queued_export = Some(effect);
				self.busy = true;

				return;
			}
			if editor.preview_failed {
				self.message(t!("Preview failed. Undo the last edit and try again."), cx);

				return;
			}
		}

		self.submit_export(effect, rect, None, window, cx);
	}

	fn submit_export(
		&mut self,
		effect: HostEffectKind,
		rect: GlobalRect,
		hdr_scroll: Option<Vec<CFRetained<CGImage>>>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		let recognizing = effect == HostEffectKind::RecognizeText;
		let options = (!recognizing).then(|| self.png_options(window));

		self.busy = true;

		// Keep the editor open if recognition fails or returns no text.
		let notice = if recognizing
			&& self.editor.as_ref().is_none_or(editor::Editor::is_empty)
			&& self.undo_frames.is_empty()
			&& self.redo_frames.is_empty()
		{
			platform::native_view(window)
				.and_then(|view| view.window())
				.and_then(|parent| toast::Location::hide_capture(&parent))
		} else {
			None
		};
		let frame = self.frame.clone();
		let shape = self.window_shape.clone();
		let edited = self.editor.as_ref().map(|e| e.job(rect, self.style.text));
		let task = cx.background_executor().spawn(async move {
			let mask = if let Some(shape) = &shape { shape.mask().await } else { None };

			// Never read the desktop crop or the original HDR strips for a flattened edit.
			if let Some(options) = &options
				&& frame.format == ScreenshotFormat::Hdr
				&& (hdr_scroll.is_some() || !edited.as_ref().is_some_and(RenderJob::flattened))
			{
				let image = compose_hdr_export(
					&frame,
					rect,
					hdr_scroll.as_deref(),
					edited.as_ref(),
					options.framing.as_ref(),
					mask,
				)?;

				return Export::from_hdr(&image, effect, options.compression, options.scale);
			}

			let (image, window_shape) = compose_sdr_export(&frame, rect, edited, mask)?;

			match options {
				Some(options) => Export::from_png(options.encode(image, window_shape)?, effect),
				None => Export::from_text(&image).await,
			}
		});

		cx.spawn_in(window, async move |this, cx| {
			let output = task.await;
			let _ = this.update_in(cx, |this, window, cx| {
				this.finish_export(effect, output, notice.as_ref(), window, cx);
			});
		})
		.detach();
	}

	fn finish_export(
		&mut self,
		effect: HostEffectKind,
		output: Result<Export>,
		notice: Option<&toast::Location>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		self.busy = false;

		let result = output.and_then(|export| export.finish(&NSPasteboard::generalPasteboard()));

		if self.scroll.is_some() && !matches!(result, Ok(Delivery::Complete)) {
			self.open_scroll_review(window, cx);
		}

		match result {
			Ok(Delivery::Complete) => {
				platform::capture_event(self.capture_id, "capture.export", "success=true");

				window.remove_window();
			},
			Ok(Delivery::NoText) =>
				if let Some(notice) = notice {
					notice.show(t!("No text found in this selection."), cx);
					window.remove_window();
				} else {
					self.message(t!("No text found in this selection."), cx);
				},
			Err(error) => {
				tracing::error!(%error, ?effect, "Export failed");

				match effect {
					HostEffectKind::RecognizeText =>
						if let Some(notice) = notice {
							notice.show(ocr::failure_message(&error), cx);
							window.remove_window();
						} else {
							self.message(ocr::failure_message(&error), cx);
						},
					HostEffectKind::CopyCapture | HostEffectKind::SaveCapture => {
						let message = if matches!(effect, HostEffectKind::CopyCapture) {
							t!("Could not copy this capture.")
						} else {
							t!("Could not save this capture.")
						};

						self.core.handle_host_report(HostReport::StatusMessage {
							message: message.into(),
						});
					},
				}
			},
		}

		cx.notify();
	}

	fn refresh_edit(&mut self, window: &Window, cx: &mut Context<Self>) {
		let Some(r) = self.core.scene_model().frozen_selection else { return };
		let Some(editor) = &mut self.editor else { return };

		if self.scroll.is_none() {
			editor.scroll(r, 0.);
		}

		editor.invalidate_preview();

		if editor.rendering {
			return;
		}

		let job = editor.job(r, self.style.text);
		let scroll = if let Some(scroll) = &self.scroll {
			if !job.has_annotations() {
				editor.preview = editor::Preview::Native;
				editor.preview_failed = false;

				cx.notify();

				return;
			}

			Some((scroll.stitcher.clone(), scroll.preview.top, scroll.preview.viewport_height))
		} else {
			None
		};
		let revision = editor.revision;

		editor.rendering = true;

		let hdr = self.frame.format == ScreenshotFormat::Hdr;
		let task = cx.background_executor().spawn(async move {
			if let Some((stitcher, top, height)) = scroll {
				job.scroll_preview(&stitcher, top, height)
			} else {
				job.preview(hdr)
			}
		});

		self.edit_task = Some(cx.spawn_in(window, async move |this, cx| {
			let result = task.await;
			let _ = this.update_in(cx, |this, w, cx| {
				if let Some(editor) = &mut this.editor {
					editor.rendering = false;

					if editor.revision != revision {
						// Show progress under continuous input. Only the latest revision can
						// finish a queued export or change the preview failure state.
						if (editor.is_drag_preview(revision) || this.scroll.is_some())
							&& let Ok(image) = result
						{
							editor.preview = image;

							cx.notify();
						}

						this.refresh_edit(w, cx);

						return;
					}

					let queued = this.queued_export.take();

					if queued.is_some() {
						this.busy = false;
					}

					editor.preview_failed = result.is_err();

					match result {
						Ok(image) => {
							editor.preview = image;

							if let Some(effect) = queued {
								this.export(effect, w, cx);
							}
						},
						Err(error) => {
							tracing::warn!(%error, "Annotation preview failed");

							this.message(
								t!("Preview failed. Undo the last edit and try again."),
								cx,
							);
						},
					}

					cx.notify();
				}
			});
		}));
	}

	fn edit_pointer(
		&mut self,
		pos: Point<Pixels>,
		phase: Phase,
		w: &Window,
		cx: &mut Context<Self>,
	) {
		let Some(r) = self.core.scene_model().frozen_selection else { return };
		let m = self.frame.monitor;
		let x = f64::from(f32::from(pos.x)) + f64::from(m.origin.x);
		// GPUI flips AppKit events against the padded input window. The image
		// ends at the display edge, below the extra hit-test row in size_overlay.
		let padding = f32::from(w.viewport_size().height) - m.height as f32;
		let y = f64::from(f32::from(pos.y) - padding) + f64::from(m.origin.y);
		let tool = self.style_tool().unwrap_or(ToolbarItemKind::Pointer);
		let area = DisplayPointRect::new(
			r.x.into(),
			(-f64::from(r.y)) - f64::from(r.height),
			r.width.into(),
			r.height.into(),
		);
		let edit_x = x - f64::from(r.x);
		let top = y - f64::from(r.y);

		if self.review.cutting {
			self.cut_rows(r, edit_x, top, phase, w, cx);

			return;
		}

		if let Some(scroll) = &mut self.scroll
			&& !scroll.aligned()
		{
			if phase == Phase::Down && scroll.hint == Hint::Quiet {
				scroll.hint = Hint::Gap;

				cx.notify();
			}
			if phase == Phase::Up && self.editor.as_mut().is_some_and(|e| e.end(r)) {
				self.refresh_edit(w, cx);
			}

			return;
		}

		if matches!(phase, Phase::Down)
			&& tool == ToolbarItemKind::Pointer
			&& self.editable()
			&& self.editor.as_ref().is_none_or(|e| e.is_empty())
		{
			self.transform = rsnap_capture_core::frozen_selection_transform_hit_test(
				x, -y, area, 12., 4.,
			)
			.map(|kind| FrozenSelectionTransformInput {
				kind,
				initial_selection: area,
				monitor_frame: DisplayPointRect::new(
					m.origin.x.into(),
					-f64::from(m.origin.y) - f64::from(m.height),
					m.width.into(),
					m.height.into(),
				),
				initial_pointer_x: x,
				initial_pointer_y: -y,
				point_x: x,
				point_y: -y,
				minimum_size: 1.,
			});

			return;
		}
		if self.transform.is_some() && matches!(phase, Phase::Drag | Phase::Up) {
			self.transform_selection(r, x, y, phase, cx);

			return;
		}
		if matches!(phase, Phase::Down)
			&& self.editor.is_none()
			&& let Some(image) = self.frame.crop(r)
		{
			self.editor = Some(super::editor::Editor::new(image));
		}

		let Some(editor) = &mut self.editor else { return };

		if phase == Phase::Down
			&& (top < 0.
				|| top >= f64::from(r.height)
				|| (top + f64::from(editor.offset)) * f64::from(editor.scale(r))
					>= f64::from(editor.dimensions().1))
		{
			return;
		}
		if matches!(phase, Phase::Down) && tool == ToolbarItemKind::Text {
			self.ime = text_input::Composition { anchor: pos, ..Default::default() };
		}

		let edit_y = f64::from(r.height) - editor.source_y(r, top);
		let changed = match phase {
			Phase::Down => {
				// A press alone does not change the image for these tools.
				editor.begin(tool, edit_x, edit_y, r, self.style)
					&& !matches!(tool, ToolbarItemKind::Mosaic | ToolbarItemKind::Pointer)
			},
			Phase::Drag => editor.drag(edit_x, edit_y, r),
			Phase::Up => {
				// The release can arrive before the last drag event.
				let sampled = matches!(tool, ToolbarItemKind::Mosaic | ToolbarItemKind::Pointer)
					&& editor.drag(edit_x, edit_y, r);

				// Clear a transient rectangle even if it shrank below the minimum size.
				editor.end(r) || sampled
			},
			Phase::Move => false,
		};

		if changed {
			if phase == Phase::Up && editor.can_undo() && !editor.can_redo() {
				self.redo_frames.clear();
			}

			self.refresh_edit(w, cx);
		}
	}

	fn transform_selection(
		&mut self,
		r: GlobalRect,
		x: f64,
		y: f64,
		phase: Phase,
		cx: &mut Context<Self>,
	) {
		let mut input = self.transform.expect("active selection transform");

		input.point_x = x;
		input.point_y = -y;

		if let Some(next) = rsnap_capture_core::frozen_selection_transform_rect(input) {
			let rect = |r: DisplayPointRect| {
				GlobalRect::new(
					r.x as i32,
					(-r.y - r.height) as i32,
					r.width as u32,
					r.height as u32,
				)
			};
			let next = rect(next);
			let original = rect(input.initial_selection);

			if next != r {
				self.core
					.handle_host_report(HostReport::FreezeSnapshotCommitted { selection: next });
				cx.notify();
			}
			if matches!(phase, Phase::Up) && original != next {
				self.remember_frame(original);
				cx.notify();
			}
		}

		if matches!(phase, Phase::Up) {
			self.transform = None;
		}
	}

	fn start_scroll(&mut self, w: &Window, cx: &mut Context<Self>) {
		if self.busy
			|| self.scroll.is_some()
			|| self.transform.is_some()
			|| self.editor.as_ref().is_some_and(|e| !e.can_start_scroll())
		{
			return;
		}

		let Some(r) = self.core.scene_model().frozen_selection else { return };
		let frame = &self.frame;
		let m = frame.monitor;
		let Some(crop) = frame.selection_pixels(r) else { return };
		let hdr_region = (frame.format == ScreenshotFormat::Hdr).then(|| {
			RectPoints::new((r.x - m.origin.x) as u32, (r.y - m.origin.y) as u32, r.width, r.height)
		});
		let window_id = self.window_id;
		let marked = self.editor.as_ref().and_then(editor::Editor::marked_source);
		let started = Instant::now();
		let open = cx.background_executor().spawn(async move {
			let mut feed =
				capture::opened_feed(m.id, StreamPurpose::Scroll(hdr_region), window_id).await?;
			let images = ScrollImages::from_stream(&mut feed, crop).await?;
			let aligned =
				marked.is_none_or(|image| images.sdr.matches_initial_viewport(image.as_image()));

			Ok::<_, String>((images, feed, aligned))
		});

		self.busy = true;
		self.scroll_wait = Some(Duration::ZERO);
		self.scroll_task = Some(cx.spawn_in(w, async move |this, cx| {
			let result = scroll::wait_for_start(started, open, |elapsed| {
				let _ = this.update(cx, |this, cx| {
					this.scroll_wait = Some(elapsed);

					cx.notify();
				});
			})
			.await;
			let _ = this.update_in(cx, |this, w, cx| {
				this.busy = false;
				this.scroll_wait = None;

				let elapsed_ms = started.elapsed().as_millis() as u64;
				let (images, feed) = match result {
					Some(Ok((images, feed, true))) => (images, feed),
					Some(Ok((_, _, false))) => {
						this.message(t!("Window changed. Copy or save to finish."), cx);

						return;
					},
					Some(Err(error)) => {
						tracing::warn!(%error, elapsed_ms, "Could not prepare the first scroll frame");

						this.message(
							t!("Could not capture the selected area. Press S to retry."),
							cx,
						);

						return;
					},
					None => {
						tracing::warn!(elapsed_ms = elapsed_ms, "Scroll capture startup timed out");

						this.message(t!("Screen capture timed out. Press S to retry."), cx);

						return;
					},
				};
				let (toolbar, _) = this.toolbar_layout(r);
				let scroll = match scroll::ScrollCapture::begin(images, r, toolbar, m, w) {
					Ok(scroll) => scroll,
					Err(error) => {
						tracing::warn!(%error, elapsed_ms, "Could not enable scroll input");

						this.message(t!("Could not enable scrolling. Press S to retry."), cx);

						return;
					},
				};
				let mode = scroll.input.name();

				scroll.input.set_drawing(this.style_tool().is_some(), toolbar);
				this.observe_scroll(feed, scroll, crop, toolbar, w, cx);

				platform::capture_event(
					this.capture_id,
					"capture.scroll_capture_started",
					&format!(
						"mode={mode} width={} height={} elapsed_ms={elapsed_ms}",
						crop.width, crop.height
					),
				);

				cx.notify();
			});
		}));
	}

	fn observe_scroll(
		&mut self,
		mut feed: LiveFeed,
		scroll: scroll::ScrollCapture,
		crop: RectPoints,
		toolbar: Frame,
		w: &Window,
		cx: &mut Context<Self>,
	) {
		let (tx, rx) = async_channel::bounded(1);

		cx.spawn_in(w, async move |this, cx| {
			while let Ok(update) = rx.recv().await {
				if this.update_in(cx, |this, w, cx| this.update_scroll(update, w, cx)).is_err() {
					break;
				}
			}
		})
		.detach();
		self.scroll_task = Some(
			cx.background_executor().spawn(scroll::observe(
				ScrollFrames {
					wake: feed.wake.clone(),
					latest: feed.latest(),
					hdr_region: feed.hdr_region.take(),
					source: scroll.input.source(),
					toolbar: RectPoints::new(
						toolbar.0.round() as u32,
						toolbar.1.round() as u32,
						toolbar.2.round() as u32,
						toolbar.3.round() as u32,
					)
					.scaled(self.frame.monitor.scale_factor()),
				},
				scroll.stitcher.clone(),
				crop,
				scroll.preview.clone(),
				tx,
			)),
		);

		self.undo_frames.clear();
		self.redo_frames.clear();
		self.edit_task.take();

		self.editor =
			Some(editor::Editor::scrolling(scroll.preview.dimensions, self.editor.take()));
		self.live = Some(feed);
		self.scroll = Some(scroll);

		self.refresh_edit(w, cx);
	}

	fn update_scroll(&mut self, update: scroll::Update, w: &Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}

		let Some(scroll) = &mut self.scroll else { return };

		if matches!(update, scroll::Update::Backdrop) {
			cx.notify();

			return;
		}

		let scroll::Update::Preview(preview) = update else {
			scroll.hint_timer.take();

			scroll.hint = Hint::SourceChanged;

			scroll.input.stop();
			self.live.take();
			cx.notify();

			return;
		};
		let changed = preview.aligned != scroll.preview.aligned;
		let moved =
			preview.top != scroll.preview.top || preview.dimensions != scroll.preview.dimensions;

		scroll.preview = preview;

		if changed {
			scroll.hint = Hint::Quiet;
			scroll.hint_timer =
				(!scroll.preview.aligned && scroll.input.recently_scrolled()).then(|| {
					let timer = cx.background_executor().timer(Duration::from_millis(600));

					cx.spawn(async move |this, cx| {
						timer.await;

						let _ = this.update(cx, |this, cx| {
							if let Some(scroll) = &mut this.scroll
								&& !scroll.preview.aligned
								&& scroll.hint == Hint::Quiet
							{
								scroll.hint = Hint::Gap;

								cx.notify();
							}
						});
					})
				});
		}
		if moved
			&& let Some(r) = self.core.scene_model().frozen_selection
			&& let Some(editor) = &mut self.editor
		{
			let previous = editor.offset;

			editor.follow_scroll(r, scroll.preview.dimensions, scroll.preview.top);

			if editor.editing_text() {
				self.ime.anchor.y += gpui::px(previous - editor.offset);
			}
			if editor.dragging() {
				// Scrolling moves the page under a stationary pen or mask handle.
				self.edit_pointer(self.pointer, Phase::Drag, w, cx);
			} else if editor.rendering || !matches!(editor.preview, editor::Preview::Native) {
				self.refresh_edit(w, cx);
			}
		}

		cx.notify();
	}

	fn center(&mut self, cx: &mut Context<Self>) {
		if !self.editable()
			|| self.transform.is_some()
			|| self.busy
			|| self.scroll.is_some()
			|| self.editor.as_ref().is_some_and(|e| !e.is_empty())
		{
			return;
		}

		let Some(original) = self.core.scene_model().frozen_selection else {
			return;
		};
		let frame = self.frame.clone();

		self.busy = true;

		let job =
			cx.background_executor().spawn(async move { center::selection(&frame, original) });

		cx.spawn(async move |this, cx| {
			let selection = job.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;

				if this.core.scene_model().frozen_selection == Some(original)
					&& this.scroll.is_none()
					&& this.editor.as_ref().is_none_or(|e| e.is_empty())
					&& let Some(rect) = selection
					&& rect != original
				{
					this.core.handle_host_report(HostReport::FreezeSnapshotCommitted {
						selection: rect,
					});
					this.remember_frame(original);
				}

				cx.notify();
			});
		})
		.detach();
	}

	// Keep the edit history with the selection, without retaining an obsolete preview.
	fn take_frame_editor(&mut self, keep_redo: bool) -> Option<editor::Editor> {
		self.edit_task = None;

		let mut editor = self.editor.take()?;

		if !keep_redo {
			editor.clear_redo();
		}
		if !editor.can_undo() && !editor.can_redo() {
			return None;
		}

		editor.rendering = false;
		editor.preview = editor::Preview::Native;

		Some(editor)
	}

	fn remember_frame(&mut self, original: GlobalRect) {
		let editor = self.take_frame_editor(false);

		self.undo_frames.push((original, editor));
		self.redo_frames.clear();
	}

	fn step_frame(&mut self, redo: bool) {
		let Some(current) = self.core.scene_model().frozen_selection else {
			return;
		};
		let next = if redo { self.redo_frames.pop() } else { self.undo_frames.pop() };
		let Some((rect, editor)) = next else {
			return;
		};
		let previous = (current, self.take_frame_editor(true));

		if redo {
			self.undo_frames.push(previous);
		} else {
			self.redo_frames.push(previous);
		}

		self.editor = editor;

		self.review.reset();
		self.core.handle_host_report(HostReport::FreezeSnapshotCommitted { selection: rect });
	}

	fn tool(&mut self, item: ToolbarItemKind, w: &mut Window, cx: &mut Context<Self>) {
		if self.busy || self.editor.as_ref().is_some_and(|e| e.dragging()) {
			return;
		}
		if item == ToolbarItemKind::Scroll && self.scroll.is_some() {
			self.finish_scroll(Finish::Review, w, cx);

			return;
		}
		if item.is_mode_tool()
			|| item == ToolbarItemKind::Scroll
			|| item == ToolbarItemKind::AutoCenter
		{
			self.review.reset();
		}
		if item == ToolbarItemKind::AutoCenter {
			self.center(cx);

			return;
		}

		let history = matches!(item, ToolbarItemKind::Undo | ToolbarItemKind::Redo);

		if history && (self.review.pending() || self.transform.is_some()) {
			return;
		}

		let text = self.editor.as_mut().is_some_and(|e| e.finish_text(self.style.text));

		if text {
			self.redo_frames.clear();
		}

		let edit = match item {
			ToolbarItemKind::Undo => self.editor.as_mut().is_some_and(|e| e.undo()),
			ToolbarItemKind::Redo => self.editor.as_mut().is_some_and(|e| e.redo()),
			_ => false,
		};

		if text || edit {
			self.refresh_edit(w, cx);
		} else if history && self.editor.as_ref().is_none_or(|e| e.is_empty()) {
			self.step_frame(item == ToolbarItemKind::Redo);
		}

		self.dispatch(HostEvent::ToolbarItemInvoked { item }, w, cx);

		if item.is_mode_tool()
			&& let Some(scroll) = &self.scroll
			&& let Some(r) = self.core.scene_model().frozen_selection
		{
			scroll.input.set_drawing(self.style_tool().is_some(), self.toolbar_layout(r).0);
		}
	}

	fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
		if self.drain_native_pointer(window, cx) {
			self.request_live_frame(display_clock::Change::Pointer, window, cx);
		}

		let stroke = &event.keystroke;

		if event.is_held && stroke.key == "escape" {
			return;
		}
		if self.review_key(event, window, cx) {
			cx.stop_propagation();

			return;
		}
		if stroke.modifiers.platform && stroke.key == "z" {
			self.tool(
				if stroke.modifiers.shift { ToolbarItemKind::Redo } else { ToolbarItemKind::Undo },
				window,
				cx,
			);

			return;
		}

		if let Some(editor) = &mut self.editor
			&& editor.editing_text()
			&& !stroke.modifiers.platform
		{
			match stroke.key.as_str() {
				"enter" | "escape" if self.ime.marked.is_none() => {
					if editor.finish_text(self.style.text) {
						self.redo_frames.clear();
						self.refresh_edit(window, cx);
					}
				},
				"backspace" if self.ime.marked.is_none() => {
					let mut r = self.ime.selected.clone();

					if r.is_empty() {
						r.start = r.start.saturating_sub(1);
					}

					EntityInputHandler::replace_text_in_range(self, Some(r), "", window, cx);
				},
				_ => {},
			}

			return;
		}
		if let Some(item) = plain_frozen_tool(stroke)
			&& let Some(model) =
				self.core.scene_model().toolbar_items.iter().find(|i| i.kind == item)
		{
			cx.stop_propagation();

			if self.enabled(item, model.enabled) {
				self.tool(item, window, cx);
			}

			return;
		}

		let event = match stroke.key.as_str() {
			"escape" => HostEvent::CancelRequested,
			"space" if !stroke.modifiers.modified() => HostEvent::CopyRequested,
			"s" if stroke.modifiers.platform => HostEvent::SaveRequested,
			"tab" => HostEvent::ToggleLoupe,
			_ => return,
		};

		self.dispatch(event, window, cx);
	}
}

impl Drop for Overlay {
	fn drop(&mut self) {
		#[cfg(feature = "hud-bench")]
		if let Some(path) = self.trace_path()
			&& let Err(error) = display_clock::write_trace(&path)
		{
			tracing::warn!(%error, "Cannot write capture timing trace");
		}

		platform::capture_event(self.capture_id, "capture.teardown", "mode=hidden");

		if self.presented
			&& objc2_app_kit::NSRunningApplication::currentApplication().isActive()
			&& let Some(previous) = &self.previous
		{
			previous.activateWithOptions(NSApplicationActivationOptions::empty());
		}
	}
}

// The capture panel stays inactive so it can preserve another application's menus.
// End this user interaction when live selection freezes or the panel closes.
struct CaptureActivity(Retained<ProtocolObject<dyn NSObjectProtocol>>);
impl CaptureActivity {
	fn begin() -> Self {
		let options = NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
			| NSActivityOptions::LatencyCritical;

		Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(
			options,
			objc2_foundation::ns_string!("Track the screenshot selection"),
		))
	}
}

impl Drop for CaptureActivity {
	fn drop(&mut self) {
		unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
	}
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Phase {
	Down,
	Drag,
	Up,
	Move,
}

fn compose_sdr_export(
	frame: &DesktopFrame,
	rect: GlobalRect,
	edited: Option<RenderJob>,
	mask: Option<&CGImage>,
) -> Result<(Arc<RgbaExportImage>, bool)> {
	if let Some(job) = edited {
		return Ok((job.render_for_export(mask)?, mask.is_some()));
	}

	let image =
		frame.crop(rect).ok_or_else(|| eyre::eyre!("The selection is outside the display."))?;

	if let Some(shaped) =
		mask.and_then(|window| window_image::apply_rgba_shape(image.as_image(), window, false))
	{
		Ok((Arc::new(RgbaExportImage::from_image(shaped)), true))
	} else {
		Ok((Arc::new(image), false))
	}
}

fn compose_hdr_export(
	frame: &DesktopFrame,
	rect: GlobalRect,
	scroll: Option<&[CFRetained<CGImage>]>,
	edited: Option<&RenderJob>,
	framing: Option<&FrameEffect>,
	mask: Option<&CGImage>,
) -> Result<CFRetained<CGImage>> {
	let scale = frame.monitor.scale_factor_x1000;
	let source = if let Some(strips) = scroll {
		let height = edited.ok_or_else(|| eyre::eyre!("Missing scroll bounds."))?.height();

		hdr::stitch(strips, height)?
	} else {
		frame
			.native_crop(rect)
			.ok_or_else(|| eyre::eyre!("The selection is outside the display."))?
	};

	hdr::compose(source, edited, framing, mask, scale)
}

fn plain_frozen_tool(stroke: &Keystroke) -> Option<ToolbarItemKind> {
	if stroke.modifiers.modified() {
		return None;
	}

	match stroke.key.as_str() {
		"r" => Some(ToolbarItemKind::Ocr),
		"c" => Some(ToolbarItemKind::AutoCenter),
		"s" => Some(ToolbarItemKind::Scroll),
		_ => None,
	}
}

#[cfg(test)]
mod tests {
	use gpui::Keystroke;

	use crate::macos::overlay;
	use rsnap_capture_core::ToolbarItemKind;

	#[test]
	fn frozen_letter_shortcuts_require_an_unmodified_key() {
		for (key, item) in [
			("r", ToolbarItemKind::Ocr),
			("c", ToolbarItemKind::AutoCenter),
			("s", ToolbarItemKind::Scroll),
		] {
			assert_eq!(
				overlay::plain_frozen_tool(&Keystroke::parse(key).expect("plain key")),
				Some(item)
			);

			for modifier in ["cmd", "alt", "ctrl", "shift", "fn"] {
				let modified = format!("{modifier}-{key}");
				let stroke = Keystroke::parse_with_os(&modified, gpui::OperatingSystem::Mac)
					.expect("modified key");

				assert_eq!(overlay::plain_frozen_tool(&stroke), None);
			}
		}
	}
}
