use gpui::{
	Context, Corners, Div, ElementInputHandler, InteractiveElement as _, IntoElement, MouseButton,
	MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Render, ScrollEvent,
	Stateful, Styled as _, Window, prelude::FluentBuilder as _,
};
use image::RgbaImage;
use objc2_quartz_core::CATransaction;

use crate::macos::{
	editor,
	foreground::{Chrome, Content},
	material::{self, Backdrop, Frame},
	overlay::{
		Overlay, Phase,
		chrome::{self, HALO, TOOLBAR_HEIGHT},
	},
	platform, scroll,
	selection::Selection,
};
use rsnap_capture_core::{
	BgraFrameView, CaptureMode, DisplayPointRect, GlobalRect, HostEvent, RectPoints, Rgb,
	ScrollMinimapInput, scroll_stitching,
};

impl Overlay {
	fn capture_surface(&self, cx: &mut Context<Self>) -> Stateful<Div> {
		let live = self.core.scene_model().mode == CaptureMode::Live;
		let scrolling = self.scroll.is_some();

		if let Some(material) = &self.material {
			material
				.selection
				.set_hit_region(scrolling || (live && (!self.shows_sampler() || !material.liquid)));
		}

		gpui::div()
			.bg(if (live || scrolling) && self.material.is_none() {
				gpui::rgba(0x00000001)
			} else {
				gpui::rgba(0)
			})
			.id("capture")
			.size_full()
			.relative()
			.overflow_hidden()
			.track_focus(&self.focus)
			.on_key_down(cx.listener(Self::key))
			.on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
				if !this.busy
					&& let Some(editor) = &mut this.editor
					&& editor.stitched()
					&& let Some(r) = this.core.scene_model().frozen_selection
				{
					editor.scroll(r, -f32::from(e.delta.pixel_delta(gpui::px(32.)).y));
					cx.notify();
				}
			}))
			.on_mouse_down(
				MouseButton::Right,
				cx.listener(|this, _: &MouseDownEvent, w, cx| {
					this.dispatch(HostEvent::CancelRequested, w, cx)
				}),
			)
			.on_mouse_down(
				MouseButton::Left,
				cx.listener(|this, e: &MouseDownEvent, w, cx| {
					this.pointer_event(e.position, Phase::Down, w, cx)
				}),
			)
			.on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, w, cx| {
				this.pointer_event(
					e.position,
					if e.pressed_button == Some(MouseButton::Left) {
						Phase::Drag
					} else {
						Phase::Move
					},
					w,
					cx,
				)
			}))
			.on_mouse_up(
				MouseButton::Left,
				cx.listener(|this, e: &MouseUpEvent, w, cx| {
					this.pointer_event(e.position, Phase::Up, w, cx)
				}),
			)
	}
}

impl Overlay {
	fn scroll_dimensions(&self, preview: &scroll::Preview) -> (u32, u32) {
		let end = match self.editor.as_ref().map(|e| &e.preview) {
			Some(editor::Preview::Scrolling { annotated_end, .. }) => *annotated_end,
			_ => 0,
		};

		preview.selected_dimensions(end)
	}

	fn minimap(&self, r: GlobalRect, dark: bool) -> Option<Div> {
		let scroll = self.scroll.as_ref()?;
		let preview = &scroll.preview;
		let (output_width, output_height) = self.scroll_dimensions(preview);
		let image = match self.editor.as_ref().map(|e| &e.preview) {
			Some(editor::Preview::Scrolling { thumbnail, .. }) => thumbnail,
			_ if self.editor.as_ref().is_some_and(|e| e.rendering || e.preview_failed) =>
				return None,
			_ => &preview.image,
		}
		.clone();
		let m = self.frame.monitor;
		let plan = rsnap_capture_core::scroll_minimap_plan(ScrollMinimapInput {
			selection: DisplayPointRect::new(
				(r.x - m.origin.x).into(),
				f64::from(m.height) - f64::from(r.y - m.origin.y) - f64::from(r.height),
				r.width.into(),
				r.height.into(),
			),
			bounds: DisplayPointRect::new(0., 0., m.width.into(), m.height.into()),
			export_width: output_width.into(),
			export_height: output_height.into(),
			preferred_width: 96.,
			minimum_width: 44.,
			gap: 10.,
			margin: 10.,
			image_inset: 0.,
			viewport_top_pixels: preview.top.into(),
			viewport_height_pixels: preview.viewport_height.into(),
		})?;
		let f = plan.image_frame;
		let width = f.width as f32;
		let height = f.height as f32;
		let radius = gpui::px(8_f32.min(width.min(height) / 2.));
		// Fit only the saved rows. Clip the cached texture at the same sample
		// boundary as a forward capture, without stretching the excluded tail.
		let rows = scroll_stitching::preview_height(
			output_height,
			image.size(0).width.into(),
			output_width,
		);
		let pending = (u32::from(image.size(0).height) < rows).then(|| preview.image.clone());
		let thumbnail = gpui::canvas(
			|_, _, _| (),
			move |bounds, _, window, _| {
				// A marked thumbnail can finish one frame behind the live page.
				// Fill new rows from the current page and keep the marks anchored.
				for frame in pending.into_iter().chain([image]) {
					let mut full = bounds;

					full.size.height *= frame.size(0).height.0 as f32 / rows as f32;

					if let Err(error) =
						window.paint_image(bounds, full, Corners::all(radius), frame, 0, false)
					{
						tracing::warn!(%error, "Could not paint scroll preview");
					}
				}
			},
		)
		.size_full();
		let mut view = chrome::frame((
			f.x as f32,
			(f64::from(m.height) - f.y - f.height) as f32,
			width,
			height,
		))
		.rounded(radius)
		.shadow(vec![gpui::BoxShadow {
			inset: false,
			color: gpui::rgba(0x00000042).into(),
			offset: gpui::point(gpui::px(0.), gpui::px(2.)),
			blur_radius: gpui::px(10.),
			spread_radius: gpui::px(0.),
		}])
		.child(thumbnail)
		.child(
			chrome::frame((0., 0., width, height))
				.rounded(radius)
				.border(gpui::px(0.5))
				.border_color(gpui::rgba(if dark { 0xffffff59 } else { 0x00000038 })),
		);

		// The marker is useful only once the page extends beyond one screen.
		if let Some(marker) = plan.viewport_frame
			&& marker.height < f.height - 0.5
		{
			let top = (f.height - (marker.y - f.y) - marker.height) as f32;
			let h = marker.height as f32;
			let accent = if dark { 0x54acff } else { 0x007aff };

			view = view.child(
				chrome::frame((0., top, width, h))
					.rounded(radius.min(gpui::px(h / 2.)))
					.bg(gpui::rgb(accent).alpha(0.08))
					.border(gpui::px(1.5_f32.min(h / 2.)))
					.border_color(gpui::rgb(accent)),
			);
		}

		Some(view)
	}
}

impl Overlay {
	// Choose foreground contrast from the document under Clear glass, not the system theme.
	fn glass_dark(&self, frame: Frame, above: bool, default: bool) -> bool {
		if !self.material.as_ref().is_some_and(|m| m.liquid && m.clear) {
			return default;
		}

		let m = self.frame.monitor;
		let bounds = DisplayPointRect::new(0., 0., m.width.into(), m.height.into());
		let (x, top, w, height) = frame;
		let h = TOOLBAR_HEIGHT;
		let y = if above { top + height - h } else { top };
		let sample = |image: BgraFrameView<'_>| {
			let mut brightness = 0;

			for i in 0..24 {
				let x = f64::from(x) + f64::from(w) * (f64::from(i) + 0.5) / 24.;
				let y = bounds.height - f64::from(y + h * (0.25 + (i % 3) as f32 * 0.25));
				let Some((_, _, rgb)) = image.sample_at(bounds, x, y) else { return default };

				brightness +=
					299 * u32::from(rgb.r) + 587 * u32::from(rgb.g) + 114 * u32::from(rgb.b);
			}

			brightness < 24 * 128_000
		};

		// Reuse the existing read lock while the picker follows the pointer.
		if let Some(sampler) = &self.sampler {
			return sampler.view().map_or(default, sample);
		}

		let live = self.live.as_ref().and_then(|feed| feed.snapshot());

		live.as_ref()
			.or(self.frame.pixels.as_ref())
			.and_then(|p| p.with_pixels(sample))
			.unwrap_or(default)
	}

	fn place_native(
		&self,
		primary: Frame,
		loupe: Option<Frame>,
		rgb: Option<Rgb>,
		dark: bool,
		grows_up: bool,
	) {
		let scene = self.core.scene_model();
		let frozen = scene.mode == CaptureMode::Frozen;
		let dragging = !frozen && scene.live_selection_preview.is_some();
		let show_primary = frozen || (self.shows_sampler() && !dragging);
		let m = self.frame.monitor;
		let selection = scene
			.frozen_selection
			.or(scene.live_selection_preview)
			.or_else(|| scene.highlighted_window.and_then(|w| w.global_rect()));

		if let Some(mat) = &self.material {
			if !frozen {
				mat.follow(
					(f32::from(self.pointer.x), f32::from(self.pointer.y)),
					show_primary.then_some(primary),
					loupe,
				);
			}

			let desktop = match self.frame.native_image.as_deref().filter(|_| frozen) {
				Some(image) if self.scroll.is_some() =>
					Backdrop::Scrolling(image, self.live.as_ref().and_then(|feed| feed.snapshot())),
				Some(image) => Backdrop::Frozen(image),
				None => Backdrop::Live,
			};

			mat.place(show_primary.then_some(primary), loupe, desktop);

			if show_primary {
				let content = if frozen {
					Content::Toolbar { items: self.toolbar_glyphs(), above: grows_up }
				} else {
					Content::Hud { position: self.coordinates(), rgb, hint: self.hud_hint }
				};

				mat.foreground.update(mat.foreground_frame(primary), Chrome { content, dark });
			} else {
				mat.foreground.hide();
			}

			let selection = selection.map(|r| (r, mat.local(self.selection_frame(r))));

			if let Some(hover) = &mat.hover {
				let rect =
					selection.filter(|_| !frozen && !dragging && !self.busy).map(|(_, rect)| rect);

				hover.update(rect, dark, f64::from(m.scale_factor()));
			}

			mat.selection.update(selection.map(|(r, rect)| Selection {
				rect,
				glass: show_primary.then(|| mat.local(primary)),
				loupe: loupe.map(|frame| mat.local(frame)),
				handles: frozen
					&& self.editable()
					&& self.scroll.is_none()
					&& self.editor.as_ref().is_none_or(|e| e.is_empty()),
				inward: self.inward_handles,
				dimensions: (frozen || dragging).then(|| {
					self.scroll.as_ref().map_or_else(
						|| {
							if let Some(editor) = &self.editor {
								return editor.dimensions();
							}

							let extent =
								RectPoints::new(0, 0, r.width, r.height).scaled(m.scale_factor());

							(extent.width, extent.height)
						},
						|s| self.scroll_dimensions(&s.preview),
					)
				}),
				scale: m.scale_factor().into(),
			}));
		}
	}

	fn sample_pointer(&self, loupe: bool) -> (Option<Rgb>, Option<RgbaImage>) {
		let monitor = self.frame.monitor;
		let (x, y) = (f32::from(self.pointer.x), f32::from(self.pointer.y));
		let side = loupe.then_some(chrome::Loupe::CELLS);

		#[cfg(feature = "hud-bench")]
		if let Some(feed) = &self.live {
			return feed.pointer_sample(monitor, x, y, side);
		}

		self.sampler.as_ref().map(|s| s.sample(monitor, x, y, side)).unwrap_or_default()
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn refresh_sample(&self, cx: &mut Context<Self>) {
		let scene = self.core.scene_model();

		if !self.shows_sampler() || scene.live_selection_preview.is_some() {
			return;
		}

		let Some(mat) = &self.material else {
			cx.notify();

			return;
		};
		let (rgb, patch) = self.sample_pointer(scene.hud.loupe_visible);

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		mat.foreground.sample(rgb);

		if scene.hud.loupe_visible {
			mat.live_chrome.sample(patch);
		}

		CATransaction::commit();
	}

	pub(super) fn update_live(&self, w: &Window) {
		let dark = matches!(
			w.appearance(),
			gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
		);

		self.update_live_at(self.hud_bounds(), dark);
	}

	fn update_live_at(&self, primary: Frame, dark: bool) -> Option<chrome::Loupe> {
		let scene = self.core.scene_model();
		let m = self.frame.monitor;
		let dragging = scene.live_selection_preview.is_some();
		let pointer = (f32::from(self.pointer.x), f32::from(self.pointer.y));
		let show_hud = self.shows_sampler() && !dragging;
		let show_loupe = show_hud && scene.hud.loupe_visible;
		let (rgb, patch) = if show_hud { self.sample_pointer(show_loupe) } else { (None, None) };
		let loupe = if show_loupe {
			Some(chrome::Loupe::new(primary, pointer, (m.width as f32, m.height as f32), patch))
		} else {
			None
		};

		if let Some(mat) = &self.material {
			// Publish the position, glass, text, and sampled pixels in the same transaction.
			CATransaction::begin();
			CATransaction::setDisableActions(true);

			let loupe_frame = loupe.as_ref().map(|l| l.frame);
			let dark = if show_hud { self.glass_dark(primary, false, dark) } else { dark };

			self.place_native(primary, loupe_frame, rgb, dark, false);
			mat.live_chrome.show(mat, show_hud.then_some(primary), loupe, pointer, dark);

			CATransaction::commit();

			None
		} else {
			loupe
		}
	}

	fn live_chrome(
		&self,
		mut root: Stateful<Div>,
		primary: Frame,
		loupe: Option<chrome::Loupe>,
		dark: bool,
	) -> Stateful<Div> {
		let dragging = self.core.scene_model().live_selection_preview.is_some();
		let pointer = (f32::from(self.pointer.x), f32::from(self.pointer.y));

		if self.shows_sampler() && !dragging {
			root = root.child(chrome::surface(self.material.as_ref(), primary, dark));

			if let Some(loupe) = loupe {
				root = root.child(loupe.element(self.material.as_ref(), dark));
			}
		}
		if self.shows_sampler() {
			let scale = f64::from(self.frame.monitor.scale_factor());

			for (outer, width, color) in material::sampling_halo_rings(scale) {
				let outer = outer as f32;
				let frame = (pointer.0 - outer, pointer.1 - outer, 2. * outer, 2. * outer);

				root = root.child(
					chrome::frame(frame)
						.rounded_full()
						.border(gpui::px(width as f32))
						.border_color(gpui::rgba(color)),
				);
			}

			return root;
		}

		for (diameter, color, shadow, blur) in HALO {
			root = root.child(
				chrome::frame((
					pointer.0 - diameter * 0.5,
					pointer.1 - diameter * 0.5,
					diameter,
					diameter,
				))
				.rounded_full()
				.bg(gpui::rgba(color))
				.when(blur > 0., |disk| {
					disk.shadow(vec![gpui::BoxShadow {
						inset: false,
						color: gpui::rgba(shadow).into(),
						offset: Default::default(),
						blur_radius: gpui::px(blur),
						spread_radius: gpui::px(0.),
					}])
				}),
			);
		}

		root
	}
}
impl Overlay {
	fn report_first_frame(&self, mut root: Stateful<Div>, mode: CaptureMode) -> Stateful<Div> {
		if self.presented && self.displayed.get() != Some(mode) {
			let displayed = self.displayed.clone();
			let id = self.capture_id;
			let editable = self.editable();
			let source = "mode=live source=live";

			root = root.child(
				gpui::canvas(
					|_, _, _| (),
					move |_, (), _, _| {
						if displayed.replace(Some(mode)) == Some(mode) {
							return;
						}
						if mode == CaptureMode::Frozen {
							platform::capture_event(
								id,
								"capture_timing.frozen_first_display_handoff",
								&format!("frozenSelectionEditable={editable}"),
							);
						} else {
							platform::capture_event(id, "capture_timing.start_capture", source);
						}
					},
				)
				.absolute()
				.size_full(),
			);
		}

		root
	}
}
impl Render for Overlay {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let scene = self.core.scene_model();
		let frozen = scene.mode == CaptureMode::Frozen;
		let m = self.frame.monitor;
		let mut root = self.capture_surface(cx);

		// The hidden window has no native material until present() attaches it.
		if !self.presented {
			return root;
		}
		if self.frame.native_image.is_some()
			&& self.scroll.is_none()
			&& self.material.is_none()
			&& let Some(image) = self.frame.render_image()
		{
			root = root.child(gpui::img(image).absolute().size_full());
		}

		if let Some(r) = scene.frozen_selection
			&& let Some(editor) = &self.editor
		{
			root = root.child(self.viewport(r, editor));
		}

		let dark = matches!(
			window.appearance(),
			gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
		);
		let (primary, grows_up) = if let Some(selection) = scene.frozen_selection {
			self.toolbar_layout(selection)
		} else {
			let hud = self.hud_bounds();

			(hud, hud.1 > m.height as f32 * 0.5)
		};
		let dark = if frozen { self.glass_dark(primary, grows_up, dark) } else { dark };
		let mut fallback = None;

		if frozen {
			if let Some(mat) = &self.material {
				mat.live_chrome.hide();
			}

			self.place_native(primary, None, None, dark, grows_up);
		} else {
			fallback = self.update_live_at(primary, dark);
		}
		if frozen {
			if let Some(preview) = scene.frozen_selection.and_then(|r| self.minimap(r, dark)) {
				root = root.child(preview);
			}

			root = root.child(self.toolbar(
				chrome::surface(self.material.as_ref(), primary, dark),
				grows_up,
				dark,
				cx,
			));
		} else if self.material.is_none() {
			root = self.live_chrome(root, primary, fallback, dark);
		}

		if let Some(message) = self
			.scroll_wait
			.and_then(scroll::waiting_message)
			.or_else(|| scene.status_message.clone())
			.or_else(|| self.scroll.as_ref()?.hint.message().map(str::to_owned))
			.or_else(|| {
				self.scroll
					.as_ref()?
					.input
					.needs_scroll_modifier()
					.then(|| t!("Hold ⌥ to scroll.").to_owned())
			}) {
			root = root.child(chrome::status_message(primary, grows_up, m.height as f32, message));
		}

		if self.editor.as_ref().is_some_and(|e| e.editing_text()) {
			let entity = cx.entity();
			let focus = self.focus.clone();
			let anchor = self.ime.anchor;

			root = root.child(
				gpui::canvas(
					|_, _, _| (),
					move |bounds, (), w, cx| {
						w.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
					},
				)
				.absolute()
				.left(anchor.x)
				.top(anchor.y)
				.w(gpui::px(2.))
				.h(gpui::px(22.)),
			);
		}

		self.report_first_frame(root, scene.mode)
	}
}
