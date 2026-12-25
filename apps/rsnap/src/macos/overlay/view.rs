use image::RgbaImage;
use objc2_quartz_core::CATransaction;

use crate::macos::{
	editor,
	foreground::{self, Chrome},
	host::{self, Host},
	material::{Backdrop, Frame},
	overlay::{
		Overlay,
		chrome::{Loupe, TOOLBAR_HEIGHT},
		display_clock::Change,
	},
	platform,
	scroll::{self, ScrollCapture},
	selection::Selection,
};
use rsnap_capture_core::{BgraFrameView, CaptureMode, DisplayPointRect, RectPoints, Rgb};

impl Overlay {
	pub(super) fn scroll_dimensions(&self, preview: &scroll::Preview) -> (u32, u32) {
		let end = match self.editor.as_ref().map(|e| &e.preview) {
			Some(editor::Preview::Scrolling { annotated_end, .. }) => *annotated_end,
			_ => 0,
		};

		preview.selected_dimensions(end)
	}

	// Choose foreground contrast from the document under Clear glass, not the system theme.
	fn glass_dark(&self, frame: Frame, above: bool, default: bool) -> bool {
		if !self.material.as_ref().is_some_and(|m| m.liquid && m.clear) {
			return default;
		}

		let m = self.frame.monitor;
		let bounds = self.scroll.as_ref().map_or(
			DisplayPointRect::new(0., 0., m.width.into(), m.height.into()),
			|sc| {
				let r = sc.region;

				DisplayPointRect::new(
					r.x.into(),
					(m.height - r.y - r.height).into(),
					r.width.into(),
					r.height.into(),
				)
			},
		);
		let (x, top, w, height) = frame;
		let h = TOOLBAR_HEIGHT;
		let y = if above { top + height - h } else { top };
		let sample = |image: BgraFrameView<'_>| {
			let mut brightness = 0;

			for i in 0..24 {
				let x = f64::from(x) + f64::from(w) * (f64::from(i) + 0.5) / 24.;
				let y = f64::from(m.height) - f64::from(y + h * (0.25 + (i % 3) as f32 * 0.25));
				let Some((_, _, rgb)) = image.sample_at(bounds, x, y) else { return default };

				brightness +=
					299 * u32::from(rgb.r) + 587 * u32::from(rgb.g) + 114 * u32::from(rgb.b);
			}

			brightness < 24 * 128_000
		};

		// Reuse the existing read lock while the picker follows the pointer.
		if self.scroll.is_none()
			&& let Some(sampler) = &self.sampler
		{
			return sampler.view().map_or(default, sample);
		}
		if self.scroll.is_some() {
			return self
				.live
				.as_ref()
				.and_then(|feed| feed.snapshot())
				.and_then(|p| p.with_pixels(sample))
				.unwrap_or(default);
		}

		self.frame.pixels.as_ref().and_then(|p| p.with_pixels(sample)).unwrap_or(default)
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

			let desktop =
				match (self.frame.native_image.as_deref().filter(|_| frozen), &self.scroll) {
					(Some(image), Some(scroll)) => Backdrop::Scrolling(
						image,
						self.live
							.as_ref()
							.and_then(|feed| feed.snapshot())
							.map(|p| (p, scroll.region)),
					),
					(Some(image), None) => Backdrop::Frozen(image),
					(None, _) => Backdrop::Live,
				};

			mat.place(show_primary.then_some(primary), loupe, desktop);

			if show_primary {
				let content = if frozen {
					foreground::Content::Toolbar { items: self.toolbar_glyphs(), above: grows_up }
				} else {
					foreground::Content::Hud {
						position: self.coordinates(),
						rgb,
						hint: self.hud_hint,
					}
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
		let side = loupe.then_some(Loupe::CELLS);

		#[cfg(feature = "hud-bench")]
		if let Some(feed) = &self.live {
			return feed.pointer_sample(monitor, x, y, side);
		}

		self.sampler.as_ref().map(|s| s.sample(monitor, x, y, side)).unwrap_or_default()
	}

	#[cfg(feature = "hud-bench")]
	pub(super) fn refresh_sample(&self, host: &Host<Self>) {
		let scene = self.core.scene_model();

		if !self.shows_sampler() || scene.live_selection_preview.is_some() {
			return;
		}

		let Some(mat) = &self.material else {
			host.changed();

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

	pub(super) fn update_live(&self, host: &Host<Self>) {
		self.update_live_at(self.hud_bounds(), host::dark(&host.view));
	}

	fn update_live_at(&self, primary: Frame, dark: bool) {
		let scene = self.core.scene_model();
		let m = self.frame.monitor;
		let dragging = scene.live_selection_preview.is_some();
		let pointer = (f32::from(self.pointer.x), f32::from(self.pointer.y));
		let show_hud = self.shows_sampler() && !dragging;
		let show_loupe = show_hud && scene.hud.loupe_visible;
		let (rgb, patch) = if show_hud { self.sample_pointer(show_loupe) } else { (None, None) };
		let loupe = if show_loupe {
			Some(Loupe::new(primary, pointer, (m.width as f32, m.height as f32), patch))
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
		}
	}

	pub(super) fn display(&mut self, host: &Host<Self>) {
		if !self.presented {
			return;
		}

		let scene = self.core.scene_model();
		let mode = scene.mode;
		let frozen = mode == CaptureMode::Frozen;
		let current = scene.frozen_selection;
		let monitor = self.frame.monitor;
		let dark = host::dark(&host.view);
		let (primary, above) = if let Some(r) = current {
			self.toolbar_layout(r)
		} else {
			let hud = self.hud_bounds();

			(hud, hud.1 > monitor.height as f32 * 0.5)
		};
		let dark = if frozen { self.glass_dark(primary, above, dark) } else { dark };

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		if let Some(mat) = &self.material {
			mat.selection.set_hit_region(
				self.scroll.is_some() || (!frozen && (!self.shows_sampler() || !mat.liquid)),
			);

			if let (Some(r), Some(editor)) = (current, &self.editor) {
				let frame = mat.local(self.selection_frame(r));

				self.layers.viewport(
					frame,
					r,
					editor,
					self.scroll.as_ref().is_none_or(ScrollCapture::aligned),
					self.review.draft,
				);
			} else {
				self.layers.hide_viewport();
			}

			if frozen {
				mat.live_chrome.hide();
				self.place_native(primary, None, None, dark, above);
				self.toolbar.show(self.toolbar_model(primary, above, dark));
			} else {
				self.toolbar.hide();
				self.update_live_at(primary, dark);
			}
		}

		self.update_minimap(current, dark);

		let message = self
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
			});

		self.layers.status(host.view.bounds().size, primary, above, message);

		CATransaction::commit();

		if self.displayed.replace(mode) == Some(mode) {
			return;
		}
		if frozen {
			platform::capture_event(
				self.capture_id,
				"capture_timing.frozen_first_display_handoff",
				&format!("frozenSelectionEditable={}", self.editable()),
			);
		} else {
			platform::capture_event(
				self.capture_id,
				"capture_timing.start_capture",
				"mode=live source=live",
			);
		}
	}
}

impl host::Content for Overlay {
	fn sync(&mut self, host: &Host<Self>) {
		if self.scroll.is_some()
			&& let Some(clock) = &self.display_clock
		{
			// The stitcher may publish several samples in one display interval.
			// Keep input state current and submit the last verified geometry once.
			clock.request(Change::Present);
		} else {
			self.display(host);
		}
	}
}
