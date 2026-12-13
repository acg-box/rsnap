use gpui::Div;
use gpui::ElementInputHandler;
use gpui::Stateful;
use gpui::{
	Context, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
	MouseUpEvent, ParentElement as _, Render, Styled as _, Window, prelude::FluentBuilder as _,
};
use image::RgbaImage;
use objc2_quartz_core::CATransaction;

use crate::macos::foreground::{Chrome, Content};
use crate::macos::material::Frame;
use crate::macos::material::{self, Backdrop};
use crate::macos::overlay::chrome::{self, HALO, TOOLBAR_HEIGHT};
use crate::macos::overlay::{Overlay, Phase};
use crate::macos::platform;
use crate::macos::selection::Selection;
use rsnap_capture_core::RectPoints;
use rsnap_capture_core::Rgb;
use rsnap_capture_core::{
	CaptureMode, DisplayPointRect, GlobalRect, HostEvent, ScrollMinimapInput,
};

impl Overlay {
	fn capture_surface(&self, cx: &mut Context<Self>) -> Stateful<Div> {
		let live = self.core.scene_model().mode == CaptureMode::Live;
		let scrolling = self.scroll.is_some();

		if let Some(material) = &self.material {
			material
				.selection
				.set_hit_region(scrolling || (live && (self.quick || !material.liquid)));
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
	fn minimap(&self, r: GlobalRect, dark: bool) -> Option<Div> {
		let preview = &self.scroll.as_ref()?.preview;
		let m = self.frame.monitor;
		let plan = rsnap_capture_core::scroll_minimap_plan(ScrollMinimapInput {
			selection: DisplayPointRect::new(
				(r.x - m.origin.x).into(),
				f64::from(m.height) - f64::from(r.y - m.origin.y) - f64::from(r.height),
				r.width.into(),
				r.height.into(),
			),
			bounds: DisplayPointRect::new(0., 0., m.width.into(), m.height.into()),
			export_width: preview.dimensions.0.into(),
			export_height: preview.dimensions.1.into(),
			preferred_width: 96.,
			minimum_width: 44.,
			gap: 10.,
			margin: 10.,
			image_inset: 3.,
			viewport_top_pixels: preview.top.into(),
			viewport_height_pixels: f64::from(r.height) * f64::from(m.scale_factor()),
		})?;
		let f = plan.frame;
		let local = |part: DisplayPointRect| {
			(
				(part.x - f.x) as f32,
				(f.height - (part.y - f.y) - part.height) as f32,
				part.width as f32,
				part.height as f32,
			)
		};
		let mut view = chrome::frame((
			f.x as f32,
			(f64::from(m.height) - f.y - f.height) as f32,
			f.width as f32,
			f.height as f32,
		))
		.rounded(gpui::px(9.))
		.bg(gpui::rgba(0x000000b8))
		.shadow(vec![gpui::BoxShadow {
			inset: false,
			color: gpui::rgba(0x00000052).into(),
			offset: gpui::point(gpui::px(0.), gpui::px(2.)),
			blur_radius: gpui::px(12.),
			spread_radius: gpui::px(0.),
		}])
		.child(
			chrome::frame(local(plan.image_frame))
				.rounded(gpui::px(6.))
				.overflow_hidden()
				.child(gpui::img(preview.image.clone()).size_full()),
		);

		if let Some(marker) = plan.viewport_frame {
			view = view.child(
				chrome::frame(local(marker))
					.bg(gpui::rgba(0xffffff21))
					.border_1()
					.border_color(gpui::rgba(0xffffffe0)),
			);
		}

		view = view.child(
			gpui::div()
				.absolute()
				.size_full()
				.rounded(gpui::px(9.))
				.border_1()
				.border_color(gpui::rgba(if dark { 0xffffffe0 } else { 0x000000e0 })),
		);

		Some(view)
	}
}

impl Overlay {
	// Clear glass shows the document behind the toolbar, which can be much
	// lighter or darker than the system appearance. Sample across the icon row.
	fn toolbar_dark(&self, frame: Frame, above: bool, default: bool) -> bool {
		if !self.material.as_ref().is_some_and(|m| m.liquid && m.clear) {
			return default;
		}

		let live = self.live.as_ref().and_then(|feed| feed.snapshot());
		let Some(pixels) = live.as_ref().or(self.frame.pixels.as_ref()) else { return default };
		let m = self.frame.monitor;
		let bounds = DisplayPointRect::new(0., 0., m.width.into(), m.height.into());
		let (x, top, w, height) = frame;
		let h = TOOLBAR_HEIGHT;
		let y = if above { top + height - h } else { top };

		pixels
			.with_pixels(|image| {
				let mut brightness = 0;

				for i in 0..24 {
					let x = f64::from(x) + f64::from(w) * (f64::from(i) + 0.5) / 24.;
					let y = bounds.height - f64::from(y + h * (0.25 + (i % 3) as f32 * 0.25));
					let Some((_, _, rgb)) = image.sample_at(bounds, x, y) else { return default };

					brightness +=
						299 * u32::from(rgb.r) + 587 * u32::from(rgb.g) + 114 * u32::from(rgb.b);
				}

				brightness < 24 * 128_000
			})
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
		let show_primary = frozen || (!self.quick && !dragging);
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
				Some(image) if self.scroll.is_some() => {
					Backdrop::Scrolling(image, self.live.as_ref().and_then(|feed| feed.snapshot()))
				},
				Some(_) => Backdrop::Frozen,
				None => Backdrop::Live,
			};

			mat.place(show_primary.then_some(primary), loupe, desktop);

			if show_primary {
				let content = if frozen {
					let items = scene
						.toolbar_items
						.iter()
						.map(|i| {
							(
								chrome::glyph(i.kind),
								self.selected(i.kind, i.selected),
								self.enabled(i.kind, i.enabled),
							)
						})
						.collect();

					Content::Toolbar { items, above: grows_up }
				} else {
					Content::Hud { position: self.coordinates(), rgb, hint: self.hud_hint }
				};

				mat.foreground.update(mat.foreground_frame(primary), Chrome { content, dark });
			} else {
				mat.foreground.hide();
			}

			let selection = selection.map(|r| {
				let rect = mat.local((
					(r.x - m.origin.x) as f32,
					(r.y - m.origin.y) as f32,
					r.width as f32,
					r.height as f32,
				));

				(r, rect)
			});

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
					&& self.editable
					&& self.scroll.is_none()
					&& self.editor.as_ref().is_none_or(|e| e.is_empty()),
				inward: self.inward_handles,
				dimensions: (frozen || dragging).then(|| {
					self.scroll.as_ref().map_or_else(
						|| {
							let extent =
								RectPoints::new(0, 0, r.width, r.height).scaled(m.scale_factor());

							(extent.width, extent.height)
						},
						|s| s.preview.dimensions,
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

		if let Some(direct) = &self.direct_sample {
			if self.busy || self.core.scene_model().status_message.is_some() {
				return (None, None);
			}

			return self
				.live
				.as_ref()
				.map_or_else(|| (None, None), |feed| direct.sample(feed, (x, y), loupe));
		}
		#[cfg(feature = "hud-bench")]
		if let Some(feed) = &self.live {
			return feed.pointer_sample(monitor, x, y, side);
		}

		self.frame
			.pixels
			.as_ref()
			.map(|p| p.pointer_sample(monitor, x, y, side))
			.unwrap_or_default()
	}

	pub(super) fn refresh_sample(&self, cx: &mut Context<Self>) {
		let scene = self.core.scene_model();

		if self.quick || scene.live_selection_preview.is_some() {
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
		let show_hud = !self.quick && !dragging;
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

			self.place_native(primary, loupe_frame, rgb, dark, false);
			mat.live_chrome.show(mat, show_hud.then_some(primary), loupe, pointer, dark);

			if let Some(direct) = &self.direct_sample {
				if show_hud && !self.busy && scene.status_message.is_none() {
					direct.update(
						mat,
						pointer,
						[Some(primary), loupe_frame],
						scene.highlighted_window.and_then(|w| w.global_rect()),
					);
				} else {
					direct.hide(mat);
				}
			}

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

		if !self.quick && !dragging {
			root = root.child(chrome::surface(self.material.as_ref(), primary, dark));

			if let Some(loupe) = loupe {
				root = root.child(loupe.element(self.material.as_ref(), dark));
			}
		}
		if !self.quick {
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
			let editable = self.editable;
			let source =
				if self.quick { "mode=live source=quick" } else { "mode=live source=live" };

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
			&& let Some(image) = self.editor.as_ref().and_then(|e| e.preview.clone())
		{
			root = root.child(
				gpui::img(image)
					.absolute()
					.left(gpui::px((r.x - m.origin.x) as f32))
					.top(gpui::px((r.y - m.origin.y) as f32))
					.w(gpui::px(r.width as f32))
					.h(gpui::px(r.height as f32)),
			);
		}

		let dark = matches!(
			window.appearance(),
			gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
		);
		let (primary, grows_up) = if let Some(selection) = scene.frozen_selection {
			self.toolbar_layout(selection, self.scroll.is_some())
		} else {
			let hud = self.hud_bounds();

			(hud, hud.1 > m.height as f32 * 0.5)
		};
		let dark = if frozen { self.toolbar_dark(primary, grows_up, dark) } else { dark };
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

		if let Some(message) = scene
			.status_message
			.clone()
			.or_else(|| self.scroll.as_ref()?.hint.message().map(str::to_owned))
		{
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
