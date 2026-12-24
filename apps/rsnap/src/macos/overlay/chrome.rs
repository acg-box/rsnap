use gpui::{
	Anchor, Anchored, AnyView, App, AppContext as _, Bounds, Context, Div, Hsla,
	InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, Rgba,
	SharedString, StatefulInteractiveElement as _, Styled as _, Window,
	prelude::FluentBuilder as _,
};
use image::RgbaImage;

use crate::macos::{
	foreground,
	material::{self, Frame, Material},
	overlay::Overlay,
	platform,
};
use rsnap_capture_core::{GlobalRect, HostEvent, MonitorRect, ToolbarItemKind, ToolbarItemModel};

pub(in crate::macos) const TOOLBAR_HEIGHT: f32 = 30.;
pub(in crate::macos) const BUTTON_PITCH: f32 = 28. * SCALE;
pub(in crate::macos) const EXPANDED_HEIGHT: f32 = TOOLBAR_HEIGHT * 2.;
pub(in crate::macos) const HALO: [(f32, u32, u32, f32); 3] = [
	(13., 0x00000033, 0x0000005c, 3.5),
	(10., 0x52e2ff4d, 0x52e2ffe0, 7.),
	(3.2, 0xe8fdfff2, 0, 0.),
];

pub(super) const SCALE: f32 = TOOLBAR_HEIGHT / 34.;
pub(super) const BUTTON_SIDE: f32 = 20.;
pub(super) const BUTTON_GAP: f32 = BUTTON_PITCH - BUTTON_SIDE;

// Keep the AppKit glyphs and GPUI click targets in the same order.
#[derive(Clone, Copy)]
pub(super) enum Button {
	Tool(ToolbarItemModel),
	Cut,
	CancelScroll,
}
impl Button {
	fn edits_image(self) -> bool {
		match self {
			Self::Tool(item) => item.kind.is_mode_tool(),
			Self::Cut => true,
			Self::CancelScroll => false,
		}
	}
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

// Keep shortcut hints in the delayed tooltip so they do not change the toolbar layout.
struct ToolTip {
	label: SharedString,
	dark: bool,
}
impl Render for ToolTip {
	fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
		gpui::div()
			.px(gpui::px(8.))
			.rounded(gpui::px(6.))
			.bg(gpui::rgb(if self.dark { 0x34363a } else { 0xf6f6f6 }))
			.text_color(ink(self.dark, 230))
			.text_size(gpui::px(12.))
			.line_height(gpui::px(22.))
			.child(self.label.clone())
	}
}

impl Overlay {
	pub(super) fn style_tool(&self) -> Option<ToolbarItemKind> {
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
							| ToolbarItemKind::Mosaic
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

	pub(super) fn toolbar_layout(&self, r: GlobalRect, scrolling: bool) -> (Frame, bool) {
		let m = self.frame.monitor;
		let count = self.buttons().count() as f32;
		let width = 20. * SCALE + count * BUTTON_PITCH;
		let height = if !scrolling && self.style_tool().is_some() {
			EXPANDED_HEIGHT
		} else {
			TOOLBAR_HEIGHT
		};
		let (left, top, image_width, image_height) = self.selection_frame(r);
		let (y, grows_up) =
			toolbar_position(top, top + image_height, height, m.height as f32, self.toolbar_above);
		let x = left + (image_width - width) * 0.5;

		((x.clamp(10., (m.width as f32 - width - 10.).max(10.)), y, width, height), grows_up)
	}

	pub(super) fn hud_bounds(&self) -> Frame {
		if !self.shows_sampler() {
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

	fn buttons(&self) -> impl Iterator<Item = Button> + '_ {
		self.core.scene_model().toolbar_items.iter().flat_map(|item| {
			let extra = (item.kind == ToolbarItemKind::Undo).then_some(Button::Cut);
			let button = if item.kind == ToolbarItemKind::Scroll && self.scroll_wait.is_some() {
				Button::CancelScroll
			} else {
				Button::Tool(*item)
			};

			extra.into_iter().chain([button])
		})
	}

	fn appearance(&self, button: Button) -> (&'static str, bool, bool) {
		let scrolling = self.scroll.is_some();

		match button {
			Button::Cut => ("\u{eae0}", self.review.cutting, !self.busy),
			Button::CancelScroll => ("\u{e4f6}", false, true),
			Button::Tool(item) => {
				let selected = if scrolling {
					item.kind == ToolbarItemKind::Scroll
				} else {
					!self.review.cutting && item.selected
				};

				(glyph(item.kind), selected, self.enabled(item.kind, item.enabled))
			},
		}
	}

	pub(super) fn press_button(&mut self, button: Button, w: &mut Window, cx: &mut Context<Self>) {
		if self.scroll.is_some() && button.edits_image() {
			self.finish_scroll(Some(button), w, cx);

			return;
		}

		self.apply_button(button, w, cx);
	}

	pub(super) fn apply_button(&mut self, button: Button, w: &mut Window, cx: &mut Context<Self>) {
		match button {
			Button::Tool(item) => self.tool(item.kind, w, cx),
			Button::Cut => self.toggle_cut(w, cx),
			Button::CancelScroll => self.dispatch(HostEvent::CancelRequested, w, cx),
		}
	}

	fn button_hint(&self, button: Button) -> (&'static str, &'static str) {
		match button {
			Button::CancelScroll => (t!("Cancel scroll capture"), "Esc"),
			Button::Cut => (t!("Drag across the rows to remove."), "X"),
			Button::Tool(item) => match item.kind {
				ToolbarItemKind::Pointer => (t!("Pointer"), ""),
				ToolbarItemKind::Pen => (t!("Pen"), ""),
				ToolbarItemKind::Arrow => (t!("Arrow"), ""),
				ToolbarItemKind::Text => (t!("Text"), ""),
				ToolbarItemKind::Mosaic if item.selected && self.scroll.is_none() =>
					(t!("Drag a mask to move it."), ""),
				ToolbarItemKind::Mosaic => (t!("Mosaic"), ""),
				ToolbarItemKind::Spotlight => (t!("Spotlight"), ""),
				ToolbarItemKind::Undo => (t!("Undo"), "⌘Z"),
				ToolbarItemKind::Redo => (t!("Redo"), "⇧⌘Z"),
				ToolbarItemKind::AutoCenter => (t!("Center content"), "C"),
				ToolbarItemKind::Scroll if self.scroll.is_some() => (t!("Finish & Edit"), "↩"),
				ToolbarItemKind::Scroll => (t!("Scroll capture"), "S"),
				ToolbarItemKind::Ocr => (t!("Copy text"), "R"),
				ToolbarItemKind::Copy => (t!("Copy"), "Space"),
				ToolbarItemKind::Save => (t!("Save"), "⌘S"),
			},
		}
	}

	pub(super) fn toolbar_glyphs(&self) -> Vec<(&'static str, bool, bool)> {
		self.buttons().map(|button| self.appearance(button)).collect()
	}

	pub(super) fn enabled(&self, k: ToolbarItemKind, default: bool) -> bool {
		if self.busy {
			return false;
		}
		if self.scroll.is_some() {
			default
				&& !matches!(
					k,
					ToolbarItemKind::AutoCenter | ToolbarItemKind::Undo | ToolbarItemKind::Redo
				)
		} else {
			match k {
				ToolbarItemKind::Undo =>
					!self.undo_frames.is_empty()
						|| self.editor.as_ref().is_some_and(|e| e.can_undo()),
				ToolbarItemKind::Redo =>
					!self.redo_frames.is_empty()
						|| self.editor.as_ref().is_some_and(|e| e.can_redo()),
				ToolbarItemKind::AutoCenter | ToolbarItemKind::Scroll =>
					default && self.editable() && self.editor.as_ref().is_none_or(|e| e.is_empty()),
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
		let side = BUTTON_SIDE;
		let gap = BUTTON_GAP;
		let mut row = gpui::div()
			.flex()
			.flex_none()
			.h(gpui::px(TOOLBAR_HEIGHT))
			.items_center()
			.justify_center()
			.gap(gpui::px(gap));

		for button in self.buttons() {
			let (_, selected, enabled) = self.appearance(button);
			let id = match button {
				Button::Tool(item) => format!("{:?}", item.kind),
				Button::Cut => "cut-rows".into(),
				Button::CancelScroll => "cancel-scroll".into(),
			};
			let separator = match button {
				Button::Tool(item) => matches!(
					item.kind,
					ToolbarItemKind::Mosaic
						| ToolbarItemKind::AutoCenter
						| ToolbarItemKind::Undo
						| ToolbarItemKind::Ocr
				),
				_ => false,
			};

			row = row.child(
				gpui::div()
					.id(SharedString::from(id))
					.size(gpui::px(side))
					.flex()
					.flex_none()
					.justify_center()
					.items_center()
					.rounded(gpui::px(6.))
					.when(selected && enabled, |d| d.bg(selected_background(dark)))
					.when(separator, |d| {
						d.relative()
							.child(frame((-(gap + 0.5) / 2., 4., 0.5, 12.)).bg(ink(dark, 54)))
					})
					.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
					.when(enabled, |d| {
						let (label, key) = self.button_hint(button);

						d.tooltip(hint(label, key, dark))
							.when(!selected, |d| d.hover(|s| s.bg(ink(dark, 23))))
							.on_click(
								cx.listener(move |this, _, w, cx| this.press_button(button, w, cx)),
							)
					}),
			);
		}

		// Only supply a solid backdrop when AppKit isn't drawing the material.
		let surface = surface
			.when(self.material.as_ref().is_none_or(|m| !m.liquid && !m.has_classic_glass()), |d| {
				d.bg(gpui::rgba(if dark { 0x22242bd4 } else { 0xf9faffce }))
			})
			.flex()
			.flex_col()
			.justify_center()
			.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
		let Some(tool) = self.style_tool() else { return surface.child(row) };
		let style = self.style_row(tool, self.buttons().count(), dark, cx);

		if above { surface.child(style).child(row) } else { surface.child(row).child(style) }
	}
}

pub(super) fn hint(
	label: &'static str,
	key: &'static str,
	dark: bool,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
	move |_, cx| {
		let label = if key.is_empty() {
			SharedString::from(label)
		} else {
			SharedString::from(format!("{label}  {key}"))
		};

		cx.new(|_| ToolTip { label, dark }).into()
	}
}

pub(super) fn frame((x, y, w, h): Frame) -> Div {
	gpui::div().absolute().left(gpui::px(x)).top(gpui::px(y)).w(gpui::px(w)).h(gpui::px(h))
}

pub(super) fn status_message(
	toolbar: Frame,
	above: bool,
	screen_height: f32,
	message: String,
) -> Anchored {
	let (x, y, width, height) = toolbar;
	let top = y - 26.;
	let bottom = y + height + 4.;
	let fits_below = bottom + 22. <= screen_height;
	let status_y = if (above && top >= 0.) || !fits_below { top.max(0.) } else { bottom };

	// Let the translated message determine its width, even when the HUD is narrow.
	gpui::anchored()
		.anchor(Anchor::TopCenter)
		.position(gpui::point(gpui::px(x + width * 0.5), gpui::px(status_y)))
		.snap_to_window_with_margin(gpui::px(6.))
		.child(
			gpui::div()
				.whitespace_nowrap()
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
		ToolbarItemKind::Undo => "\u{e014}",
		ToolbarItemKind::Redo => "\u{e016}",
		ToolbarItemKind::AutoCenter => "\u{e1d8}",
		ToolbarItemKind::Scroll => "\u{e332}",
		ToolbarItemKind::Ocr => "\u{e198}",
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

pub(super) fn selected_background(dark: bool) -> Rgba {
	gpui::rgba(if dark { 0x3895ff47 } else { 0x007aff21 })
}

pub(super) fn ink(dark: bool, alpha: u32) -> Rgba {
	gpui::rgba(if dark { 0xffffff00 | alpha } else { alpha })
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
	let fill = match mat {
		// AppKit draws the rim and applies the chosen tint directly to Clear glass.
		Some(m) if m.liquid && m.clear => return (gpui::transparent_black(), gpui::rgba(0), 0.),
		Some(m) if m.liquid => gpui::transparent_black(),
		Some(m) => {
			let amount = m.strength * if dark { 0.72 } else { 0.62 };
			let opacity = if m.has_classic_glass() { 0.16 } else { 0.5 };

			radius = 10.;

			base.blend(m.tint.alpha(amount)).alpha(opacity)
		},
		None => base.alpha(0.5),
	};
	let stroke = if dark { 0.19 } else { 0.22 };

	(fill, ink(dark, (stroke * 255.) as u32), radius)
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

#[cfg(test)]
mod tests {
	use crate::macos::{
		foreground,
		overlay::chrome::{self, SCALE},
	};
	use rsnap_capture_core::{GlobalPoint, MonitorRect};

	#[test]
	fn hud_reserves_space_for_signed_display_coordinates() {
		let monitor = MonitorRect {
			id: 1,
			origin: GlobalPoint::new(-1_920, 1_080),
			width: 1_920,
			height: 1_200,
			scale_factor_x1000: 2_000,
		};

		assert_eq!(
			chrome::hud_size(monitor, 1_080., true),
			foreground::reserved_hud_size("x=-1920,y=-1200".len(), true)
		);
	}

	#[test]
	fn toolbar_prefers_the_configured_side_and_keeps_both_rows_on_screen() {
		let gap = 10. * SCALE;

		for height in [chrome::TOOLBAR_HEIGHT, chrome::EXPANDED_HEIGHT] {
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

		let expanded = chrome::EXPANDED_HEIGHT;

		assert_eq!(
			chrome::toolbar_position(140., 550., expanded, 600., false),
			(140. - expanded - gap, true)
		);
	}
}
