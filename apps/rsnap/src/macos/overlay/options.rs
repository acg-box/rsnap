//! Inline options for the active annotation tool.
use gpui::{
	Context, CursorStyle, Div, FontWeight, InteractiveElement as _, MouseButton, MouseDownEvent,
	ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
	prelude::FluentBuilder as _,
};

use crate::macos::overlay::Overlay;
use crate::macos::overlay::chrome::{self, TOOLBAR_HEIGHT};
use rsnap_capture_core::{FrozenOverlayEditColor, MosaicStyle, ToolbarItemKind};

const PALETTE: [FrozenOverlayEditColor; 10] = [
	FrozenOverlayEditColor::White,
	FrozenOverlayEditColor::Black,
	FrozenOverlayEditColor::Red,
	FrozenOverlayEditColor::Orange,
	FrozenOverlayEditColor::Yellow,
	FrozenOverlayEditColor::Green,
	FrozenOverlayEditColor::Teal,
	FrozenOverlayEditColor::Blue,
	FrozenOverlayEditColor::Violet,
	FrozenOverlayEditColor::Pink,
];

impl Overlay {
	pub(super) fn style_row(&self, tool: ToolbarItemKind, dark: bool, cx: &Context<Self>) -> Div {
		let row = gpui::div()
			.flex()
			.flex_none()
			.h(gpui::px(TOOLBAR_HEIGHT))
			.items_center()
			.justify_center()
			.text_size(gpui::px(11.5))
			.line_height(gpui::px(16.))
			.font_weight(FontWeight::MEDIUM)
			.text_color(chrome::ink(dark, 230));

		if tool == ToolbarItemKind::Mosaic {
			return row.child(self.mosaic_options(dark, cx));
		}

		let (size, selected) = match tool {
			ToolbarItemKind::Text => (self.style.text.font_size_points, self.style.text.color),
			ToolbarItemKind::Spotlight => {
				(self.style.spotlight.border_width_points, self.style.spotlight.border_color)
			},
			_ => (self.style.stroke.stroke_width_points, self.style.stroke.color),
		};
		let palette = gpui::div().flex().items_center().children(PALETTE.map(|color| {
			let selected = color == selected && size > 0.;
			let swatch = gpui::div()
				.size(gpui::px(13.))
				.rounded_full()
				.bg(gpui::rgba(u32::from_be_bytes(color.export_rgba())))
				.border(gpui::px(0.5))
				.border_color(chrome::ink(dark, 44));

			gpui::div()
				.id(SharedString::from(format!("{color:?}")))
				.flex()
				.items_center()
				.justify_center()
				.w(gpui::px(21.5))
				.h(gpui::px(22.))
				.child(
					gpui::div()
						.flex()
						.items_center()
						.justify_center()
						.size(gpui::px(18.))
						.rounded_full()
						.when(selected, |d| {
							d.border(gpui::px(1.)).border_color(chrome::ink(dark, 206))
						})
						.child(swatch),
				)
				.rounded_full()
				.when(!selected, |d| d.hover(|s| s.bg(chrome::ink(dark, 24))))
				.on_click(cx.listener(move |this, _, w, cx| {
					match tool {
						ToolbarItemKind::Text => this.style.text.color = color,
						ToolbarItemKind::Spotlight => {
							let border = &mut this.style.spotlight;

							border.border_color = color;

							if border.border_width_points == 0. {
								border.border_width_points = 1.;
							}
						},
						_ => this.style.stroke.color = color,
					}

					this.style_changed(w, cx);
				}))
		}));

		row.gap(gpui::px(9.)).child(self.stepper(tool, size, dark, cx)).child(palette)
	}
	fn stepper(&self, tool: ToolbarItemKind, value: f64, dark: bool, cx: &Context<Self>) -> Div {
		let (_, min, max) = size_range(tool);
		let button = |plus: bool| {
			let enabled = if plus { value < max } else { value > min };
			let symbol = chrome::ink(dark, if enabled { 225 } else { 65 });

			gpui::div()
				.id(if plus { "increase" } else { "decrease" })
				.relative()
				.size(gpui::px(20.))
				.rounded_full()
				.child(chrome::frame((5.5, 9.25, 9., 1.5)).rounded_full().bg(symbol))
				.when(plus, |d| {
					d.child(chrome::frame((9.25, 5.5, 1.5, 9.)).rounded_full().bg(symbol))
				})
				.when(enabled, |d| {
					d.hover(|s| s.bg(chrome::ink(dark, 26)))
						.active(|s| s.bg(chrome::ink(dark, 45)))
						.on_click(cx.listener(move |this, _, w, cx| {
							this.adjust_size(tool, value, if plus { 1. } else { -1. }, w, cx);
						}))
				})
		};
		let stroke = matches!(tool, ToolbarItemKind::Arrow | ToolbarItemKind::Pen);
		let size = value.to_string();
		let label = if stroke { size } else { t!("{value} pt").replace("{value}", &size) };
		let center = gpui::div()
			.w(gpui::px(48.))
			.h(gpui::px(20.))
			.flex()
			.items_center()
			.justify_center()
			.gap(gpui::px(4.))
			.cursor(CursorStyle::ResizeLeftRight)
			.when(stroke, |d| {
				d.child(
					gpui::div()
						.size(gpui::px((value as f32).clamp(3., 10.)))
						.rounded_full()
						.bg(chrome::ink(dark, 205)),
				)
			})
			.child(label)
			.on_mouse_down(
				MouseButton::Left,
				cx.listener(move |this, event: &MouseDownEvent, _, cx| {
					this.size_drag = Some((event.position.x, value));

					cx.stop_propagation();
				}),
			);

		gpui::div()
			.flex()
			.items_center()
			.rounded_full()
			.bg(chrome::ink(dark, if dark { 29 } else { 17 }))
			.child(button(false))
			.child(center)
			.child(button(true))
	}
	pub(super) fn adjust_size(
		&mut self,
		tool: ToolbarItemKind,
		start: f64,
		steps: f64,
		w: &Window,
		cx: &mut Context<Self>,
	) {
		let (step, min, max) = size_range(tool);
		let field = match tool {
			ToolbarItemKind::Text => &mut self.style.text.font_size_points,
			ToolbarItemKind::Spotlight => &mut self.style.spotlight.border_width_points,
			_ => &mut self.style.stroke.stroke_width_points,
		};
		let value = (start + step * steps).clamp(min, max);

		if *field != value {
			*field = value;

			self.style_changed(w, cx);
		}
	}
	fn style_changed(&mut self, w: &Window, cx: &mut Context<Self>) {
		if self.editor.as_ref().is_some_and(|e| e.editing_text()) {
			self.refresh_edit(w, cx);
		}

		cx.notify();
	}
	fn mosaic_options(&self, dark: bool, cx: &Context<Self>) -> Div {
		let mut track = gpui::div()
			.flex()
			.items_center()
			.p(gpui::px(2.))
			.gap(gpui::px(2.))
			.rounded_full()
			.bg(chrome::ink(dark, if dark { 29 } else { 17 }));

		for (style, id, label) in [
			(MosaicStyle::Solid, "Solid", t!("Solid")),
			(MosaicStyle::Pixelate, "Pixelate", t!("Pixelate")),
			(MosaicStyle::Blur, "Blur", t!("Blur")),
		] {
			let selected = self.style.mosaic == style;

			track = track.child(
				gpui::div()
					.id(id)
					.flex()
					.items_center()
					.justify_center()
					.gap(gpui::px(6.))
					.rounded_full()
					.w(gpui::px(102.))
					.h(gpui::px(19.))
					.when(selected, |d| {
						d.bg(gpui::rgb(if dark { 0x666871 } else { 0xffffff }))
							.shadow_sm()
							.font_weight(FontWeight::SEMIBOLD)
					})
					.when(!selected, |d| d.hover(|s| s.bg(chrome::ink(dark, 19))))
					.child(mosaic_sample(style, dark))
					.child(label)
					.on_click(cx.listener(move |this, _, _, cx| {
						this.style.mosaic = style;

						cx.notify();
					})),
			);
		}

		track
	}
}

fn size_range(tool: ToolbarItemKind) -> (f64, f64, f64) {
	match tool {
		ToolbarItemKind::Text => (1., 12., 72.),
		ToolbarItemKind::Spotlight => (0.25, 0., 24.),
		_ => (0.25, 1., 24.),
	}
}

fn mosaic_sample(style: MosaicStyle, dark: bool) -> Div {
	let sample = gpui::div().relative().w(gpui::px(14.)).h(gpui::px(10.5)).rounded(gpui::px(2.5));

	match style {
		MosaicStyle::Solid => sample.bg(chrome::ink(dark, 229)),
		MosaicStyle::Pixelate => sample.overflow_hidden().children(
			[85, 205, 125, 55, 170, 70, 225, 160, 46, 143, 105, 228].into_iter().enumerate().map(
				|(i, alpha)| {
					chrome::frame(((i % 4) as f32 * 3.5, (i / 4) as f32 * 3.5, 3.5, 3.5))
						.bg(chrome::ink(dark, alpha))
				},
			),
		),
		MosaicStyle::Blur => {
			sample.child(chrome::frame((2., 3.5, 10., 3.5)).rounded_full().shadow(vec![
				gpui::BoxShadow {
					inset: false,
					color: chrome::ink(dark, 240).into(),
					offset: Default::default(),
					blur_radius: gpui::px(4.),
					spread_radius: gpui::px(1.),
				},
			]))
		},
	}
}
