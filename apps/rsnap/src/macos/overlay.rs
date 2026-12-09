pub(super) mod chrome;
pub(super) mod direct_sampling;
pub(super) mod display_clock;

mod direct_proof;
mod hover_outline;
mod pointer;
mod recovery;
mod scroll_view;
mod snapshot_window;
mod text_input;
mod toast;
mod view;

pub(super) use recovery::Recovery;

use std::cell::{Cell, OnceCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_channel::Receiver;
use color_eyre::eyre::{self, Result};
use gpui::AsyncWindowContext;
use gpui::EntityInputHandler;
use gpui::FutureExt as _;
use gpui::{Context, FocusHandle, KeyDownEvent, Keystroke, Pixels, Point, Window};
use gpui::{Task, WeakEntity};
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSApplicationActivationOptions, NSPasteboard};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGMainDisplayID;
use objc2_core_graphics::{CGDisplayBounds, CGImage};
use objc2_foundation::{NSActivityOptions, NSProcessInfo};

use crate::macos::center;
use crate::macos::editor::RenderJob;
use crate::macos::export::ScreenshotFormat;
use crate::macos::export::{Delivery, Export};
use crate::macos::frame_effect::FrameEffect;
use crate::macos::hdr;
use crate::macos::material::Frame;
use crate::macos::ocr;
use crate::macos::scroll::Hint;
use crate::macos::scroll::{self, ScrollFrames, ScrollImages};
use crate::macos::selection;
use crate::macos::settings::{self, QuickEscape};
use crate::macos::stream::LiveFeed;
use crate::macos::{
	capture::{self, DesktopFrame, StreamPurpose, WindowShape, window_image},
	platform::{self, hover},
};
use direct_sampling::DirectSampling;
use hover_outline::HoverOutlines;
use pointer::PendingPointer;
use rsnap_capture_core::CaptureFrameSourceKind;
use rsnap_capture_core::RectPoints;
use rsnap_capture_core::RgbaExportImage;
use rsnap_capture_core::ScrollStitchSession;
use rsnap_capture_core::SessionConfig;
use rsnap_capture_core::{
	CaptureMode, CaptureSessionCore, DisplayPointRect, FrozenSelectionTransformInput, GlobalPoint,
	GlobalRect, HostEffectKind, HostEvent, HostReport, HostRequest, ToolbarItemKind,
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
	live_task: Option<Task<()>>,
	live: Option<LiveFeed>,
	direct_sample: Option<DirectSampling>,
	core: CaptureSessionCore,
	frame: DesktopFrame,
	window_shape: Option<WindowShape>,
	hover_outlines: HoverOutlines,
	focus: FocusHandle,
	editor: Option<super::editor::Editor>,
	edit_task: Option<Task<()>>,
	undo_frames: Vec<GlobalRect>,
	redo_frames: Vec<(GlobalRect, Option<super::editor::Editor>)>,
	editable: bool,
	scroll_choice: Option<Frame>,
	scroll_error: Option<&'static str>,
	scroll: Option<super::scroll::ScrollCapture>,
	scroll_task: Option<Task<()>>,
	transform: Option<FrozenSelectionTransformInput>,
	input: Option<platform::DragInput>,
	pending_pointer: Rc<PendingPointer>,
	material: Option<super::material::Material>,
	quick: bool,
	quick_escape: Option<QuickEscape>,
	quick_backdrop: Option<snapshot_window::SnapshotWindow>,
	toolbar_above: bool,
	hud_hint: bool,
	hud_size: OnceCell<(f32, f32)>,
	display_top: f64,
	inward_handles: bool,
	busy: bool,
	pointer: Point<Pixels>,
	_recovery: Option<Recovery>,
}
impl Overlay {
	pub fn new(
		frame: DesktopFrame,
		quick: bool,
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
			live_task: None,
			live: None,
			direct_sample: None,
			core,
			frame,
			window_shape: None,
			hover_outlines: HoverOutlines::default(),
			input: None,
			pending_pointer: Default::default(),
			material: None,
			editor: None,
			edit_task: None,
			undo_frames: Vec::new(),
			redo_frames: Vec::new(),
			editable: false,
			scroll_choice: None,
			scroll_error: None,
			scroll: None,
			scroll_task: None,
			transform: None,
			focus,
			quick_escape: None,
			_recovery: None,
			quick_backdrop: None,
			quick,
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
		quick_session: Option<(QuickEscape, Recovery)>,
	) {
		self.hud_size.take();

		self.frame = frame;
		(self.quick_escape, self._recovery) = quick_session.unzip();
	}
	#[cfg(feature = "hud-bench")]
	pub(super) fn set_benchmark_source(&mut self, quick: bool, feed: Option<LiveFeed>) {
		self.quick = quick;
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
		}
		if self.quick {
			if self.quick_backdrop.is_none() {
				self.show_snapshot();
			}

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
	) -> std::time::Instant {
		assert!(self.apply_pointer(point, Phase::Move, w, cx));

		self.update_live(w);

		let ready = std::time::Instant::now();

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
			(self.quick || self.material.is_some()).then_some(self.pointer),
			submit,
		);
	}

	pub(super) fn start_live_samples(
		&mut self,
		purpose: StreamPurpose,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		let id = self.frame.monitor.id;
		let window_id = self.window_id;

		if matches!(purpose, StreamPurpose::DirectPointer) {
			self.direct_sample = DirectSampling::new(self.frame.monitor);
		}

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
							message: "Color sampling unavailable. Try again.".into(),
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
		std::env::var_os(if self.quick { "RSNAP_QUICK_TRACE" } else { "RSNAP_LIVE_TRACE" })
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
		let sampling_scale = (!self.quick).then(|| f64::from(self.frame.monitor.scale_factor()));

		self.material = super::material::Material::new(window, sampling_scale);

		if let Some(mat) = &mut self.material {
			if self.direct_sample.is_some() {
				mat.enable_direct_sampling();
			}

			mat.begin_live(window);
		}

		self.display_clock = platform::native_view(window)
			.and_then(|v| v.window()?.screen())
			.map(|screen| Rc::new(display_clock::DisplayClock::new(&screen, window, cx)));

		if self.quick
			&& self.material.is_some()
			&& let Some(image) = &self.frame.native_image
		{
			self.quick_backdrop = snapshot_window::SnapshotWindow::new(window, image);
		}
		if self.quick_backdrop.is_none() {
			self.show_snapshot();
		}

		self.presented = true;
		// GPUI caches the last input position. A hidden capture window can move and
		// resize before it receives its first mouse event.
		self.pointer = platform::native_view(window).and_then(|v| v.window()).map_or_else(
			|| window.mouse_position(),
			|native| hover::position(&native, self.frame.monitor),
		);

		let hover = self.live_pointer_event(self.pointer, Phase::Move);

		self.core.handle_host_event(hover);
		self.track_hover_outline(window, cx);
		cx.notify();
	}

	fn request_live_frame(
		&self,
		change: display_clock::Change,
		window: &Window,
		cx: &mut Context<Self>,
	) {
		let dragging = self.core.scene_model().live_selection_preview.is_some();

		// The feed keeps its newest pixels for the next visible HUD update.
		if !change.needs_frame(self.busy, dragging) {
			return;
		}

		if let Some(clock) = &self.display_clock {
			clock.request(change);
		} else {
			match change {
				display_clock::Change::Pointer => self.update_live(window),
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
		if self.busy || self.scroll_choice.is_some() || self.scroll.is_some() {
			return false;
		}
		if self.core.scene_model().mode == CaptureMode::Frozen {
			self.edit_pointer(pos, phase, window, cx);

			return false;
		}

		#[cfg(feature = "hud-bench")]
		display_clock::record_input(f32::from(pos.x));

		self.pointer = pos;

		let event = self.live_pointer_event(pos, phase);

		if phase.is_motion() && self.material.is_some() {
			self.core.handle_host_event(event);
			self.track_hover_outline(window, cx);

			true
		} else {
			self.dispatch(event, window, cx);

			false
		}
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
			Phase::Down => {
				HostEvent::PrimaryInteractionStarted { point, active_monitor, highlighted_window }
			},
			Phase::Drag => {
				HostEvent::PrimaryInteractionUpdated { point, active_monitor, highlighted_window }
			},
			Phase::Up => {
				HostEvent::PrimaryInteractionCompleted { point, active_monitor, highlighted_window }
			},
		}
	}
	pub(super) fn dispatch(
		&mut self,
		event: HostEvent,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		let toggle_loupe = matches!(event, HostEvent::ToggleLoupe);

		if self.quick && toggle_loupe {
			return;
		}

		self.core.handle_host_event(event);

		while let Some(request) = self.core.pop_host_request() {
			match request {
				HostRequest::RequestFreezeSnapshot { selection, selection_editable, window_id } => {
					self.freeze(selection, selection_editable, window_id, window, cx)
				},
				HostRequest::StopLiveCapture => {
					self.stop_live_samples();
					window.remove_window();
				},
				HostRequest::StartScrollCapture => self.choose_scroll(cx),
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
		self.window_shape = window_id
			.map(|id| WindowShape::request(id, selection, self.frame.monitor, self.frame.format));

		if self.quick {
			self.commit(selection, editable);
			self.focus_editor(window, cx);

			return;
		}

		self.busy = true;

		let display = self.frame.monitor.id;
		let overlay = self.window_id;
		let format = self.frame.format;

		cx.spawn_in(window, async move |this, cx| {
			let result = capture::freeze(display, overlay, format).await;
			let _ = this.update_in(cx, |this, w, cx| {
				this.busy = false;

				match result {
					Ok(frame) => {
						this.frame = frame;

						this.commit(selection, editable);
						this.focus_editor(w, cx);
					},
					_ => this.core.handle_host_report(HostReport::StatusMessage {
						message: "Could not freeze the display. Try again.".into(),
					}),
				}

				cx.notify();
			});
		})
		.detach();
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
				let _ = this.update(cx, |overlay, _| overlay.quick_escape.take());
			}
		})
		.detach();
	}
	pub(super) fn dismiss_quick(&self, window: &mut Window) {
		if self.quick {
			window.remove_window();
		}
	}
	pub(super) fn cancel_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.quick_escape.is_some() {
			self.dispatch(HostEvent::CancelRequested, window, cx);
		}
	}
	fn show_snapshot(&self) {
		if let (Some(material), Some(image)) = (&self.material, self.frame.native_image.as_deref())
		{
			material.freeze(image);
		}
	}
	fn commit(&mut self, selection: GlobalRect, editable: bool) {
		self.activity.take();
		self.input.take();
		self.stop_live_samples();

		self.editable = editable;

		if let Some(mat) = &mut self.material {
			mat.end_live();
		}

		self.show_snapshot();
		self.quick_backdrop.take();
		self.core.handle_host_report(HostReport::FreezeSnapshotCommitted { selection });
	}
	fn stop_live_samples(&mut self) {
		self.live_task.take();
		self.live.take();
		self.direct_sample.take();
	}
	fn export(&mut self, effect: HostEffectKind, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}

		let Some(rect) = self.core.scene_model().frozen_selection else { return };
		let recognizing = effect == HostEffectKind::RecognizeText;

		self.busy = true;

		let notice = if recognizing {
			platform::native_view(window)
				.and_then(|view| view.window())
				.and_then(|parent| toast::Location::hide_capture(&parent))
		} else {
			None
		};
		let progress = notice.as_ref().map(|notice| notice.present("Recognizing text…"));

		if recognizing && progress.is_none() {
			self.core.handle_host_report(HostReport::StatusMessage {
				message: "Recognizing text…".into(),
			});
			cx.notify();
		}

		let scale = self.frame.monitor.scale_factor_x1000;
		let frame = self.frame.clone();
		let shape = self.window_shape.clone();
		let scroll = self.scroll.as_ref().map(|s| s.stitcher.clone());
		let edited = self.editor.as_ref().map(|e| e.job(rect));
		let source = if scroll.is_some() {
			CaptureFrameSourceKind::ScrollCapture
		} else if self.editable {
			CaptureFrameSourceKind::DragRegion
		} else if shape.is_none()
			&& rect.width == self.frame.monitor.width
			&& rect.height == self.frame.monitor.height
		{
			CaptureFrameSourceKind::FullScreen
		} else {
			CaptureFrameSourceKind::Window
		};
		let framing = (!recognizing).then(|| FrameEffect::for_export(source, window)).flatten();
		let compression = settings::png_compression();
		let task = cx.background_executor().spawn(async move {
			let mask = if let Some(shape) = &shape { shape.mask().await } else { None };

			if frame.format == ScreenshotFormat::Hdr && effect != HostEffectKind::RecognizeText {
				let image = compose_hdr_export(
					&frame,
					rect,
					scroll.as_deref(),
					edited.as_ref(),
					framing.as_ref(),
					mask,
				)?;

				return Export::from_hdr(&image, effect, compression, scale);
			}

			let image = if let Some(scroll) = scroll {
				scroll
					.lock()
					.map_err(|_| eyre::eyre!("Scroll capture stopped."))?
					.sdr
					.export_snapshot()
			} else if let Some(job) = edited {
				job.render()?
			} else {
				Arc::new(
					frame
						.crop(rect)
						.ok_or_else(|| eyre::eyre!("The selection is outside the display."))?,
				)
			};
			let shaped =
				mask.and_then(|mask| window_image::apply_rgba_shape(image.as_image(), mask));
			let window_shape = shaped.is_some();
			let image = shaped.map_or(image, |rgba| Arc::new(RgbaExportImage::from_image(rgba)));

			match effect {
				HostEffectKind::RecognizeText => {
					ocr::recognize(image.as_image()).await.map(Export::Text)
				},
				HostEffectKind::CopyCapture | HostEffectKind::SaveCapture => {
					let image = if let Some(framing) = framing {
						framing.render(image, scale, window_shape)?
					} else {
						image
					};
					let bytes = compression.encode_with_screen_scale(image.as_image(), scale)?;

					if effect == HostEffectKind::CopyCapture {
						Ok(Export::Png(bytes))
					} else {
						platform::save_image(ScreenshotFormat::Sdr, &bytes).map(|_| Export::Saved)
					}
				},
			}
		});

		cx.spawn_in(window, async move |this, cx| {
			let output = task.await;

			drop(progress);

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

		match result {
			Ok(Delivery::Complete) => {
				platform::capture_event(self.capture_id, "capture.export", "success=true");

				window.remove_window();
			},
			Ok(Delivery::NoText) => {
				if let Some(notice) = notice {
					notice.show("No text found in this selection.", cx);
				}

				window.remove_window();
			},
			Err(error) => {
				tracing::error!(%error, ?effect, "Export failed");

				match effect {
					HostEffectKind::RecognizeText => {
						if let Some(notice) = notice {
							notice.show(ocr::failure_message(&error), cx);
						}

						window.remove_window();
					},
					HostEffectKind::CopyCapture | HostEffectKind::SaveCapture => {
						let message = if matches!(effect, HostEffectKind::CopyCapture) {
							"Could not copy this capture."
						} else {
							"Could not save this capture."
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

		editor.revision = editor.revision.wrapping_add(1);

		if editor.rendering {
			return;
		}

		let revision = editor.revision;

		editor.rendering = true;

		let job = editor.job(r);
		let hdr = self.frame.format == ScreenshotFormat::Hdr;
		let task = cx.background_executor().spawn(async move { job.preview(hdr) });

		self.edit_task = Some(cx.spawn_in(window, async move |this, cx| {
			let result = task.await;
			let _ = this.update_in(cx, |this, w, cx| {
				if let Some(editor) = &mut this.editor {
					editor.rendering = false;

					match result {
						Ok(image) => editor.preview = image,
						Err(error) => tracing::warn!(%error,"Annotation preview failed"),
					}

					if editor.revision != revision {
						this.refresh_edit(w, cx);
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
		let y = f64::from(f32::from(pos.y)) + f64::from(m.origin.y);
		let tool = self
			.core
			.scene_model()
			.toolbar_items
			.iter()
			.find(|t| t.selected)
			.map_or(ToolbarItemKind::Pointer, |t| t.kind);
		let area = DisplayPointRect::new(
			r.x.into(),
			(-f64::from(r.y)) - f64::from(r.height),
			r.width.into(),
			r.height.into(),
		);
		let edit_x = x - f64::from(r.x);
		let edit_y = f64::from(r.y) + f64::from(r.height) - y;

		if matches!(phase, Phase::Down)
			&& tool == ToolbarItemKind::Pointer
			&& self.editable
			&& self.editor.as_ref().is_none_or(|e| e.is_empty())
		{
			self.transform = rsnap_capture_core::frozen_selection_transform_hit_test(
				x, -y, area, 8., 4.,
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

		if let Some(mut input) = self.transform
			&& matches!(phase, Phase::Drag | Phase::Up)
		{
			input.point_x = x;
			input.point_y = -y;

			if let Some(next) = rsnap_capture_core::frozen_selection_transform_rect(input) {
				let rect = |r: DisplayPointRect| {
					GlobalRect::new(
						r.x.round() as i32,
						(-r.y - r.height).round() as i32,
						r.width.round() as u32,
						r.height.round() as u32,
					)
				};
				let next = rect(next);
				let original = rect(input.initial_selection);

				if next != r {
					self.core.handle_host_report(HostReport::FreezeSnapshotCommitted {
						selection: next,
					});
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

			return;
		}

		if matches!(phase, Phase::Down)
			&& self.editor.is_none()
			&& let Some(image) = self.frame.crop(r)
		{
			self.editor = Some(super::editor::Editor::new(image));
		}

		let Some(editor) = &mut self.editor else { return };

		if matches!(phase, Phase::Down) && tool == ToolbarItemKind::Text {
			self.ime = text_input::Composition { anchor: pos, ..Default::default() };
		}

		let changed = match phase {
			Phase::Down => editor.begin(tool, edit_x, edit_y, r),
			Phase::Drag => editor.drag(edit_x, edit_y, r),
			Phase::Up => editor.end(r),
			Phase::Move => false,
		};

		if changed {
			if editor.can_undo() {
				self.redo_frames.clear();
			}

			self.refresh_edit(w, cx);
		}
	}
	fn choose_scroll(&mut self, cx: &mut Context<Self>) {
		if self.busy || self.scroll.is_some() || self.editor.as_ref().is_some_and(|e| !e.is_empty())
		{
			return;
		}

		let Some(r) = self.core.scene_model().frozen_selection else { return };

		self.scroll_choice = Some(self.scroll_controls_frame(r));
		self.scroll_error = None;

		platform::capture_event(self.capture_id, "capture.scroll_capture_ready", "mode=choice");

		cx.notify();
	}
	fn cancel_scroll_choice(&mut self, cx: &mut Context<Self>) {
		self.scroll_choice = None;
		self.scroll_error = None;

		cx.notify();
	}
	fn begin_scroll(&mut self, mode: scroll::Mode, w: &Window, cx: &mut Context<Self>) {
		let Some(frame) = self.scroll_choice.filter(|_| !self.busy) else { return };
		let Some(r) = self.core.scene_model().frozen_selection else { return };
		let manual = if mode == scroll::Mode::Manual {
			let ready = scroll::ManualSource::find(w, r).and_then(|source| {
				platform::native_view(w)
					.and_then(|view| view.window())
					.and_then(|native| {
						let display = native.screen()?.frame();
						let (x, y, width, height) = frame;
						let panel = selection::rect(
							display.origin.x + f64::from(x),
							display.max().y - f64::from(y + height),
							width.into(),
							height.into(),
						);

						Some((source, native, panel))
					})
					.ok_or("Could not open the scroll capture controls.")
			});

			match ready {
				Ok(ready) => Some(ready),
				Err(message) => {
					self.scroll_error = Some(message);

					cx.notify();

					return;
				},
			}
		} else {
			None
		};
		let Some(base) = self.frame.crop(r) else { return };
		let Ok(stitcher) = ScrollStitchSession::new(base.into_image(), 192) else {
			return;
		};
		let hdr = if self.frame.format == ScreenshotFormat::Hdr {
			let Some(native) = self.frame.native_crop(r) else {
				return;
			};

			Some(vec![native])
		} else {
			None
		};
		let stitcher = ScrollImages { sdr: stitcher, hdr };
		let m = self.frame.monitor;
		let area = RectPoints::new(
			(r.x - m.origin.x) as u32,
			(r.y - m.origin.y) as u32,
			r.width,
			r.height,
		);
		let crop = area.scaled(m.scale_factor());
		let window_id = self.window_id;
		let capture_id = self.capture_id;
		let hdr_region = (self.frame.format == ScreenshotFormat::Hdr).then_some(area);
		let source = manual.as_ref().map(|(source, _, _)| *source);
		let purpose = source.map_or(StreamPurpose::Scroll(hdr_region), |source| {
			StreamPurpose::ManualScroll { source: source.id, hdr_region }
		});

		self.busy = true;
		self.scroll_error = None;

		cx.notify();

		cx.spawn_in(w, async move |this, cx| {
			let feed = capture::opened_feed(m.id, purpose, window_id).await;
			let started = this.update_in(cx, |this, w, cx| {
				let session = feed.map_err(|_| "Cannot start scroll capture.").and_then(|feed| {
					scroll::ScrollCapture::begin(stitcher, r, w, mode).map(|scroll| (feed, scroll))
				});
				let (feed, scroll) = match session {
					Ok(session) => session,
					Err(message) => {
						this.busy = false;
						this.scroll_error = Some(message);

						cx.notify();

						return false;
					},
				};

				this.observe_scroll(feed, scroll, source, crop, cx);

				true
			});

			if started.is_ok_and(|started| started) {
				if let Some((_, native, panel)) = manual {
					// The compact panel retains the clicked area. Resize outside the
					// update because AppKit can call GPUI back synchronously.
					native.setHidesOnDeactivate(false);
					native.setFrame_display(panel, true);
				}

				let _ = this.update_in(cx, |this, _, cx| {
					this.busy = false;
					this.scroll_choice = None;

					cx.notify();
				});

				platform::capture_event(
					capture_id,
					"capture.scroll_capture_started",
					&format!("mode={} width={} height={}", mode.name(), crop.width, crop.height),
				);
			}
		})
		.detach();
	}
	fn observe_scroll(
		&mut self,
		mut feed: LiveFeed,
		scroll: scroll::ScrollCapture,
		source: Option<scroll::ManualSource>,
		crop: RectPoints,
		cx: &mut Context<Self>,
	) {
		let (tx, rx) = async_channel::bounded(1);

		cx.spawn(async move |this, cx| {
			while let Ok(update) = rx.recv().await {
				if this.update(cx, |this, cx| this.update_scroll(update, cx)).is_err() {
					break;
				}
			}
		})
		.detach();
		self.scroll_task = Some(cx.background_executor().spawn(scroll::observe(
			ScrollFrames {
				wake: feed.wake.clone(),
				latest: feed.latest(),
				hdr_region: feed.hdr_region.take(),
				manual_source: source,
			},
			scroll.stitcher.clone(),
			crop,
			scroll.preview.clone(),
			tx,
		)));
		self.live = Some(feed);
		self.scroll = Some(scroll);
	}
	fn update_scroll(&mut self, update: scroll::Update, cx: &mut Context<Self>) {
		let Some(scroll) = &mut self.scroll else { return };
		let scroll::Update::Preview(preview) = update else {
			scroll.hint_timer.take();

			scroll.hint = Hint::SourceChanged;

			self.live.take();
			cx.notify();

			return;
		};
		let changed = preview.gap != scroll.preview.gap;

		scroll.preview = preview;

		if changed {
			let (next, later, millis) = if scroll.preview.gap {
				(Hint::Pending, Hint::Gap, 250)
			} else if scroll.hint == Hint::Gap {
				(Hint::Reconnected, Hint::Quiet, 1_200)
			} else {
				(Hint::Quiet, Hint::Quiet, 0)
			};

			scroll.hint = next;
			scroll.hint_timer = (next != later).then(|| {
				let timer = cx.background_executor().timer(Duration::from_millis(millis));

				cx.spawn(async move |this, cx| {
					timer.await;

					let _ = this.update(cx, |this, cx| {
						if let Some(scroll) = &mut this.scroll {
							scroll.hint = later;

							cx.notify();
						}
					});
				})
			});
		}

		cx.notify();
	}
	fn center(&mut self, cx: &mut Context<Self>) {
		if !self.editable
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
	fn remember_frame(&mut self, original: GlobalRect) {
		self.edit_task = None;
		self.editor = None;

		self.undo_frames.push(original);
		self.redo_frames.clear();
	}
	fn step_frame(&mut self, redo: bool) {
		let Some(current) = self.core.scene_model().frozen_selection else { return };
		let next = if redo {
			let Some((rect, editor)) = self.redo_frames.pop() else { return };

			self.undo_frames.push(current);

			self.editor = editor;

			rect
		} else {
			let Some(rect) = self.undo_frames.pop() else { return };
			let mut editor = self.editor.take().filter(|e| e.can_redo());

			if let Some(e) = &mut editor {
				e.rendering = false;
				e.preview = None;
			}

			self.redo_frames.push((current, editor));

			rect
		};

		self.edit_task = None;

		self.core.handle_host_report(HostReport::FreezeSnapshotCommitted { selection: next });
	}
	fn tool(&mut self, item: ToolbarItemKind, w: &mut Window, cx: &mut Context<Self>) {
		if item == ToolbarItemKind::AutoCenter {
			self.center(cx);

			return;
		}

		let history = matches!(item, ToolbarItemKind::Undo | ToolbarItemKind::Redo);

		if history && (self.busy || self.scroll.is_some() || self.transform.is_some()) {
			return;
		}

		let text = self.editor.as_mut().is_some_and(|e| e.finish_text());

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
	}
	fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
		if self.drain_native_pointer(window, cx) {
			self.request_live_frame(display_clock::Change::Pointer, window, cx);
		}

		let stroke = &event.keystroke;

		if self.scroll_choice.is_some() && self.scroll.is_none() {
			match stroke.key.as_str() {
				"escape" if self.busy => self.dispatch(HostEvent::CancelRequested, window, cx),
				"escape" => self.cancel_scroll_choice(cx),
				"enter" if !stroke.modifiers.platform && !stroke.modifiers.control => {
					let mode = if stroke.modifiers.alt {
						scroll::Mode::Anywhere
					} else {
						scroll::Mode::Manual
					};

					self.begin_scroll(mode, window, cx);
				},
				_ => {},
			}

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
					if editor.finish_text() {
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
			"space" => HostEvent::CopyRequested,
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

fn compose_hdr_export(
	frame: &DesktopFrame,
	rect: GlobalRect,
	scroll: Option<&Mutex<ScrollImages>>,
	edited: Option<&RenderJob>,
	framing: Option<&FrameEffect>,
	mask: Option<&CGImage>,
) -> Result<CFRetained<CGImage>> {
	let scale = frame.monitor.scale_factor_x1000;
	let source = if let Some(scroll) = scroll {
		let strips = scroll
			.lock()
			.map_err(|_| eyre::eyre!("Scroll capture stopped."))?
			.hdr
			.clone()
			.ok_or_else(|| eyre::eyre!("Missing HDR scroll frames."))?;

		hdr::stitch(&strips)?
	} else {
		frame
			.native_crop(rect)
			.ok_or_else(|| eyre::eyre!("The selection is outside the display."))?
	};

	if let Some(mask) = mask {
		let edited = hdr::compose(source, edited, None, false, scale)?;
		let shaped = window_image::apply_shape(&edited, mask);
		let window_shape = shaped.is_some();

		hdr::compose(shaped.unwrap_or(edited), None, framing, window_shape, scale)
	} else {
		hdr::compose(source, edited, framing, false, scale)
	}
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
