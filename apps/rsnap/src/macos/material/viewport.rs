//! Bound the native HUD without moving its AppKit view on every pointer update.
use std::cell::Cell;

use objc2::{MainThreadOnly as _, Message as _, rc::Retained};
use objc2_app_kit::{NSView, NSWindowOrderingMode};
use objc2_core_graphics::{CGRectInset, CGRectIntersection, CGRectOffset, CGRectUnion};
use objc2_foundation::{NSPoint, NSRect};
use objc2_quartz_core::{CALayer, CATransform3D};

use crate::macos::selection;

const WIDTH: f64 = 480.;
const HEIGHT: f64 = 292.;

pub(super) struct Viewport {
	pub(super) view: Retained<NSView>,
	pub(super) canvas: Retained<NSView>,
	layer: Retained<CALayer>,
	translation: Cell<NSPoint>,
	pointer_y: Cell<Option<f64>>,
	contains_halo: bool,
}
impl Viewport {
	pub(super) fn new(canvas: &NSView, screen: NSRect, contains_halo: bool) -> Option<Self> {
		if screen.size.width <= WIDTH && screen.size.height <= HEIGHT {
			return None;
		}

		let parent = unsafe { canvas.superview() }?;
		let height = screen.size.height.min(HEIGHT);
		let initial =
			selection::rect(0., screen.size.height - height, screen.size.width.min(WIDTH), height);
		let view = NSView::initWithFrame(NSView::alloc(canvas.mtm()), initial);

		view.setWantsLayer(true);

		let layer = view.layer()?;

		layer.setMasksToBounds(true);
		// Keep the original full-window surface for hits, messages, and the frozen editor.
		parent.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, Some(canvas));
		view.setBoundsOrigin(initial.origin);

		Some(Self {
			view,
			canvas: canvas.retain(),
			layer,
			translation: Cell::default(),
			pointer_y: Cell::default(),
			contains_halo,
		})
	}

	pub(super) fn follow(&self, screen: NSRect, pointer: NSRect, panels: [Option<NSRect>; 2]) {
		let Some(required) =
			viewport_footprint(screen, self.contains_halo.then_some(pointer), panels)
		else {
			return;
		};
		let current = self.view.bounds();
		let moved_vertically = self
			.pointer_y
			.replace(Some(pointer.origin.y))
			.is_some_and(|previous| previous != pointer.origin.y);
		let min_height =
			viewport_height(current, screen, required, panels[1].is_some(), moved_vertically);
		let next = moved(current, screen, required, min_height);
		let bounds = next.unwrap_or(current);
		let translation = match panels {
			[None, None] => NSPoint::ZERO,
			// Center the expanded panels independently of the space reserved for the pointer.
			// Their viewport-local positions can then stay fixed as that space changes.
			[Some(hud), Some(loupe)] =>
				group_translation(bounds, required, CGRectUnion(hud, loupe)),
			_ => group_translation(bounds, required, required),
		};

		if next.is_none() && self.translation.get() == translation {
			return;
		}

		if let Some(next) = next {
			if next.size == current.size {
				self.view.setFrameOrigin(next.origin);
			} else {
				self.view.setFrame(next);
			}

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

fn viewport_footprint(
	screen: NSRect,
	halo: Option<NSRect>,
	panels: [Option<NSRect>; 2],
) -> Option<NSRect> {
	let mut frames = halo
		.map(|halo| CGRectInset(halo, -18., -18.))
		.into_iter()
		.chain(panels.into_iter().flatten());
	let mut bounds = frames.next()?;

	for frame in frames {
		bounds = CGRectUnion(bounds, frame);
	}

	Some(CGRectIntersection(CGRectInset(bounds, -8., -8.), screen))
}

fn viewport_height(
	current: NSRect,
	screen: NSRect,
	required: NSRect,
	sampling: bool,
	moved_vertically: bool,
) -> f64 {
	// A sampler crossing the vertical edge of its viewport has little runway.
	// Grow once for the rest of the expanded session. Horizontal motion keeps
	// the compact backing, and closing the sampler restores it.
	let crosses_edge = required.origin.y < current.origin.y || required.max().y > current.max().y;

	if sampling && (current.size.height == screen.size.height || moved_vertically && crosses_edge) {
		screen.size.height
	} else {
		HEIGHT
	}
}

// Center the panels while keeping the complete footprint inside the viewport.
fn group_translation(bounds: NSRect, required: NSRect, anchor: NSRect) -> NSPoint {
	let axis =
		|origin: f64, span: f64, view: f64, extent: f64, anchor_origin: f64, anchor_span: f64| {
			let centered = (anchor_origin + (anchor_span - extent) * 0.5 - view).round();
			let first = (origin + span - view - extent).ceil();
			let last = (origin - view).floor();

			if first <= last { centered.clamp(first, last) } else { origin - view }
		};

	NSPoint::new(
		axis(
			required.origin.x,
			required.size.width,
			bounds.origin.x,
			bounds.size.width,
			anchor.origin.x,
			anchor.size.width,
		),
		axis(
			required.origin.y,
			required.size.height,
			bounds.origin.y,
			bounds.size.height,
			anchor.origin.y,
			anchor.size.height,
		),
	)
}

fn moved(current: NSRect, screen: NSRect, required: NSRect, min_height: f64) -> Option<NSRect> {
	if required.is_empty() {
		return None;
	}

	let (x, w) = move_axis(
		current.origin.x,
		current.size.width,
		required.origin.x,
		required.max().x,
		screen.size.width,
		WIDTH,
	);
	let (y, h) = move_axis(
		current.origin.y,
		current.size.height,
		required.origin.y,
		required.max().y,
		screen.size.height,
		min_height,
	);
	let next = selection::rect(x, y, w, h);

	(next != current).then_some(next)
}

fn move_axis(
	current: f64,
	current_size: f64,
	first: f64,
	last: f64,
	extent: f64,
	preferred: f64,
) -> (f64, f64) {
	let end = current + current_size;
	let first = first.floor();
	let last = last.ceil();
	let size = preferred.max(last - first).min(extent);

	if first >= current && last <= end && size == current_size {
		return (current, current_size);
	}

	// Put the spare space ahead of the moving HUD. Re-centering would use only
	// half of it and make AppKit relocate the same backing view twice as often.
	let origin = match (first < current, last > end) {
		(true, false) => last - size,
		(false, true) => first,
		_ => ((first + last - size) * 0.5).round(),
	};

	(origin.clamp(0., extent - size), size)
}

#[cfg(test)]
mod tests {
	use objc2_core_graphics::{CGRectContainsRect, CGRectOffset};

	use crate::macos::{
		material::viewport::{self, HEIGHT, WIDTH},
		selection,
	};

	#[test]
	fn expanded_sampler_pins_vertical_span_only_after_vertical_motion_crosses_it() {
		let screen = selection::rect(0., 0., 2_560., 1_080.);
		let current = selection::rect(60., 420., WIDTH, HEIGHT);
		let inside = selection::rect(210., 450., 160., 200.);
		let outside = selection::rect(210., 580., 160., 200.);

		assert_eq!(viewport::viewport_height(current, screen, inside, true, true), HEIGHT);
		assert_eq!(viewport::viewport_height(current, screen, outside, true, false), HEIGHT);

		let height = viewport::viewport_height(current, screen, outside, true, true);

		assert_eq!(height, screen.size.height);

		let expanded = viewport::moved(current, screen, outside, height).unwrap();

		assert_eq!(expanded, selection::rect(60., 0., WIDTH, screen.size.height));
		assert_eq!(viewport::viewport_height(expanded, screen, inside, true, false), height);
		assert_eq!(viewport::moved(expanded, screen, inside, height), None);
		assert_eq!(viewport::viewport_height(expanded, screen, inside, false, false), HEIGHT);
	}

	#[test]
	fn moving_one_axis_leaves_space_ahead_without_moving_the_other() {
		let screen = selection::rect(0., 0., 2_560., 1_080.);
		let current = selection::rect(60., 420., WIDTH, HEIGHT);
		let up = selection::rect(210., 580., 160., 200.);
		let down = selection::rect(210., 390., 160., 200.);

		assert_eq!(
			viewport::moved(current, screen, up, HEIGHT),
			Some(selection::rect(60., 580., WIDTH, HEIGHT)),
		);
		assert_eq!(
			viewport::moved(current, screen, down, HEIGHT),
			Some(selection::rect(60., 590. - HEIGHT, WIDTH, HEIGHT)),
		);
	}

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
			current = viewport::moved(current, screen, required, HEIGHT).unwrap_or(current);

			assert!(CGRectContainsRect(current, required) && CGRectContainsRect(screen, current));

			let shift = viewport::group_translation(current, required, required);
			let local = CGRectOffset(required, -shift.x, -shift.y);

			assert!(CGRectContainsRect(current, local));
			assert_eq!(CGRectOffset(local, shift.x, shift.y), required);
			assert_eq!((shift.x.fract(), shift.y.fract()), (0., 0.));
			assert_eq!(viewport::moved(current, screen, required, HEIGHT), None);
		}
	}

	#[test]
	fn centers_expanded_panels_while_the_pointer_changes_the_footprint() {
		let viewport = selection::rect(100., 100., WIDTH, HEIGHT);
		let panels = selection::rect(204., 220., 140., 130.);
		let first = selection::rect(200., 190., 205., 175.);
		let second = selection::rect(200., 204., 144., 156.);
		let shift = viewport::group_translation(viewport, first, panels);

		assert_eq!(viewport::group_translation(viewport, second, panels), shift);

		for required in [first, second] {
			let local = CGRectOffset(required, -shift.x, -shift.y);

			assert!(CGRectContainsRect(viewport, local));
			assert_eq!(CGRectOffset(local, shift.x, shift.y), required);
		}
	}

	#[test]
	fn pads_and_clips_a_single_panel_in_either_slot() {
		let screen = selection::rect(0., 0., 200., 100.);
		let panel = selection::rect(140., 75., 56., 20.);
		let expected = selection::rect(132., 67., 68., 33.);

		for panels in [[Some(panel), None], [None, Some(panel)]] {
			assert_eq!(viewport::viewport_footprint(screen, None, panels), Some(expected));
		}
	}

	#[test]
	fn independent_halo_needs_no_viewport_space() {
		let screen = selection::rect(0., 0., 2_560., 1_080.);
		let hud = selection::rect(1_800., 100., 164., 36.);
		let loupe = selection::rect(1_800., 143., 120., 120.);
		let legacy_halo = selection::rect(2_050., 280., 1., 1.);
		let panels = [Some(hud), Some(loupe)];
		let required = viewport::viewport_footprint(screen, None, panels).unwrap();
		let legacy = viewport::viewport_footprint(screen, Some(legacy_halo), panels).unwrap();

		assert!(CGRectContainsRect(required, hud) && CGRectContainsRect(required, loupe));
		assert!(!CGRectContainsRect(required, legacy_halo));
		assert!(CGRectContainsRect(legacy, required));
		assert!(viewport::viewport_footprint(screen, None, [None; 2]).is_none());
	}
}
