use std::{cell::RefCell, ptr};

use async_channel::Sender;
use image::RgbaImage;
use nsh_core::{
	color,
	prelude::{
		self, AccessibilityRole, Accessible as _, FluentBuilder as _, Hsla, Interactive as _,
		IntoElement as _, ParentElement as _, Points, Rgba, Styled as _, View,
	},
};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use objc2_core_graphics::CGPath;
use objc2_foundation::{NSPoint, NSSize};

use crate::macos::{
	foreground,
	host::Host,
	material::{self, Frame, OverlayStyle},
	overlay::{
		Finish, Overlay,
		options::{self, Change},
	},
	platform, selection,
	surface::Surface,
};
use rsnap_capture_core::{
	FrozenOverlayEditStyle, GlobalRect, HostEvent, MonitorRect, RectPoints, ToolbarItemKind,
	ToolbarItemModel,
};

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

// Keep the AppKit glyphs and NSH hit targets in the same order.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Button {
	Tool(ToolbarItemModel),
	Cut,
	CancelScroll,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
	Press(Button),
	Style(Change),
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
}

#[derive(Clone, PartialEq)]
pub(super) struct Model {
	buttons: Vec<Item>,
	above: bool,
	dark: bool,
	frame: Frame,
	appearance: (Hsla, Rgba, f32),
	tool: Option<ToolbarItemKind>,
	style: FrozenOverlayEditStyle,
}
impl Model {
	// A box shadow clips out the interior. Classic Glass also shows the
	// shadow through its translucent fill, behind the controls.
	fn place_shadow(&self, view: &NSView) {
		let Some(layer) = view.layer() else { return };
		let (_, _, radius) = self.appearance;

		if radius == 0. {
			layer.setShadowOpacity(0.);

			return;
		}

		let (x, y, w, h) = self.frame;
		let bounds = selection::rect(
			x.into(),
			view.bounds().size.height - f64::from(y + h),
			w.into(),
			h.into(),
		);
		let r = 18_f64.min(bounds.size.height * 0.5);
		let path = unsafe { CGPath::with_rounded_rect(bounds, r, r, ptr::null()) };

		layer.setShadowPath(Some(&path));
		layer.setShadowRadius(f64::from(radius));
		layer.setShadowOffset(NSSize::ZERO);
		layer.setShadowOpacity(34. / 255.);
	}

	fn controls(self, tx: &Sender<Action>) -> View {
		let dark = self.dark;
		let count = self.buttons.len();
		let row = prelude::view()
			.flex_row()
			.flex_none()
			.w_full()
			.h(prelude::px(TOOLBAR_HEIGHT))
			.items_center()
			.justify_center()
			.gap(button_gap())
			.children(self.buttons.into_iter().map(|item| item.control(dark, tx.clone())));
		// Center both rows on the inside edge of the one-point glass rim.
		let surface =
			surface(self.frame, self.appearance).flex_col().pr(prelude::px(1.)).justify_center();
		let Some(tool) = self.tool else { return surface.child(row) };
		let options = options::style_row(tool, self.style, count, dark, tx);

		if self.above {
			surface.child(options).child(row)
		} else {
			surface.child(row).child(options)
		}
	}
}

pub(super) struct Toolbar {
	ui: Surface<Option<Model>>,
	current: RefCell<Option<Model>>,
}
impl Toolbar {
	pub fn new(host: &Host<Overlay>) -> Self {
		let (tx, rx) = async_channel::unbounded();
		let size = host.view.bounds().size;
		let ui = Surface::new(
			(size.width as i32, size.height as i32),
			true,
			None::<Model>,
			|_| {},
			move |state| {
				let tx = tx.clone();

				prelude::view()
					.size_full()
					.child(prelude::dynamic(move || state.get().map(|model| model.controls(&tx))))
					.into_element()
			},
		);
		let view = ui.view();

		view.setHidden(true);
		view.setFrame(host.view.bounds());
		view.setAutoresizingMask(
			NSAutoresizingMaskOptions::ViewWidthSizable
				| NSAutoresizingMaskOptions::ViewHeightSizable,
		);
		host.view.addSubview(&view);

		host.run(async move |listener| {
			while let Ok(action) = rx.recv().await {
				if listener
					.call(|overlay, h| {
						h.window.makeFirstResponder(Some(&h.view));

						match action {
							Action::Press(button)
								if overlay.buttons().any(|item| item == button)
									&& overlay.appearance(button).2 =>
								overlay.press_button(button, h),
							Action::Style(change) if !overlay.busy =>
								overlay.apply_style(change, h),
							_ => {},
						}
					})
					.is_err()
				{
					break;
				}
			}
		})
		.detach();

		Self { ui, current: RefCell::new(None) }
	}

	pub fn show(&self, model: Model) {
		if self.current.borrow().as_ref() == Some(&model) {
			return;
		}

		let view = self.ui.view();

		if self
			.current
			.borrow()
			.as_ref()
			.is_none_or(|old| old.frame != model.frame || old.appearance.2 != model.appearance.2)
		{
			model.place_shadow(&view);
		}

		self.current.replace(Some(model.clone()));
		self.ui.publish(Some(model));

		if view.isHidden() {
			view.setHidden(false);
		}
	}

	pub fn hide(&self) {
		if self.current.take().is_some() {
			self.ui.view().setHidden(true);
			self.ui.publish(None);
		}
	}

	pub fn contains(&self, point: NSPoint, height: f64) -> bool {
		self.current.borrow().as_ref().is_some_and(|model| {
			let (x, y, w, h) = model.frame;
			let px = point.x as f32;
			let py = (height - point.y) as f32;

			px >= x && px < x + w && py >= y && py < y + h
		})
	}
}

#[derive(Clone, Copy, PartialEq)]
struct Item {
	button: Button,
	selected: bool,
	enabled: bool,
	finished: bool,
	label: &'static str,
	key: &'static str,
}
impl Item {
	fn control(self, dark: bool, tx: Sender<Action>) -> View {
		let button = self.button;
		let separator = match button {
			Button::Tool(item) => matches!(
				item.kind,
				ToolbarItemKind::Mosaic
					| ToolbarItemKind::AutoCenter
					| ToolbarItemKind::Undo
					| ToolbarItemKind::Ocr
			),
			Button::Cut | Button::CancelScroll => false,
		};

		prelude::view()
			.w(prelude::px(BUTTON_SIDE))
			.h(prelude::px(BUTTON_SIDE))
			.flex_none()
			.relative()
			.rounded(prelude::px(6.))
			.role(AccessibilityRole::Button)
			.label(self.label)
			.disabled(!self.enabled)
			.when(self.selected && self.enabled, |d| d.bg(selected_background(dark)))
			.when(separator, |d| {
				d.child(frame((-(button_gap().0 + 0.5) / 2., 4., 0.5, 12.)).bg(ink(dark, 54)))
			})
			.when(self.enabled || self.finished, |d| d.tooltip(hint(self.label, self.key, dark)))
			.when(self.enabled, |d| {
				d.when(!self.selected, |d| d.hover(|s| s.bg(ink(dark, 23)))).on_press(move || {
					let _ = tx.try_send(Action::Press(button));
				})
			})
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

	pub(super) fn toolbar_layout(&self, r: GlobalRect) -> (Frame, bool) {
		let height = if self.style_tool().is_some() { EXPANDED_HEIGHT } else { TOOLBAR_HEIGHT };

		self.toolbar_at_height(r, height)
	}

	// Keep the stream fixed when the user opens or closes a tool's options.
	// Near the display edge the toolbar can move to the opposite side.
	pub(super) fn scroll_region(&self, r: GlobalRect, selection: RectPoints) -> RectPoints {
		let toolbar = [TOOLBAR_HEIGHT, EXPANDED_HEIGHT].map(|h| self.toolbar_at_height(r, h).0);

		stream_bounds(self.frame.monitor, selection, toolbar)
	}

	fn toolbar_at_height(&self, r: GlobalRect, height: f32) -> (Frame, bool) {
		let m = self.frame.monitor;
		let count = self.buttons().count() as f32;
		let width = 20. * SCALE + count * BUTTON_PITCH;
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
				let selected = (scrolling && item.kind == ToolbarItemKind::Scroll)
					|| (!self.review.cutting && item.selected);

				(glyph(item.kind), selected, self.enabled(item.kind, item.enabled))
			},
		}
	}

	pub(super) fn press_button(&mut self, button: Button, host: &Host<Self>) {
		match button {
			Button::Tool(item) => self.tool(item.kind, host),
			Button::Cut if self.scroll.is_some() => self.finish_scroll(Finish::Cut, host),
			Button::Cut => self.toggle_cut(host),
			Button::CancelScroll => self.dispatch(HostEvent::CancelRequested, host),
		}
	}

	fn button_hint(&self, button: Button) -> (&'static str, &'static str) {
		match button {
			Button::CancelScroll => (t!("Cancel scroll capture"), "Esc"),
			Button::Cut if self.scroll.is_some() =>
				(t!("Scroll up to shorten. Cutting ends scroll capture."), "X"),
			Button::Cut => (t!("Drag across the rows to remove."), "X"),
			Button::Tool(item) => match item.kind {
				ToolbarItemKind::Pointer => (t!("Pointer"), ""),
				ToolbarItemKind::Pen => (t!("Pen"), ""),
				ToolbarItemKind::Arrow => (t!("Arrow"), ""),
				ToolbarItemKind::Text => (t!("Text"), ""),
				ToolbarItemKind::Mosaic if item.selected => (t!("Drag a mask to move it."), ""),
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

		match k {
			ToolbarItemKind::Undo =>
				!self.undo_frames.is_empty() || self.editor.as_ref().is_some_and(|e| e.can_undo()),
			ToolbarItemKind::Redo =>
				!self.redo_frames.is_empty() || self.editor.as_ref().is_some_and(|e| e.can_redo()),
			ToolbarItemKind::Scroll if self.scroll.is_some() => true,
			ToolbarItemKind::Scroll =>
				default
					&& self.editable()
					&& self.editor.as_ref().is_none_or(|e| e.can_start_scroll()),
			ToolbarItemKind::AutoCenter =>
				default && self.editable() && self.editor.as_ref().is_none_or(|e| e.is_empty()),
			_ => default,
		}
	}

	pub(super) fn toolbar_model(&self, frame: Frame, above: bool, dark: bool) -> Model {
		let material = self.material.as_ref();
		let mut appearance = surface_style(material.map(|m| &m.style), dark);

		if material.is_none_or(|m| !m.style.liquid && m.style.classic.is_none()) {
			appearance.0 = prelude::rgba(if dark { 0x22242bd4 } else { 0xf9faffce }).into();
		}

		let buttons = self
			.buttons()
			.map(|button| {
				let (_, selected, enabled) = self.appearance(button);
				let finished = matches!(button, Button::Tool(item) if item.kind == ToolbarItemKind::Scroll)
					&& !self.busy
					&& self.editor.as_ref().is_some_and(|e| e.stitched());
				let (label, key) = if finished {
					(t!("Capture finished. Scroll to review."), "")
				} else {
					self.button_hint(button)
				};

				Item { button, selected, enabled, label, key, finished }
			})
			.collect();

		Model {
			buttons,
			above,
			dark,
			frame,
			appearance,
			style: self.style,
			tool: self.style_tool(),
		}
	}
}

// Match the single, pixel-aligned gap between adjacent controls on each screen.
pub(super) fn button_gap() -> Points {
	prelude::round_to_nearest_pixel(prelude::px(BUTTON_GAP))
}

pub(super) fn hint(label: &str, key: &str, dark: bool) -> View {
	let label = if key.is_empty() { label.to_owned() } else { format!("{label}  {key}") };

	prelude::view()
		.px(prelude::px(8.))
		.rounded(prelude::px(6.))
		.bg(prelude::rgb(if dark { 0x34363a } else { 0xf6f6f6 }))
		.child(
			prelude::text(label)
				.text_color(ink(dark, 230))
				.text_size(prelude::px(12.))
				.line_height(prelude::px(22.)),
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
	prelude::rgba(if dark { 0x3895ff47 } else { 0x007aff21 })
}

pub(super) fn ink(dark: bool, alpha: u32) -> Rgba {
	prelude::rgba(if dark { 0xffffff00 | alpha } else { alpha })
}

pub(in crate::macos) fn frame((x, y, w, h): Frame) -> View {
	prelude::view()
		.absolute()
		.left(prelude::px(x))
		.top(prelude::px(y))
		.w(prelude::px(w))
		.h(prelude::px(h))
}

pub(in crate::macos) fn surface(f: Frame, (fill, border, _): (Hsla, Rgba, f32)) -> View {
	frame(f).rounded(prelude::px(18.)).bg(fill).border(prelude::px(1.)).border_color(border)
}

pub(in crate::macos) fn surface_style(mat: Option<&OverlayStyle>, dark: bool) -> (Hsla, Rgba, f32) {
	let base = Hsla::from(prelude::rgb(if dark { 0x1c1c20 } else { 0xe8ecf3 }));
	let mut radius = 0.;
	let fill = match mat {
		// AppKit draws the rim and applies the chosen tint directly to Clear glass.
		Some(m) if m.liquid && m.clear =>
			return (color::transparent_black(), prelude::rgba(0), 0.),
		Some(m) if m.liquid => color::transparent_black(),
		Some(m) => {
			let amount = m.strength as f32 * if dark { 0.72 } else { 0.62 };
			let opacity = if m.classic.is_some() { 0.16 } else { 0.5 };

			radius = 10.;

			base.blend(m.tint.alpha(amount)).alpha(opacity)
		},
		None => base.alpha(0.5),
	};
	let stroke = if dark { 0.19 } else { 0.22 };

	(fill, ink(dark, (stroke * 255.) as u32), radius)
}

fn stream_bounds(monitor: MonitorRect, selection: RectPoints, toolbar: [Frame; 2]) -> RectPoints {
	let mut left = selection.x;
	let mut top = selection.y;
	let mut right = selection.x + selection.width;
	let mut bottom = selection.y + selection.height;

	for (x, y, w, h) in toolbar {
		left = left.min(x.floor() as u32);
		top = top.min(y.floor() as u32);
		right = right.max((x + w).ceil() as u32);
		bottom = bottom.max((y + h).ceil() as u32);
	}

	RectPoints::new(left, top, right.min(monitor.width) - left, bottom.min(monitor.height) - top)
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
	use rsnap_capture_core::{GlobalPoint, MonitorRect, RectPoints};

	#[test]
	fn scroll_stream_covers_the_selection_and_both_toolbar_positions() {
		let display = MonitorRect {
			id: 1,
			origin: GlobalPoint::new(-1_920, 1_080),
			width: 1_920,
			height: 600,
			scale_factor_x1000: 2_000,
		};
		let selection = RectPoints::new(280, 140, 320, 410);
		let compact = (246.25, 558.75, 387.5, chrome::TOOLBAR_HEIGHT);
		let expanded = (246.25, 71.25, 387.5, chrome::EXPANDED_HEIGHT);
		let region = chrome::stream_bounds(display, selection, [compact, expanded]);

		assert_eq!(region, RectPoints::new(246, 71, 388, 518));
		assert_eq!(region.scaled(display.scale_factor()), RectPoints::new(492, 142, 776, 1_036));

		let full = RectPoints::new(0, 0, display.width, display.height);

		assert_eq!(chrome::stream_bounds(display, full, [compact, expanded]), full);
	}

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
