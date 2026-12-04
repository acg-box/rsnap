use gpui::Bounds;
use gpui::Hsla;
use gpui::Rgba;
use gpui::{
	Context, Div, InteractiveElement as _, MouseButton, ParentElement as _, SharedString,
	StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _,
};
use image::RgbaImage;

use crate::macos::foreground;
use crate::macos::material::{self, Frame, Material};
use crate::macos::overlay::Overlay;
use crate::macos::platform;
use rsnap_capture_core::{FrozenOverlayEditColor, GlobalRect, MonitorRect, ToolbarItemKind};

pub(super) const SCALE: f32 = 30. / 34.;

pub(in crate::macos) const HALO: [(f32, u32, u32, f32); 3] = [
	(13., 0x00000033, 0x0000005c, 3.5),
	(10., 0x52e2ff4d, 0x52e2ffe0, 7.),
	(3.2, 0xe8fdfff2, 0, 0.),
];

impl Overlay {
	fn style_tool(&self) -> Option<ToolbarItemKind> {
		self.core
			.scene_model()
			.toolbar_items
			.iter()
			.find(|i| {
				i.selected
					&& self.scroll.is_none()
					&& matches!(
						i.kind,
						ToolbarItemKind::Pen
							| ToolbarItemKind::Arrow
							| ToolbarItemKind::Text
							| ToolbarItemKind::Spotlight
					)
			})
			.map(|i| i.kind)
	}
	pub(super) fn coordinates(&self) -> (i32, i32) {
		let m = self.frame.monitor;
		let display_top = self.display_top;

		(
			m.origin.x + f32::from(self.pointer.x).round() as i32,
			(display_top - f64::from(m.origin.y) - f64::from(f32::from(self.pointer.y))).round()
				as i32,
		)
	}
	pub(super) fn toolbar_layout(&self, r: GlobalRect, scroll: bool) -> (Frame, bool) {
		let m = self.frame.monitor;
		let count = self.core.scene_model().toolbar_items.len() as f32;
		let width = (24. + 24. * count + 4. * (count - 1.)) * SCALE;
		let height = if !scroll && self.style_tool().is_some() { 60. } else { 30. };
		let top = (r.y - m.origin.y) as f32;
		let (y, grows_up) = toolbar_position(
			top,
			top + r.height as f32,
			height,
			m.height as f32,
			self.toolbar_above,
		);
		let x = (r.x - m.origin.x) as f32 + (r.width as f32 - width) * 0.5;

		((x.clamp(10., (m.width as f32 - width - 10.).max(10.)), y, width, height), grows_up)
	}
	pub(super) fn hud_bounds(&self) -> Frame {
		if self.quick {
			return (0., 0., 0., 0.);
		}

		let m = self.frame.monitor;
		let (width, height) =
			*self.hud_size.get_or_init(|| hud_size(m, self.display_top, self.hud_hint));
		let (px, py) = (f32::from(self.pointer.x), f32::from(self.pointer.y));
		let mut x = px + 48.;

		if x + width > m.width as f32 - 6. {
			x = px - width - 48.;
		}

		let mut y = py + 24.;

		if y + height > m.height as f32 - 6. {
			y = py - 24. - height;
		}

		(
			x.clamp(6., (m.width as f32 - width - 6.).max(6.)),
			y.clamp(6., (m.height as f32 - height - 6.).max(6.)),
			width,
			height,
		)
	}
	pub(super) fn enabled(&self, k: ToolbarItemKind, default: bool) -> bool {
		if self.busy {
			return false;
		}
		if self.scroll.is_some() {
			matches!(
				k,
				ToolbarItemKind::Scroll
					| ToolbarItemKind::Copy
					| ToolbarItemKind::Save
					| ToolbarItemKind::Ocr
			)
		} else {
			match k {
				ToolbarItemKind::Undo => {
					!self.undo_frames.is_empty()
						|| self.editor.as_ref().is_some_and(|e| e.can_undo())
				},
				ToolbarItemKind::Redo => {
					!self.redo_frames.is_empty()
						|| self.editor.as_ref().is_some_and(|e| e.can_redo())
				},
				ToolbarItemKind::AutoCenter | ToolbarItemKind::Scroll => {
					default && self.editable && self.editor.as_ref().is_none_or(|e| e.is_empty())
				},
				_ => default,
			}
		}
	}
	pub(super) fn toolbar(
		&self,
		surface: Div,
		above: bool,
		dark: bool,
		cx: &mut Context<Self>,
	) -> Div {
		let mut row = gpui::div()
			.flex()
			.flex_none()
			.h(gpui::px(30.))
			.items_center()
			.justify_center()
			.gap(gpui::px(4. * SCALE));

		for item in &self.core.scene_model().toolbar_items {
			let k = item.kind;
			let enabled = self.enabled(k, item.enabled);
			let selected = item.selected;

			row = row.child(
				gpui::div()
					.id(SharedString::from(format!("{k:?}")))
					.size(gpui::px(24. * SCALE))
					.flex()
					.flex_none()
					.justify_center()
					.items_center()
					.rounded(gpui::px(8. * SCALE))
					.when(selected, |d| d.bg(ink(dark, 31)))
					.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
					.when(enabled, |d| {
						d.hover(|s| s.bg(ink(dark, 23)))
							.on_click(cx.listener(move |this, _, w, cx| this.tool(k, w, cx)))
					}),
			);
		}

		let mut surface = surface
			.flex()
			.flex_col()
			.justify_center()
			.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

		if let Some(tool) = self.style_tool() {
			let style = self.style_row(tool, dark, cx);

			return if above {
				surface.child(style).child(row)
			} else {
				surface.child(row).child(style)
			};
		}

		surface = surface.child(row);

		surface
	}
	fn style_row(&self, tool: ToolbarItemKind, dark: bool, cx: &mut Context<Self>) -> Div {
		let style = self.editor.as_ref().map(|e| e.style).unwrap_or_default();
		let brush = matches!(tool, ToolbarItemKind::Pen | ToolbarItemKind::Arrow);
		let (size, selected) = match tool {
			ToolbarItemKind::Text => (style.text.font_size_points, style.text.color),
			ToolbarItemKind::Spotlight => {
				(style.spotlight.border_width_points, style.spotlight.border_color)
			},
			_ => (style.stroke.stroke_width_points, style.stroke.color),
		};
		let button = |sign: i32, cx: &Context<Self>| {
			gpui::div()
				.id(SharedString::from(format!("size-{sign}")))
				.w(gpui::px(20. * SCALE))
				.text_center()
				.child(if sign > 0 { "+" } else { "-" })
				.on_click(cx.listener(move |this, _, _, cx| {
					if let Some(e) = &mut this.editor {
						let (v, step, min, max) = match tool {
							ToolbarItemKind::Text => {
								(&mut e.style.text.font_size_points, 1., 12., 72.)
							},
							ToolbarItemKind::Spotlight => {
								(&mut e.style.spotlight.border_width_points, 0.25, 0., 24.)
							},
							_ => (&mut e.style.stroke.stroke_width_points, 0.25, 1., 24.),
						};

						*v = (*v + step * f64::from(sign)).clamp(min, max);

						cx.notify();
					}
				}))
		};
		let mut preview = gpui::div()
			.flex()
			.items_center()
			.justify_center()
			.gap(gpui::px(8. * SCALE))
			.when(brush, |d| d.justify_start().pl(gpui::px(10. * SCALE)))
			.w(gpui::px(if brush { 84. } else { 58. } * SCALE));

		if brush {
			preview = preview.child(
				gpui::div()
					.w(gpui::px(18. * SCALE))
					.h(gpui::px((size as f32 * SCALE).clamp(0.5, 10.)))
					.rounded_full()
					.bg(color(selected)),
			);
		}

		let label =
			if tool == ToolbarItemKind::Text { format!("{size} pt") } else { format!("{size}") };
		let controls = gpui::div()
			.flex()
			.items_center()
			.h(gpui::px(18. * SCALE))
			.rounded(gpui::px(8. * SCALE))
			.bg(ink(dark, 107))
			.border(gpui::px(0.5))
			.border_color(ink(dark, 92))
			.child(button(-1, cx))
			.child(preview.child(label))
			.child(button(1, cx));
		let mut swatches = gpui::div().flex().items_center().gap(gpui::px(6. * SCALE));

		for c in [
			FrozenOverlayEditColor::White,
			FrozenOverlayEditColor::Yellow,
			FrozenOverlayEditColor::Green,
			FrozenOverlayEditColor::Blue,
			FrozenOverlayEditColor::Red,
			FrozenOverlayEditColor::Black,
		] {
			swatches = swatches.child(
				gpui::div()
					.id(SharedString::from(format!("{c:?}")))
					.size(gpui::px(16. * SCALE - 2.))
					.mx(gpui::px(1.))
					.rounded_full()
					.bg(color(c))
					.border(gpui::px(if c == selected { 2. * SCALE } else { SCALE }))
					.border_color(ink(dark, if c == selected { 242 } else { 143 }))
					.on_click(cx.listener(move |this, _, _, cx| {
						if let Some(e) = &mut this.editor {
							match tool {
								ToolbarItemKind::Text => e.style.text.color = c,
								ToolbarItemKind::Spotlight => e.style.spotlight.border_color = c,
								_ => e.style.stroke.color = c,
							};

							cx.notify();
						}
					})),
			);
		}

		gpui::div()
			.flex()
			.items_center()
			.justify_center()
			.flex_none()
			.gap(gpui::px(4. * SCALE))
			.h(gpui::px(30.))
			.font_family(".AppleSystemUIFontMonospaced")
			.text_size(gpui::px(13. * SCALE))
			.text_color(ink(dark, 220))
			.child(controls)
			.child(swatches)
	}
}

fn hud_size(monitor: MonitorRect, display_top: f64, hint: bool) -> (f32, f32) {
	let x = monitor.origin.x;
	let y = display_top - f64::from(monitor.origin.y);
	let x_length =
		coordinate_width(x).max(coordinate_width(x.saturating_add_unsigned(monitor.width)));
	let y_length = coordinate_width(y.round() as i32)
		.max(coordinate_width((y - f64::from(monitor.height)).round() as i32));

	// Keep the native glass size stable when the pointer crosses a digit boundary.
	foreground::reserved_hud_size("x=,y=".len() + x_length + y_length, hint)
}

fn coordinate_width(value: i32) -> usize {
	value.unsigned_abs().checked_ilog10().unwrap_or(0) as usize + 1 + usize::from(value < 0)
}

pub(in crate::macos) struct Loupe {
	pub frame: Frame,
	pub(in crate::macos) patch: Option<RgbaImage>,
}
impl Loupe {
	pub(in crate::macos) const CELLS: u32 = 9;
	pub(in crate::macos) const SIDE: f32 = Self::CELLS as f32 * 10. + 20.;

	pub fn new(
		(x, y, width, height): Frame,
		pointer: (f32, f32),
		bounds: (f32, f32),
		patch: Option<RgbaImage>,
	) -> Self {
		let side = Self::SIDE;
		let lx = if x < pointer.0 { x + width - side } else { x };
		let ly =
			if y + height + 8. + side <= bounds.1 - 6. { y + height + 8. } else { y - side - 8. };

		Self {
			frame: (
				lx.clamp(6., (bounds.0 - side - 6.).max(6.)),
				ly.clamp(6., (bounds.1 - side - 6.).max(6.)),
				side,
				side,
			),
			patch,
		}
	}
	pub fn element(self, mat: Option<&Material>, dark: bool) -> Div {
		let panel = surface(mat, self.frame, dark);
		let Some(patch) = self.patch else { return panel };
		let inner = self.frame.2 - 20.;
		let pixels = gpui::canvas(
			|_, _, _| (),
			move |bounds, _, window, _| {
				for (y, row) in patch.rows().enumerate() {
					let mut x = 0;
					let mut pixels = row.peekable();

					while let Some(pixel) = pixels.next() {
						let start = x;

						x += 1;

						while pixels.next_if(|next| *next == pixel).is_some() {
							x += 1;
						}

						let origin = bounds.origin
							+ gpui::point(gpui::px(start as f32 * 10.), gpui::px(y as f32 * 10.));
						let size = gpui::size(gpui::px((x - start) as f32 * 10.), gpui::px(10.));

						window.paint_quad(gpui::fill(
							Bounds::new(origin, size),
							gpui::rgba(u32::from_be_bytes(pixel.0) | 0xff),
						));
					}
				}
			},
		)
		.size_full();

		panel.child(frame((9.5, 9.5, inner, inner)).child(pixels)).child(
			frame((self.frame.2 * 0.5 - 5., self.frame.3 * 0.5 - 5., 10., 10.))
				.border(gpui::px(2.))
				.border_color(gpui::rgba(0xffffffe6)),
		)
	}
}

pub(in crate::macos) fn surface(mat: Option<&Material>, f: Frame, dark: bool) -> Div {
	let (fill, border, radius) = surface_style(mat, dark);

	frame(f).rounded(gpui::px(18.)).bg(fill).border(gpui::px(1.)).border_color(border).when(
		radius > 0.,
		|d| {
			d.shadow(vec![gpui::BoxShadow {
				inset: false,
				color: gpui::rgba(0x00000022).into(),
				offset: Default::default(),
				blur_radius: gpui::px(radius),
				spread_radius: gpui::px(0.),
			}])
		},
	)
}

pub(in crate::macos) fn surface_style(mat: Option<&Material>, dark: bool) -> (Hsla, Rgba, f32) {
	let base = Hsla::from(gpui::rgb(if dark { 0x1c1c20 } else { 0xe8ecf3 }));
	let mut radius = 0.;
	let (fill, opacity) = match mat {
		Some(m) if m.liquid => (m.tint.alpha(if m.clear { m.strength * 0.22 } else { 0. }), 0.5),
		Some(m) => {
			let amount = m.strength * if dark { 0.72 } else { 0.62 };
			let opacity = if m.enabled && m.blur > 0.01 {
				0.22_f32.max(m.opacity * 0.42)
			} else {
				if m.enabled { 0.42_f32.max(m.opacity * 0.82) } else { 0.42_f32.max(m.opacity) }
			};

			radius = 10.;

			(base.blend(m.tint.alpha(amount)).alpha(opacity), m.opacity)
		},
		None => (base.alpha(0.5), 0.5),
	};
	let stroke = if dark { 0.14 + opacity * 0.1 } else { 0.16 + opacity * 0.12 };

	(fill, ink(dark, (stroke * 255.) as u32), radius)
}

pub(super) fn frame((x, y, w, h): Frame) -> Div {
	gpui::div().absolute().left(gpui::px(x)).top(gpui::px(y)).w(gpui::px(w)).h(gpui::px(h))
}

pub(super) fn status_message(
	toolbar: Frame,
	above: bool,
	screen_height: f32,
	message: String,
) -> Div {
	let (x, y, width, height) = toolbar;
	let top = y - 26.;
	let bottom = y + height + 4.;
	let fits_below = bottom + 22. <= screen_height;
	let status_y = if (above && top >= 0.) || !fits_below { top.max(0.) } else { bottom };

	frame((x, status_y, width, 22.)).flex().justify_center().child(
		gpui::div()
			.max_w_full()
			.truncate()
			.rounded(gpui::px(6.))
			.px(gpui::px(8.))
			.bg(gpui::rgba(0x202124e8))
			.text_size(gpui::px(12.))
			.line_height(gpui::px(22.))
			.text_color(gpui::white())
			.child(message),
	)
}

pub(super) fn glyph(tool: ToolbarItemKind) -> &'static str {
	match tool {
		ToolbarItemKind::Pointer => "\u{e1dc}",
		ToolbarItemKind::Pen => "\u{e3b4}",
		ToolbarItemKind::Arrow => "\u{e092}",
		ToolbarItemKind::Text => "\u{e48a}",
		ToolbarItemKind::Mosaic => "\u{e8c4}",
		ToolbarItemKind::Spotlight => "\u{e626}",
		ToolbarItemKind::Undo => "\u{e038}",
		ToolbarItemKind::Redo => "\u{e036}",
		ToolbarItemKind::AutoCenter => "\u{e09c}",
		ToolbarItemKind::Scroll => "\u{e098}",
		ToolbarItemKind::Ocr => "\u{e23a}",
		ToolbarItemKind::Copy => "\u{e1ca}",
		ToolbarItemKind::Save => "\u{e248}",
	}
}

pub(super) fn preferences() -> (bool, bool) {
	(
		material::flag("showAltHintKeycap", true),
		platform::preference("frozenResizeHandleOrientation").as_deref() == Some("inward"),
	)
}

// The second row expands away from the selection, or inward from a screen edge
// when neither side has room for the toolbar.
fn toolbar_position(
	top: f32,
	bottom: f32,
	height: f32,
	screen: f32,
	prefer_top: bool,
) -> (f32, bool) {
	let above = top - height - 10. * SCALE;
	let below = bottom + 10. * SCALE;
	let limit = (screen - height - 10.).max(10.);

	if above >= 10. && (prefer_top || below > limit) {
		(above, true)
	} else if below <= limit {
		(below, false)
	} else if prefer_top {
		(10., false)
	} else {
		(limit, true)
	}
}

fn ink(dark: bool, alpha: u32) -> Rgba {
	gpui::rgba(if dark { 0xffffff00 | alpha } else { alpha })
}

fn color(c: FrozenOverlayEditColor) -> Rgba {
	let [r, g, b, a] = c.export_rgba();

	gpui::rgba(u32::from_be_bytes([r, g, b, a]))
}

#[cfg(test)]
mod tests {
	use crate::macos::foreground;
	use crate::macos::overlay::chrome::{self, SCALE};
	use rsnap_capture_core::{GlobalPoint, MonitorRect};

	#[test]
	fn hud_reserves_space_for_signed_display_coordinates() {
		let monitor = MonitorRect {
			id: 1,
			origin: GlobalPoint::new(-1920, 1080),
			width: 1920,
			height: 1200,
			scale_factor_x1000: 2000,
		};

		assert_eq!(
			chrome::hud_size(monitor, 1080., true),
			foreground::reserved_hud_size("x=-1920,y=-1200".len(), true)
		);
	}

	#[test]
	fn toolbar_prefers_the_configured_side_and_keeps_both_rows_on_screen() {
		let gap = 10. * SCALE;

		for height in [30., 60.] {
			let above = (140. - height - gap, true);
			let below = (380. + gap, false);

			assert_eq!(chrome::toolbar_position(140., 380., height, 600., true), above);
			assert_eq!(chrome::toolbar_position(140., 380., height, 600., false), below);
			assert_eq!(chrome::toolbar_position(0., 380., height, 600., true), below);
			assert_eq!(chrome::toolbar_position(140., 600., height, 600., false), above);
			assert_eq!(chrome::toolbar_position(0., 600., height, 600., true), (10., false));
			assert_eq!(
				chrome::toolbar_position(0., 600., height, 600., false),
				(590. - height, true)
			);
		}

		// A single row fits below, but opening the style controls needs the space above.
		assert_eq!(chrome::toolbar_position(140., 550., 30., 600., false), (550. + gap, false));
		assert_eq!(chrome::toolbar_position(140., 550., 60., 600., false), (80. - gap, true));
	}
}
