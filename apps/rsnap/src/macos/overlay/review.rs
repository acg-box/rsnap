//! Edit a finished capture without changing the saved preferences.

use crate::macos::{
	editor::{Editor, Preview},
	host::{Host, Shortcut},
	material::Frame,
	overlay::{Overlay, Phase, chrome::Button},
	settings,
};
use rsnap_capture_core::{
	GlobalRect, HostEffectKind, HostEvent, HostReport, RectPoints, ToolbarItemKind,
};

pub(super) enum Finish {
	Review,
	Cut,
	Export(HostEffectKind),
}

#[derive(Default)]
pub(super) struct Review {
	pub cutting: bool,
	start: Option<u32>,
	pub(super) draft: Option<RectPoints>,
}
impl Review {
	pub fn reset(&mut self) {
		*self = Self::default();
	}

	pub fn pending(&self) -> bool {
		self.start.is_some()
	}
}

impl Overlay {
	pub(super) fn message(&mut self, message: &str, host: &Host<Self>) {
		self.core.handle_host_report(HostReport::StatusMessage { message: message.into() });
		host.changed();
	}

	pub(super) fn finish_scroll(&mut self, action: Finish, host: &Host<Self>) {
		if self.busy || self.editor.as_ref().is_some_and(Editor::dragging) {
			return;
		}

		let Some(r) = self.core.scene_model().frozen_selection else { return };
		let Some(editor) = &mut self.editor else { return };
		let Some(scroll) = &mut self.scroll else { return };

		editor.finish_text(self.style.text);
		scroll.input.stop();
		scroll.hint_timer.take();
		self.edit_task.take();

		// Stop new frames, but let the reader consume its last wake and the
		// stitcher register all pending samples before opening the editor.
		if let Some(feed) = self.live.take() {
			feed.wake.close();
		}

		let observer = self.scroll_task.take();
		let stitcher = scroll.stitcher.clone();
		let job = editor.job(r, self.style.text);
		let finished = smol::spawn(async move {
			if let Some(observer) = observer {
				observer.await;
			}

			let images = stitcher.lock().ok()?;
			// An annotation cannot extend a full capture. In particular, do not
			// wait for text layout before opening a full-length image for review.
			let image = if images.sdr.viewport_end() == images.sdr.export().height() {
				images.sdr.export_snapshot()
			} else {
				images.sdr.selected_snapshot(job.annotated_end())
			};
			let top = images.sdr.current_viewport_top_y() as u32;
			let hdr = if job.has_annotations() { None } else { images.hdr.clone() };

			Some((image, top, hdr))
		});

		self.busy = true;
		self.scroll_task = Some(host.run(async move |this| {
			let result = finished.await;
			let _ = this.call(|this, host| {
				this.busy = false;

				let queued = this.queued_export.take();
				let Some((image, top, hdr)) = result else {
					this.message(t!("Could not open the stitched image."), host);

					return;
				};
				let Some(editor) = &mut this.editor else { return };

				editor.finish_scroll(r, image, top);

				this.window_shape = None;

				// Keep the viewport on screen during direct output. Rendering a full
				// second copy is necessary only if the user stays in the editor.
				match (action, queued) {
					(Finish::Export(effect), _) | (_, Some(effect)) =>
						this.submit_export(effect, r, hdr, host),
					(Finish::Review, None) => this.open_scroll_review(host),
					(Finish::Cut, None) => {
						this.open_scroll_review(host);
						this.toggle_cut(host);
					},
				}
			});
		}));

		host.changed();
	}

	pub(super) fn open_scroll_review(&mut self, host: &Host<Self>) {
		self.scroll.take();

		if let Some(editor) = &mut self.editor {
			editor.preview = Preview::Tiles(Vec::new());
		}

		self.show_snapshot();
		self.focus_editor(host);
		self.select_pointer();
		self.refresh_edit(host);
		host.changed();
	}

	fn select_pointer(&mut self) {
		self.review.reset();
		self.core
			.handle_host_event(HostEvent::ToolbarItemInvoked { item: ToolbarItemKind::Pointer });
	}

	pub(super) fn toggle_cut(&mut self, host: &Host<Self>) {
		if self.busy
			|| self.scroll.is_some()
			|| self.transform.is_some()
			|| self.editor.as_ref().is_some_and(Editor::dragging)
		{
			return;
		}

		let Some(r) = self.core.scene_model().frozen_selection else { return };
		let cutting = self.review.cutting;

		self.tool(ToolbarItemKind::Pointer, host);

		if cutting {
			return;
		}
		if self.editor.is_none() {
			self.editor = self.frame.crop(r).map(Editor::new);
		}

		self.review.cutting = self.editor.is_some();

		host.changed();
	}

	pub(super) fn review_key(&mut self, event: &Shortcut, host: &Host<Self>) -> bool {
		if event.key == "escape"
			&& !event.modified()
			&& self.editor.as_mut().is_some_and(Editor::cancel_drag)
		{
			self.refresh_edit(host);

			return true;
		}
		if self.busy
			|| self.core.scene_model().frozen_selection.is_none()
			|| self.editor.as_ref().is_some_and(Editor::interacting)
			|| event.modified()
		{
			return false;
		}

		match event.key.as_str() {
			"x" if !event.repeated && !self.review.pending() =>
				self.press_button(Button::Cut, host),
			"enter" if self.scroll.is_some() => self.finish_scroll(Finish::Review, host),
			"escape" if self.review.cutting && !event.repeated => {
				self.tool(ToolbarItemKind::Pointer, host);
			},
			_ => return false,
		}

		true
	}

	pub(super) fn cut_rows(
		&mut self,
		r: GlobalRect,
		x: f64,
		y: f64,
		phase: Phase,
		host: &Host<Self>,
	) {
		if phase == Phase::Move {
			return;
		}

		let Some(editor) = &mut self.editor else { return };
		let scale = f64::from(editor.scale(r));
		let (width, height) = editor.dimensions();
		let py = (y + f64::from(editor.offset)) * scale;
		let row = cut_row(py, height, scale);

		if phase == Phase::Down {
			if x < 0.
				|| x >= f64::from(r.width)
				|| y < 0.
				|| y >= f64::from(r.height)
				|| py >= f64::from(height)
			{
				return;
			}

			self.review.start = Some(row);
			self.review.draft = None;

			return;
		}

		let Some(start) = self.review.start else { return };
		let rect = RectPoints::new(0, start.min(row), width, start.abs_diff(row) + 1);

		if phase == Phase::Up {
			self.review.start = None;
			self.review.draft = None;

			if rect.height >= 3 {
				let marker =
					if settings::show_cut_marker() { (14. * scale).round() as u32 } else { 0 };

				if !editor.cut(rect.y..rect.y + rect.height, marker) {
					self.message(t!("Keep at least one row."), host);

					return;
				}

				self.select_pointer();
				self.redo_frames.clear();
				self.refresh_edit(host);
			}
		} else {
			self.review.draft = Some(rect);
		}

		host.changed();
	}
}

impl Overlay {
	// The original selection still maps annotations to source pixels. Only the
	// visible image, selection outline and toolbar follow the cropped height.
	pub(super) fn selection_frame(&self, r: GlobalRect) -> Frame {
		let m = self.frame.monitor;
		let mut height = r.height as f32;

		if let Some(editor) = &self.editor {
			height = height.min(editor.dimensions().1 as f32 / editor.scale(r));
		}

		((r.x - m.origin.x) as f32, (r.y - m.origin.y) as f32, r.width as f32, height)
	}
}

// A drag can start on the last addressable point of a Retina image. Include
// its outermost pixel so a trim cannot leave a one-pixel strip at the seam.
fn cut_row(pixel: f64, height: u32, scale: f64) -> u32 {
	if pixel < scale {
		0
	} else if pixel >= f64::from(height) - scale {
		height - 1
	} else {
		pixel as u32
	}
}

#[cfg(test)]
mod tests {
	use crate::macos::overlay::review;

	#[test]
	fn scissors_reach_the_outer_pixel_from_the_last_display_point() {
		for scale in [1., 2., 3.] {
			assert_eq!(review::cut_row(0., 1_728, scale), 0);
			assert_eq!(review::cut_row(scale - 1., 1_728, scale), 0);
			assert_eq!(review::cut_row(1_728. - scale, 1_728, scale), 1_727);
			assert_eq!(review::cut_row(1_800., 1_728, scale), 1_727);
			assert_eq!(review::cut_row(1_440., 1_728, scale), 1_440);
		}

		assert_eq!(review::cut_row(1_725.5, 1_728, 2.), 1_725);
		assert_eq!(review::cut_row(1_726., 1_728, 1.), 1_726);
	}
}
