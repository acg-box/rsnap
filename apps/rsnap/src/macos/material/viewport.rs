//! Keep moving native HUD layers in a small part of the existing input window.
use std::cell::Cell;

use objc2::{MainThreadOnly as _, Message as _, rc::Retained};
use objc2_app_kit::{NSView, NSWindowOrderingMode};
use objc2_core_graphics::{
	CGRectContainsRect, CGRectInset, CGRectIntersection, CGRectOffset, CGRectUnion,
};
use objc2_foundation::{NSPoint, NSRect};
use objc2_quartz_core::{CALayer, CATransform3D};

use crate::macos::selection;

const WIDTH: f64 = 480.;
const HEIGHT: f64 = 292.;

pub(super) struct Viewport {
	pub(super) view: Retained<NSView>,
	pub(super) metal: Retained<NSView>,
	layer: Retained<CALayer>,
	translation: Cell<NSPoint>,
}
impl Viewport {
	pub(super) fn new(metal: &NSView, screen: NSRect) -> Option<Self> {
		if screen.size.width <= WIDTH && screen.size.height <= HEIGHT {
			return None;
		}

		let parent = unsafe { metal.superview() }?;
		let height = screen.size.height.min(HEIGHT);
		let initial =
			selection::rect(0., screen.size.height - height, screen.size.width.min(WIDTH), height);
		let view = NSView::initWithFrame(NSView::alloc(metal.mtm()), initial);

		view.setWantsLayer(true);

		let layer = view.layer()?;

		layer.setMasksToBounds(true);
		// GPUI keeps the original full-window surface for hits, messages, and the frozen editor.
		parent.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, Some(metal));
		view.setBoundsOrigin(initial.origin);

		Some(Self { view, metal: metal.retain(), layer, translation: Cell::default() })
	}
	pub(super) fn follow(&self, screen: NSRect, pointer: NSRect, panels: [Option<NSRect>; 2]) {
		// Include the halo shadow and a little clear space around the glass rims.
		let required = panels
			.into_iter()
			.flatten()
			.fold(CGRectInset(pointer, -18., -18.), |a, b| CGRectUnion(a, b));
		let required = CGRectIntersection(CGRectInset(required, -8., -8.), screen);
		let current = self.view.bounds();
		let next = moved(current, screen, required);
		// A lone halo already moves as a CALayer. The glass panels and their foreground
		// move together so AppKit does not rebuild cursor regions at every position.
		let translation = if panels.iter().any(Option::is_some) {
			group_translation(next.unwrap_or(current), required)
		} else {
			NSPoint::ZERO
		};

		if next.is_none() && self.translation.get() == translation {
			return;
		}

		if let Some(next) = next {
			self.view.setFrame(next);
			self.view.setBoundsOrigin(next.origin);
		}

		if self.translation.replace(translation) != translation {
			self.layer.setSublayerTransform(CATransform3D::new_translation(
				translation.x,
				translation.y,
				0.,
			));
		}
	}

	pub(super) fn local(&self, frame: NSRect) -> NSRect {
		let offset = self.translation.get();

		CGRectOffset(frame, -offset.x, -offset.y)
	}
}

// Keep the controls inside the viewport both before and after composition.
fn group_translation(bounds: NSRect, required: NSRect) -> NSPoint {
	let axis = |origin: f64, span: f64, view: f64, extent: f64| {
		let centered = (origin + (span - extent) * 0.5 - view).round();
		let first = (origin + span - view - extent).ceil();
		let last = (origin - view).floor();

		if first <= last { centered.clamp(first, last) } else { origin - view }
	};

	NSPoint::new(
		axis(required.origin.x, required.size.width, bounds.origin.x, bounds.size.width),
		axis(required.origin.y, required.size.height, bounds.origin.y, bounds.size.height),
	)
}

fn moved(current: NSRect, screen: NSRect, required: NSRect) -> Option<NSRect> {
	if CGRectContainsRect(current, required) || required.is_empty() {
		return None;
	}

	let axis = |origin: f64, len: f64, extent: f64, preferred: f64| {
		// Round outward before centering. A wide panel can start on a half point.
		let first = origin.floor();
		let last = (origin + len).ceil();
		let size = preferred.max(last - first).min(extent);

		(((first + last - size) * 0.5).round().clamp(0., extent - size), size)
	};
	let (x, w) = axis(required.origin.x, required.size.width, screen.size.width, WIDTH);
	let (y, h) = axis(required.origin.y, required.size.height, screen.size.height, HEIGHT);

	Some(selection::rect(x, y, w, h))
}

#[cfg(test)]
mod tests {

	use crate::macos::material::viewport::{self, CGRectContainsRect, CGRectOffset, HEIGHT, WIDTH};
	use crate::macos::selection;

	#[test]
	fn keeps_visible_controls_on_screen_across_jumps() {
		let screen = selection::rect(0., 0., 2_560., 1_080.);
		let mut current = selection::rect(0., 788., WIDTH, HEIGHT);

		for required in [
			selection::rect(25., 805., 325., 181.),
			selection::rect(2_100.5, 10.5, 350., 195.),
			selection::rect(0., 0., 280., 182.),
			selection::rect(1_800.25, 843., 650.25, 219.),
			selection::rect(300.75, 22.75, 612., 317.),
			selection::rect(2_440., 960., 120., 120.),
			selection::rect(2_291., 607.5, 269., 180.25),
		] {
			current = viewport::moved(current, screen, required).unwrap_or(current);

			assert!(CGRectContainsRect(current, required) && CGRectContainsRect(screen, current));

			let shift = viewport::group_translation(current, required);
			let local = CGRectOffset(required, -shift.x, -shift.y);

			assert!(CGRectContainsRect(current, local));
			assert_eq!(CGRectOffset(local, shift.x, shift.y), required);
			assert_eq!((shift.x.fract(), shift.y.fract()), (0., 0.));
			assert_eq!(viewport::moved(current, screen, required), None);
		}
	}
}
