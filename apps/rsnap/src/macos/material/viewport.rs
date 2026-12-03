//! Keep moving native HUD layers in a small part of the existing input window.
use objc2::{MainThreadOnly as _, Message as _, rc::Retained};
use objc2_app_kit::{NSView, NSWindowOrderingMode};
use objc2_core_graphics::{CGRectContainsRect, CGRectInset, CGRectIntersection, CGRectUnion};
use objc2_foundation::NSRect;
use objc2_quartz_core::CATransaction;

use crate::macos::selection::rect;

const WIDTH: f64 = 480.;
const HEIGHT: f64 = 292.;

pub(super) struct Viewport {
	pub(super) view: Retained<NSView>,
	pub(super) metal: Retained<NSView>,
}
impl Viewport {
	pub(super) fn new(metal: &NSView, screen: NSRect) -> Option<Self> {
		if screen.size.width <= WIDTH && screen.size.height <= HEIGHT {
			return None;
		}
		let parent = unsafe { metal.superview() }?;
		let height = screen.size.height.min(HEIGHT);
		let initial = rect(0., screen.size.height - height, screen.size.width.min(WIDTH), height);
		let view = NSView::initWithFrame(NSView::alloc(metal.mtm()), initial);
		view.setWantsLayer(true);
		view.layer()?.setMasksToBounds(true);
		// GPUI keeps the original full-window surface for hits, messages, and the frozen editor.
		parent.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, Some(metal));
		view.setBoundsOrigin(initial.origin);
		Some(Self { view, metal: metal.retain() })
	}
	pub(super) fn follow(&self, screen: NSRect, pointer: NSRect, panels: [Option<NSRect>; 2]) {
		// Include the halo shadow and a little clear space around the glass rims.
		let required = panels
			.into_iter()
			.flatten()
			.fold(CGRectInset(pointer, -18., -18.), |a, b| CGRectUnion(a, b));
		let required = CGRectIntersection(CGRectInset(required, -8., -8.), screen);
		if let Some(next) = moved(self.view.bounds(), screen, required) {
			CATransaction::begin();
			CATransaction::setDisableActions(true);
			self.view.setFrame(next);
			// Children continue to use the original window coordinates.
			self.view.setBoundsOrigin(next.origin);
			CATransaction::commit();
		}
	}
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
	Some(rect(x, y, w, h))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn keeps_visible_controls_on_screen_across_jumps() {
		let screen = rect(0., 0., 2560., 1080.);
		let mut current = rect(0., 788., WIDTH, HEIGHT);
		for required in [
			rect(25., 805., 325., 181.),
			rect(2100.5, 10.5, 350., 195.),
			rect(0., 0., 280., 182.),
			rect(1800.25, 843., 650.25, 219.),
			rect(300.75, 22.75, 612., 317.),
			rect(2440., 960., 120., 120.),
		] {
			current = moved(current, screen, required).unwrap_or(current);
			assert!(CGRectContainsRect(current, required) && CGRectContainsRect(screen, current));
			assert_eq!(moved(current, screen, required), None);
		}
	}
}
