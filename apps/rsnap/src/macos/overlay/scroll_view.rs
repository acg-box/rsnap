use gpui::{
	Context, Div, InteractiveElement as _, IntoElement, MouseButton, ObjectFit, ParentElement as _,
	Stateful, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
	prelude::FluentBuilder as _,
};

use crate::macos::material::Frame;
use crate::macos::overlay::{Overlay, chrome};
use crate::macos::scroll::Mode;
use rsnap_capture_core::{GlobalRect, HostEvent};

const WIDTH: f32 = 336.;
const HEIGHT: f32 = 122.;
const GAP: f32 = 12.;

impl Overlay {
	pub(super) fn scroll_controls_frame(&self, selection: GlobalRect) -> Frame {
		let monitor = self.frame.monitor;
		let width = WIDTH.min(monitor.width as f32);
		let height = HEIGHT.min(monitor.height as f32);
		let max_x = monitor.width as f32 - width;
		let max_y = monitor.height as f32 - height;
		let left = (selection.x - monitor.origin.x) as f32;
		let top = (selection.y - monitor.origin.y) as f32;
		let below = top + selection.height as f32 + GAP;
		let above = top - height - GAP;
		let right = left + selection.width as f32 + GAP;
		let before = left - width - GAP;
		let center_x = (left + (selection.width as f32 - width) * 0.5).clamp(0., max_x);
		let center_y = (top + (selection.height as f32 - height) * 0.5).clamp(0., max_y);

		if below <= max_y {
			(center_x, below, width, height)
		} else if above >= 0. {
			(center_x, above, width, height)
		} else if right <= max_x {
			(right, center_y, width, height)
		} else if before >= 0. {
			(before, center_y, width, height)
		} else {
			(center_x, max_y, width, height)
		}
	}

	pub(super) fn scroll_choices(&self, frame: Frame, cx: &mut Context<Self>) -> Div {
		let title = if self.busy { "Starting scroll capture…" } else { "Scroll Capture" };
		let header = gpui::div()
			.flex()
			.h(gpui::px(22.))
			.items_center()
			.justify_between()
			.child(gpui::div().text_size(gpui::px(13.)).child(title))
			.child(action("cancel-scroll-choice", false).h(gpui::px(22.)).child("Cancel").when(
				!self.busy,
				|button| {
					button.on_click(cx.listener(|this, _, _, cx| this.cancel_scroll_choice(cx)))
				},
			));
		let manual = action("start-manual-scroll", true)
			.h(gpui::px(32.))
			.w_full()
			.child("Scroll in Original Window")
			.when(!self.busy, |button| {
				button
					.on_click(cx.listener(|this, _, w, cx| this.begin_scroll(Mode::Manual, w, cx)))
			});
		let anywhere = action("start-anywhere-scroll", false)
			.w_full()
			.justify_between()
			.child("Scroll from Anywhere")
			.child(gpui::div().text_color(gpui::rgb(0xbfc3cd)).child("Requires permission"))
			.when(!self.busy, |button| {
				button.on_click(
					cx.listener(|this, _, w, cx| this.begin_scroll(Mode::Anywhere, w, cx)),
				)
			});
		let controls = chrome::frame(frame)
			.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
			.child(
				panel().flex_col().gap(gpui::px(8.)).child(header).child(manual).child(anywhere),
			);

		gpui::div().absolute().size_full().child(controls).when_some(
			self.scroll_error,
			|choice, message| {
				choice.child(chrome::status_message(
					frame,
					true,
					self.frame.monitor.height as f32,
					message.into(),
				))
			},
		)
	}

	pub(super) fn manual_scroll_surface(&self, cx: &mut Context<Self>) -> impl IntoElement {
		let scroll = self.scroll.as_ref();
		let (width, height) = scroll.map_or((0, 0), |scroll| scroll.preview.dimensions);
		let scene = self.core.scene_model();
		let hint = scene
			.status_message
			.clone()
			.or_else(|| scroll.and_then(|scroll| scroll.hint.message().map(str::to_owned)))
			.unwrap_or_else(|| "Scroll in the original window.".to_owned());
		let preview = gpui::div()
			.w(gpui::px(58.))
			.h_full()
			.flex_shrink_0()
			.overflow_hidden()
			.rounded(gpui::px(5.))
			.bg(gpui::rgb(0x111215))
			.when_some(scroll, |view, scroll| {
				view.child(
					gpui::img(scroll.preview.image.clone())
						.object_fit(ObjectFit::Contain)
						.size_full(),
				)
			});
		let controls = gpui::div()
			.flex()
			.items_center()
			.justify_end()
			.gap(gpui::px(5.))
			.child(action("cancel-manual-scroll", false).w(gpui::px(56.)).child("Cancel").on_click(
				cx.listener(|this, _, w, cx| {
					this.dispatch(HostEvent::CancelRequested, w, cx);
				}),
			))
			.child(action("copy-manual-scroll", false).w(gpui::px(50.)).child("Copy").when(
				!self.busy,
				|button| {
					button.on_click(cx.listener(|this, _, w, cx| {
						this.dispatch(HostEvent::CopyRequested, w, cx);
					}))
				},
			))
			.child(action("save-manual-scroll", true).w(gpui::px(58.)).child("Save").when(
				!self.busy,
				|button| {
					button.on_click(cx.listener(|this, _, w, cx| {
						this.dispatch(HostEvent::SaveRequested, w, cx);
					}))
				},
			));
		let content = gpui::div()
			.flex()
			.flex_col()
			.flex_1()
			.min_w_0()
			.justify_between()
			.child(
				gpui::div()
					.flex()
					.flex_col()
					.gap(gpui::px(3.))
					.child(
						gpui::div()
							.text_size(gpui::px(13.))
							.child(format!("{width} × {height} px")),
					)
					.child(gpui::div().text_color(gpui::rgb(0xbfc3cd)).child(hint)),
			)
			.child(controls);

		panel()
			.gap(gpui::px(12.))
			.child(preview)
			.child(content)
			.id("manual-scroll-panel")
			.track_focus(&self.focus)
			.on_key_down(cx.listener(Self::key))
	}
}

fn panel() -> Div {
	gpui::div()
		.size_full()
		.overflow_hidden()
		.flex()
		.p(gpui::px(10.))
		.bg(gpui::rgb(0x202124))
		.text_color(gpui::white())
		.text_size(gpui::px(12.))
}

fn action(id: &'static str, primary: bool) -> Stateful<Div> {
	let (fill, hover) = if primary { (0x315a98, 0x3c6cb3) } else { (0x34363c, 0x44474f) };

	gpui::div()
		.id(id)
		.h(gpui::px(28.))
		.flex_shrink_0()
		.flex()
		.items_center()
		.justify_center()
		.px(gpui::px(8.))
		.rounded(gpui::px(5.))
		.cursor_pointer()
		.bg(gpui::rgb(fill))
		.hover(move |style| style.bg(gpui::rgb(hover)))
}
