//! Inline options for the active annotation tool.
use gpui::{
	Context, CursorStyle, Div, FontWeight, InteractiveElement as _, MouseButton, MouseDownEvent,
	ParentElement as _, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
	prelude::FluentBuilder as _,
};

use crate::macos::overlay::Overlay;
use crate::macos::overlay::chrome::{self, BUTTON_GAP, BUTTON_PITCH, BUTTON_SIDE, TOOLBAR_HEIGHT};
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
	pub(super) fn style_row(
		&self,
		tool: ToolbarItemKind,
		columns: usize,
		dark: bool,
		cx: &Context<Self>,
	) -> Div {
		let row = gpui::div()
			.flex()
			.flex_none()
			.h(gpui::px(TOOLBAR_HEIGHT))
			.items_center()
			.self_center()
			.text_size(gpui::px(11.5))
			.line_height(gpui::px(16.))
			.font_weight(FontWeight::MEDIUM)
			.text_color(chrome::ink(dark, 230));
		let span = (columns - 1) as f32 * BUTTON_PITCH + BUTTON_SIDE;

		if tool == ToolbarItemKind::Mosaic {
			return self.mosaic_options(row, span, dark, cx);
		}

		let (size, selected) = match tool {
			ToolbarItemKind::Text => (self.style.text.font_size_points, self.style.text.color),
			ToolbarItemKind::Spotlight => {
				(self.style.spotlight.border_width_points, self.style.spotlight.border_color)
			},
			_ => (self.style.stroke.stroke_width_points, self.style.stroke.color),
		};
		let palette = gpui::div().flex().items_center().gap(gpui::px(BUTTON_GAP)).children(
			PALETTE.map(|color| {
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
					.size(gpui::px(BUTTON_SIDE))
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
					.rounded(gpui::px(6.))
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
			}),
		);
		// Align the minus sign and the last swatch with the outermost toolbar icons.
		let steps = (columns - PALETTE.len() - 1) as f32;
		let value_width = steps * BUTTON_PITCH - BUTTON_SIDE;

		row.w(gpui::px(span))
			.justify_between()
			.child(self.stepper(tool, size, value_width, dark, cx))
			.child(palette)
	}
	fn mosaic_options(&self, row: Div, span: f32, dark: bool, cx: &Context<Self>) -> Div {
		let options = [
			(MosaicStyle::Solid, t!("Solid")),
			(MosaicStyle::Pixelate, t!("Pixelate")),
			(MosaicStyle::Blur, t!("Blur")),
		];
		let width = (span + BUTTON_GAP) / options.len() as f32 - BUTTON_GAP;

		row.gap(gpui::px(BUTTON_GAP)).children(options.map(|(style, label)| {
			let selected = style == self.style.mosaic;
			let color = if selected {
				gpui::rgb(if dark { 0x6ebaff } else { 0x005edb })
			} else {
				chrome::ink(dark, 210)
			};
			let help = t!("Drag a mask to move it.");

			gpui::div()
				.id(SharedString::from(format!("mosaic-{style:?}")))
				.w(gpui::px(width))
				.h(gpui::px(BUTTON_SIDE))
				.flex()
				.flex_none()
				.items_center()
				.justify_center()
				.gap(gpui::px(4.))
				.rounded(gpui::px(6.))
				.text_color(color)
				.whitespace_nowrap()
				.when(selected, |d| d.bg(chrome::selected_background(dark)))
				.when(!selected, |d| d.hover(|s| s.bg(chrome::ink(dark, 23))))
				.child(mosaic_sample(style, color))
				.child(label)
				.tooltip(chrome::hint(help, "", dark))
				.on_click(cx.listener(move |this, _, _, cx| {
					this.style.mosaic = style;

					cx.notify();
				}))
		}))
	}
	fn stepper(
		&self,
		tool: ToolbarItemKind,
		value: f64,
		value_width: f32,
		dark: bool,
		cx: &Context<Self>,
	) -> Div {
		let (_, min, max) = size_range(tool);
		let button = |plus: bool| {
			let enabled = if plus { value < max } else { value > min };
			let symbol = chrome::ink(dark, if enabled { 225 } else { 65 });

			gpui::div()
				.id(if plus { "increase" } else { "decrease" })
				.relative()
				.size(gpui::px(BUTTON_SIDE))
				.rounded(gpui::px(6.))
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
		let label = if stroke || value_width < 42. {
			size
		} else {
			t!("{value} pt").replace("{value}", &size)
		};
		let center = gpui::div()
			.w(gpui::px(value_width))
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

		gpui::div().flex().items_center().child(button(false)).child(center).child(button(true))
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
}

fn mosaic_sample(style: MosaicStyle, color: Rgba) -> Div {
	let sample = gpui::div().relative().size(gpui::px(12.)).rounded(gpui::px(2.));

	match style {
		MosaicStyle::Solid => sample.bg(color),
		MosaicStyle::Pixelate => {
			sample.overflow_hidden().children((0..9).map(|i| {
				chrome::frame(((i % 3) as f32 * 4., (i / 3) as f32 * 4., 4., 4.))
					.bg(if i % 2 == 0 { color } else { color.alpha(0.3) })
			}))
		},
		MosaicStyle::Blur => sample.child(
			chrome::frame((3., 3., 6., 6.)).rounded_full().bg(color.alpha(0.6)).shadow(vec![
				gpui::BoxShadow {
					inset: false,
					color: color.into(),
					offset: Default::default(),
					blur_radius: gpui::px(3.),
					spread_radius: gpui::px(2.),
				},
			]),
		),
	}
}

fn size_range(tool: ToolbarItemKind) -> (f64, f64, f64) {
	match tool {
		ToolbarItemKind::Text => (1., 12., 72.),
		ToolbarItemKind::Spotlight => (0.25, 0., 24.),
		_ => (0.25, 1., 24.),
	}
}
