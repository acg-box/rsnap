//! Draw the moving selection in the AppKit cell that owns the segmented control’s presentation.
use std::cell::Cell;

use objc2::{
	DefinedClass as _, MainThreadMarker, MainThreadOnly as _, rc::Retained, runtime::AnyObject,
};
use objc2_app_kit::{
	NSBezierPath, NSColor, NSEvent, NSEventModifierFlags, NSFont, NSFontAttributeName,
	NSForegroundColorAttributeName, NSSegmentedCell, NSSegmentedControl, NSStringDrawing as _,
	NSView,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use serde::{Deserialize, Serialize};

use crate::macos::{
	selection,
	settings::{
		dashboard::{BODY, CONTROL_HEIGHT},
		widgets::Choices,
	},
};

objc2::define_class!(
	#[unsafe(super(NSSegmentedControl))]
	#[name = "RsnapSegments"]
	#[ivars = Face]
	pub(super) struct Segments;
	impl Segments {
		#[unsafe(method(keyDown:))]
		fn key_down(&self, event: &NSEvent) {
			let modified = NSEventModifierFlags::Command
				| NSEventModifierFlags::Control
				| NSEventModifierFlags::Option
				| NSEventModifierFlags::Shift;
			let arrow = match event.keyCode() {
				123 => -1, // Left arrow
				124 => 1,  // Right arrow
				_ => 0,
			};

			if arrow == 0 || event.modifierFlags().intersects(modified) {
				unsafe {
					let _: () = objc2::msg_send![super(self), keyDown: event];
				}
				return;
			}

			let next = self.selectedSegment() + arrow;
			if self.isEnabled() && (0..self.segmentCount()).contains(&next) {
				self.setSelectedSegment(next);
				unsafe {
					self.sendAction_to(self.action(), self.target().as_deref());
				}
			}
		}
	}
);

objc2::define_class!(
	#[unsafe(super(NSSegmentedCell))]
	#[name = "RsnapSegmentCell"]
	struct SegmentCell;
	impl SegmentCell {
		#[unsafe(method(drawWithFrame:inView:))]
		fn draw(&self, _: NSRect, view: &NSView) {
			if let Some(control) = view.downcast_ref::<Segments>() {
				control.paint();
			}
		}
	}
);

const HEIGHT: f64 = CONTROL_HEIGHT as f64;

// Give NSH the final width before it positions the control. Reporting the size
// after AppKit mounts it leaves the first frame outside the row.
#[derive(Deserialize, Serialize)]
pub(super) struct Label {
	title: String,
	width: f64,
	height: f64,
	slot: f64,
}
impl Label {
	pub fn measure(choices: Choices) -> Vec<Self> {
		let font = NSFont::systemFontOfSize(BODY.into());
		let attrs =
			unsafe { NSDictionary::from_slices(&[NSFontAttributeName], &[&*font as &AnyObject]) };

		choices
			.iter()
			.map(|(_, label)| {
				let title = label();
				let size = unsafe { NSString::from_str(title).sizeWithAttributes(Some(&attrs)) };

				Self {
					title: title.into(),
					width: size.width,
					height: size.height,
					slot: (size.width.ceil() + 16.).max(34.),
				}
			})
			.collect()
	}

	pub fn segment_width(&self) -> f64 {
		self.slot
	}

	pub fn paired_width(options: Choices, minimum: f64) -> f64 {
		Self::measure(options).iter().map(|label| label.slot * 2.).fold(minimum, f64::max)
	}

	// Expand hit areas, never glyph metrics. Prefer equal segments where every
	// translation fits. Otherwise distribute the spare space across the row.
	pub fn in_column(options: Choices, width: f64) -> Vec<Self> {
		let mut labels = Self::measure(options);
		let natural = labels.iter().map(Self::segment_width).sum::<f64>();
		let count = labels.len() as f64;

		if width > natural {
			let equal = labels.iter().all(|label| label.slot * count <= width);
			let spare = if equal { width } else { width - natural };

			for (i, label) in labels.iter_mut().enumerate() {
				let edge = |index: usize| (index as f64 * spare / count).round();

				label.slot = if equal { 0. } else { label.slot } + edge(i + 1) - edge(i);
			}
		}

		labels
	}
}

pub(super) struct Face {
	items: Vec<Item>,
	font: Retained<NSFont>,
	position: Cell<f32>,
	dark: Cell<bool>,
	enabled: Cell<bool>,
}

struct Item {
	title: Retained<NSString>,
	text: NSSize,
	left: f64,
	width: f64,
}

impl Segments {
	fn paint(&self) {
		let state = self.ivars();
		let dark = state.dark.get();
		let bounds = self.bounds();
		let color =
			|light, night| NSColor::colorWithWhite_alpha(if dark { night } else { light }, 1.);
		let round = |frame, radius| {
			NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(frame, radius, radius)
		};

		color(0.915, 0.145).setFill();
		round(bounds, 7.).fill();

		let pos = f64::from(state.position.get());
		let i = (pos.floor() as usize).min(state.items.len() - 1);
		let a = &state.items[i];
		let b = &state.items[(i + 1).min(state.items.len() - 1)];
		let t = pos.fract();
		let left = a.left + (b.left - a.left) * t;
		let width = a.width + (b.width - a.width) * t;
		let pill = round(selection::rect(left + 2., 2., width - 4., HEIGHT - 4.), 5.);

		color(
			if state.enabled.get() { 1. } else { 0.95 },
			if state.enabled.get() { 0.32 } else { 0.22 },
		)
		.setFill();

		pill.fill();

		color(0.83, 0.39).setStroke();

		pill.setLineWidth(0.5);
		pill.stroke();

		for (index, item) in state.items.iter().enumerate() {
			let weight = (1. - (index as f64 - pos).abs()).max(0.);
			let ink = if state.enabled.get() {
				color(0.32 - 0.24 * weight, 0.77 + 0.21 * weight)
			} else {
				color(0.45, 0.60)
			};
			let attrs = unsafe {
				NSDictionary::from_slices(
					&[NSFontAttributeName, NSForegroundColorAttributeName],
					&[&*state.font as &AnyObject, &*ink as &AnyObject],
				)
			};

			unsafe {
				item.title.drawAtPoint_withAttributes(
					NSPoint::new(
						item.left + (item.width - item.text.width) * 0.5,
						(HEIGHT - item.text.height) * 0.5,
					),
					Some(&attrs),
				)
			};
		}
	}

	pub fn new(choices: &[Label], index: usize, mtm: MainThreadMarker) -> Retained<Self> {
		let font = NSFont::systemFontOfSize(BODY.into());
		let mut left = 0.;
		let items = choices
			.iter()
			.map(|label| {
				let title = NSString::from_str(&label.title);
				let text = NSSize::new(label.width, label.height);
				let width = label.segment_width();
				let item = Item { title, text, left, width };

				left += width;

				item
			})
			.collect();
		let frame = selection::rect(0., 0., left, HEIGHT);
		let state = Face {
			items,
			font,
			position: Cell::new(index as f32),
			dark: Cell::new(false),
			enabled: Cell::new(true),
		};
		let control: Retained<Self> = unsafe {
			objc2::msg_send![super(Self::alloc(mtm).set_ivars(state)), initWithFrame:frame]
		};
		let cell: Retained<SegmentCell> = unsafe {
			objc2::msg_send![SegmentCell::alloc(mtm), initTextCell:&*NSString::from_str("")]
		};

		control.setCell(Some(&cell));
		control.setSegmentCount(choices.len() as isize);

		for (i, item) in control.ivars().items.iter().enumerate() {
			control.setLabel_forSegment(&item.title, i as isize);
			control.setWidth_forSegment(item.width, i as isize);
		}

		control
	}

	pub fn update(&self, position: f32, dark: bool, enabled: bool) {
		let state = self.ivars();
		let previous = (
			state.position.replace(position),
			state.dark.replace(dark),
			state.enabled.replace(enabled),
		);

		if previous != (position, dark, enabled) {
			NSView::setNeedsDisplay(self, true);
		}
	}
}
