//! Edit a finished capture without changing the saved preferences.

use gpui::{Context, Div, KeyDownEvent, ParentElement as _, Styled as _, Window};

use crate::macos::{
	editor::{Editor, Preview, TILE},
	material::Frame,
	overlay::{
		Overlay, Phase,
		chrome::{self, Button},
	},
	settings,
};
use rsnap_capture_core::{GlobalRect, HostEvent, HostReport, RectPoints, ToolbarItemKind};

#[derive(Default)]
pub(super) struct Review {
	pub cutting: bool,
	start: Option<u32>,
	draft: Option<RectPoints>,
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
	pub(super) fn message(&mut self, message: &str, cx: &mut Context<Self>) {
		self.core.handle_host_report(HostReport::StatusMessage { message: message.into() });
		cx.notify();
	}

	pub(super) fn finish_scroll(
		&mut self,
		tool: Option<Button>,
		w: &Window,
		cx: &mut Context<Self>,
	) {
		if self.busy {
			return;
		}

		let Some(scroll) = &mut self.scroll else { return };

		scroll.input.stop();
		scroll.hint_timer.take();

		// Stop new frames, but let the reader consume its last wake and the
		// stitcher register all pending samples before opening the editor.
		if let Some(feed) = self.live.take() {
			feed.wake.close();
		}

		let observer = self.scroll_task.take();

		self.busy = true;
		self.scroll_task = Some(cx.spawn_in(w, async move |this, cx| {
			if let Some(observer) = observer {
				observer.await;
			}

			let _ = this.update_in(cx, |this, w, cx| this.open_stitched_image(tool, w, cx));
		}));

		cx.notify();
	}

	fn open_stitched_image(
		&mut self,
		tool: Option<Button>,
		w: &mut Window,
		cx: &mut Context<Self>,
	) {
		self.busy = false;

		let Some(scroll) = &self.scroll else { return };
		let Ok(images) = scroll.stitcher.lock() else {
			self.message(t!("Could not open the stitched image."), cx);

			return;
		};
		let image = images.sdr.export_snapshot();

		drop(images);

		self.scroll.take();

		self.window_shape = None;

		self.undo_frames.clear();
		self.redo_frames.clear();
		self.edit_task.take();

		self.editor = Some(Editor::from_image(image, true));

		self.show_snapshot();
		self.focus_editor(w, cx);

		if let Some(button) = tool {
			self.apply_button(button, w, cx);
		} else {
			self.select_pointer();
		}

		self.refresh_edit(w, cx);
		cx.notify();
	}

	fn select_pointer(&mut self) {
		self.review.reset();
		self.core
			.handle_host_event(HostEvent::ToolbarItemInvoked { item: ToolbarItemKind::Pointer });
	}

	pub(super) fn toggle_cut(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		if self.busy
			|| self.scroll.is_some()
			|| self.transform.is_some()
			|| self.editor.as_ref().is_some_and(Editor::dragging)
		{
			return;
		}

		let Some(r) = self.core.scene_model().frozen_selection else { return };
		let cutting = self.review.cutting;

		self.tool(ToolbarItemKind::Pointer, w, cx);

		if cutting {
			return;
		}
		if self.editor.is_none() {
			self.editor = self.frame.crop(r).map(Editor::new);
		}

		self.review.cutting = self.editor.is_some();

		cx.notify();
	}

	pub(super) fn review_key(
		&mut self,
		event: &KeyDownEvent,
		w: &mut Window,
		cx: &mut Context<Self>,
	) -> bool {
		if event.keystroke.key == "escape"
			&& !event.keystroke.modifiers.modified()
			&& self.editor.as_mut().is_some_and(Editor::cancel_drag)
		{
			self.refresh_edit(w, cx);

			return true;
		}
		if self.busy
			|| self.core.scene_model().frozen_selection.is_none()
			|| self.editor.as_ref().is_some_and(Editor::interacting)
			|| event.keystroke.modifiers.modified()
		{
			return false;
		}

		match event.keystroke.key.as_str() {
			"x" if !event.is_held && !self.review.pending() => {
				self.press_button(Button::Cut, w, cx)
			},
			"enter" if self.scroll.is_some() => self.finish_scroll(None, w, cx),
			"escape" if self.review.cutting && !event.is_held => {
				self.tool(ToolbarItemKind::Pointer, w, cx);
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
		w: &Window,
		cx: &mut Context<Self>,
	) {
		if phase == Phase::Move {
			return;
		}

		let Some(editor) = &mut self.editor else { return };
		let scale = f64::from(editor.scale(r));
		let (width, height) = editor.dimensions();
		let py = (y + f64::from(editor.offset)) * scale;
		let row = (py as u32).min(height - 1);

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
					self.message(t!("Keep at least one row."), cx);

					return;
				}

				self.select_pointer();
				self.redo_frames.clear();
				self.refresh_edit(w, cx);
			}
		} else {
			self.review.draft = Some(rect);
		}

		cx.notify();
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

	pub(super) fn viewport(&self, r: GlobalRect, editor: &Editor) -> Div {
		let frame @ (_, _, width, height) = self.selection_frame(r);
		let mut view = chrome::frame(frame).overflow_hidden();
		let scale = editor.scale(r);
		let region = |a: RectPoints| {
			chrome::frame((
				a.x as f32 / scale,
				a.y as f32 / scale - editor.offset,
				a.width as f32 / scale,
				a.height as f32 / scale,
			))
		};

		match &editor.preview {
			Preview::Native => {},
			Preview::Tiles(tiles) => {
				if editor.stitched {
					view = view.bg(gpui::rgb(0x212328));
				}

				for (i, (h, image)) in tiles.iter().enumerate() {
					let top = (i as u32 * TILE) as f32 / scale - editor.offset;
					let h = *h as f32 / scale;

					if top < height && top + h > 0. {
						view = view.child(
							chrome::frame((0., top, width, h))
								.child(gpui::img(image.clone()).size_full()),
						);
					}
				}
			},
		}

		if let Some(a) = self.review.draft {
			view = view.child(
				region(a).bg(gpui::rgba(0x3685f86b)).border_1().border_color(gpui::rgb(0x489cff)),
			);
		}

		let full = editor.dimensions().1 as f32 / scale;

		if full > height {
			let thumb = (height * height / full).max(12.).min(height);
			let top = (height - thumb) * editor.offset / (full - height);

			view = view.child(
				chrome::frame((width - 6., top, 5., thumb))
					.rounded_full()
					.bg(gpui::rgba(0x787878bb))
					.border_1()
					.border_color(gpui::rgba(0xffffff99)),
			);
		}

		view
	}
}
