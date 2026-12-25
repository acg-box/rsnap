//! Inline options for the active annotation tool.
use async_channel::Sender;
use nsh_core::prelude::{
	self, AccessibilityRole, Accessible as _, BoxShadow, Cursor, FluentBuilder as _, FontWeight,
	Interactive as _, ParentElement as _, ResponderEvent, Rgba, Styled as _, TouchClaim, View,
};

use crate::macos::{
	host::Host,
	overlay::{
		Overlay,
		chrome::{self, Action, BUTTON_GAP, BUTTON_PITCH, BUTTON_SIDE, TOOLBAR_HEIGHT},
	},
};
use rsnap_capture_core::{
	FrozenOverlayEditColor, FrozenOverlayEditStyle, MosaicStyle, ToolbarItemKind,
};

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

#[derive(Clone, Copy)]
pub(super) enum Change {
	Color(FrozenOverlayEditColor),
	Mosaic(MosaicStyle),
	Step(f64),
	BeginDrag,
	Drag(f64),
}

impl Overlay {
	pub(super) fn apply_style(&mut self, change: Change, host: &Host<Self>) {
		let Some(tool) = self.style_tool() else {
			return;
		};
		let (size, _) = paint(tool, self.style);

		match change {
			Change::Color(color) => {
				match tool {
					ToolbarItemKind::Text => self.style.text.color = color,
					ToolbarItemKind::Spotlight => {
						let border = &mut self.style.spotlight;

						border.border_color = color;

						if border.border_width_points == 0. {
							border.border_width_points = 1.;
						}
					},
					_ => self.style.stroke.color = color,
				}

				self.style_changed(host);
			},
			Change::Mosaic(style) => {
				self.style.mosaic = style;

				host.changed();
			},
			Change::Step(steps) => self.adjust_size(tool, size, steps, host),
			Change::BeginDrag => self.drag_size = size,
			Change::Drag(steps) => self.adjust_size(tool, self.drag_size, steps, host),
		}
	}

	pub(super) fn adjust_size(
		&mut self,
		tool: ToolbarItemKind,
		start: f64,
		steps: f64,
		host: &Host<Self>,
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

			self.style_changed(host);
		}
	}

	fn style_changed(&mut self, host: &Host<Self>) {
		if self.editor.as_ref().is_some_and(|e| e.editing_text()) {
			self.refresh_edit(host);
		}

		host.changed();
	}
}

pub(super) fn style_row(
	tool: ToolbarItemKind,
	style: FrozenOverlayEditStyle,
	columns: usize,
	dark: bool,
	tx: &Sender<Action>,
) -> View {
	let span = (columns - 1) as f32 * BUTTON_PITCH + BUTTON_SIDE;
	let row = prelude::view()
		.flex_row()
		.flex_none()
		.w(prelude::px(span))
		.h(prelude::px(TOOLBAR_HEIGHT))
		.items_center()
		.self_center()
		.text_size(prelude::px(11.5))
		.line_height(prelude::px(16.))
		.font_weight(FontWeight::MEDIUM)
		.text_color(chrome::ink(dark, 230));

	if tool == ToolbarItemKind::Mosaic {
		return mosaic_options(row, span, style.mosaic, dark, tx);
	}

	let (size, selected) = paint(tool, style);
	let palette = prelude::view().flex_row().items_center().gap(prelude::px(BUTTON_GAP)).children(
		PALETTE.map(|color| {
			let selected = color == selected && size > 0.;
			let swatch = square(13.)
				.rounded_full()
				.bg(prelude::rgba(u32::from_be_bytes(color.export_rgba())))
				.border(prelude::px(0.5))
				.border_color(chrome::ink(dark, 44));

			square(BUTTON_SIDE)
				.role(AccessibilityRole::Button)
				.label(format!("{color:?}"))
				.child(
					square(18.)
						.rounded_full()
						.when(selected, |v| {
							v.border(prelude::px(1.)).border_color(chrome::ink(dark, 206))
						})
						.child(swatch),
				)
				.rounded(prelude::px(6.))
				.when(!selected, |v| v.hover(|s| s.bg(chrome::ink(dark, 24))))
				.on_press(click(tx, Change::Color(color)))
		}),
	);
	let steps = (columns - PALETTE.len() - 1) as f32;
	let value_width = steps * BUTTON_PITCH - BUTTON_SIDE;

	row.justify_between().child(stepper(tool, size, value_width, dark, tx)).child(palette)
}

fn paint(tool: ToolbarItemKind, style: FrozenOverlayEditStyle) -> (f64, FrozenOverlayEditColor) {
	match tool {
		ToolbarItemKind::Text => (style.text.font_size_points, style.text.color),
		ToolbarItemKind::Spotlight =>
			(style.spotlight.border_width_points, style.spotlight.border_color),
		_ => (style.stroke.stroke_width_points, style.stroke.color),
	}
}

fn click(tx: &Sender<Action>, change: Change) -> impl Fn() + use<> {
	let tx = tx.clone();

	move || {
		let _ = tx.try_send(Action::Style(change));
	}
}

fn square(side: f32) -> View {
	prelude::view()
		.w(prelude::px(side))
		.h(prelude::px(side))
		.flex_none()
		.items_center()
		.justify_center()
}

fn mosaic_options(
	row: View,
	span: f32,
	active: MosaicStyle,
	dark: bool,
	tx: &Sender<Action>,
) -> View {
	let options = [
		(MosaicStyle::Solid, t!("Solid")),
		(MosaicStyle::Pixelate, t!("Pixelate")),
		(MosaicStyle::Blur, t!("Blur")),
	];
	let width = (span + BUTTON_GAP) / options.len() as f32 - BUTTON_GAP;

	row.gap(prelude::px(BUTTON_GAP)).children(options.map(|(style, label)| {
		let selected = style == active;
		let color = if selected {
			prelude::rgb(if dark { 0x6ebaff } else { 0x005edb })
		} else {
			chrome::ink(dark, 210)
		};

		prelude::view()
			.w(prelude::px(width))
			.h(prelude::px(BUTTON_SIDE))
			.flex_row()
			.flex_none()
			.items_center()
			.justify_center()
			.gap(prelude::px(4.))
			.rounded(prelude::px(6.))
			.text_color(color)
			.role(AccessibilityRole::Button)
			.label(label)
			.when(selected, |v| v.bg(chrome::selected_background(dark)))
			.when(!selected, |v| v.hover(|s| s.bg(chrome::ink(dark, 23))))
			.child(mosaic_sample(style, color))
			.child(prelude::text(label))
			.tooltip(chrome::hint(t!("Drag a mask to move it."), "", dark))
			.on_press(click(tx, Change::Mosaic(style)))
	}))
}

fn stepper(
	tool: ToolbarItemKind,
	value: f64,
	value_width: f32,
	dark: bool,
	tx: &Sender<Action>,
) -> View {
	let (_, min, max) = size_range(tool);
	let button = |plus: bool| {
		let enabled = if plus { value < max } else { value > min };
		let symbol = chrome::ink(dark, if enabled { 225 } else { 65 });

		square(BUTTON_SIDE)
			.relative()
			.rounded(prelude::px(6.))
			.role(AccessibilityRole::Button)
			.label(if plus { "+" } else { "−" })
			.disabled(!enabled)
			.child(chrome::frame((5.5, 9.25, 9., 1.5)).rounded_full().bg(symbol))
			.when(plus, |d| d.child(chrome::frame((9.25, 5.5, 1.5, 9.)).rounded_full().bg(symbol)))
			.when(enabled, |d| {
				d.hover(|s| s.bg(chrome::ink(dark, 26)))
					.active(|s| s.bg(chrome::ink(dark, 45)))
					.on_press(click(tx, Change::Step(if plus { 1. } else { -1. })))
			})
	};
	let stroke = matches!(tool, ToolbarItemKind::Arrow | ToolbarItemKind::Pen);
	let size = value.to_string();
	let label =
		if stroke || value_width < 42. { size } else { t!("{value} pt").replace("{value}", &size) };
	let drag = tx.clone();
	let begin = click(tx, Change::BeginDrag);
	let center = prelude::view()
		.w(prelude::px(value_width))
		.h(prelude::px(20.))
		.flex_row()
		.items_center()
		.justify_center()
		.gap(prelude::px(4.))
		.cursor(Cursor::EwResize)
		.when(stroke, |v| {
			v.child(square((value as f32).clamp(3., 10.)).rounded_full().bg(chrome::ink(dark, 205)))
		})
		.child(prelude::text(label))
		.claim_touches(TouchClaim::on_start())
		.keep_touches(true)
		.on_responder_grant(move |_: &ResponderEvent| begin())
		.on_responder_move(move |event: &ResponderEvent| {
			let steps = (f64::from(event.gesture.delta.x.0) / 3.).round();
			let _ = drag.try_send(Action::Style(Change::Drag(steps)));
		});

	prelude::view().flex_row().items_center().child(button(false)).child(center).child(button(true))
}

fn mosaic_sample(style: MosaicStyle, color: Rgba) -> View {
	let sample = square(12.).relative().rounded(prelude::px(2.));

	match style {
		MosaicStyle::Solid => sample.bg(color),
		MosaicStyle::Pixelate =>
			sample.overflow_hidden().children((0..9).map(|i| {
				chrome::frame(((i % 3) as f32 * 4., (i / 3) as f32 * 4., 4., 4.))
					.bg(if i % 2 == 0 { color } else { color.alpha(0.3) })
			})),
		MosaicStyle::Blur => sample.child(
			chrome::frame((3., 3., 6., 6.)).rounded_full().bg(color.alpha(0.6)).shadow([
				BoxShadow {
					inset: false,
					color: color.into(),
					offset_x: prelude::px(0.),
					offset_y: prelude::px(0.),
					blur: prelude::px(3.),
					spread: prelude::px(2.),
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
