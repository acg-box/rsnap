//! Draw the selection between the captured desktop and the native glass.
use std::cell::{Cell, OnceCell, RefCell};

use objc2::{
	DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained, runtime::AnyObject,
};
use objc2_app_kit::{
	NSBezierPath, NSColor, NSFont, NSFontWeightMedium, NSGraphicsContext, NSStringDrawing as _,
	NSView, NSWindingRule,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGPath, CGRectContainsRect, CGRectInset, CGRectUnion};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CAShapeLayer, CATransaction, kCAFillRuleEvenOdd};

use crate::macos::foreground;

objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name="RsnapSelectionView"]
	#[ivars=SelectionState]
	pub(super) struct SelectionView;
	impl SelectionView {
		#[unsafe(method(drawRect:))]
		fn draw(&self, _: NSRect) {
			if let Some(state) = self.ivars().selection.borrow().as_ref().filter(|s| s.dimensions.is_some()) { state.draw(self.bounds()); }
		}
	}
);

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
	pub rect: NSRect,
	pub corners: [f64; 4],
	pub glass: Option<NSRect>,
	pub loupe: Option<NSRect>,
	pub handles: bool,
	pub inward: bool,
	pub dimensions: Option<(u32, u32)>,
	pub scale: f64,
}
impl Selection {
	fn draw(&self, bounds: NSRect) {
		let r = self.rect;

		NSGraphicsContext::saveGraphicsState_class();

		let shade = NSBezierPath::bezierPathWithRect(bounds);

		shade.appendBezierPathWithRect(r);
		shade.setWindingRule(NSWindingRule::EvenOdd);

		for frame in [self.glass, self.loupe].into_iter().flatten() {
			if !CGRectContainsRect(r, frame) {
				let clip = NSBezierPath::bezierPathWithRect(bounds);

				clip.appendBezierPathWithRoundedRect_xRadius_yRadius(frame, 18., 18.);
				clip.setWindingRule(NSWindingRule::EvenOdd);
				clip.addClip();
			}
		}

		NSColor::colorWithCalibratedWhite_alpha(0., 176. / 255.).setFill();

		shade.fill();

		NSGraphicsContext::restoreGraphicsState_class();

		let Some(dimensions) = self.dimensions else { return };
		let outset = (1.55 + 1. / self.scale) * 0.5;
		let path = NSBezierPath::bezierPath();
		let (x, y, w, h) = (
			r.origin.x - outset,
			r.origin.y - outset,
			r.size.width + 2. * outset,
			r.size.height + 2. * outset,
		);
		let perimeter = 2. * (w + h);
		let step = perimeter / (perimeter / 12.2).round().max(1.);
		// Each straight segment has butt caps, including dashes that cross corners.
		let edges = [
			(x, y, 1., 0., w),
			(x + w, y, 0., 1., h),
			(x + w, y + h, -1., 0., w),
			(x, y + h, 0., -1., h),
		];
		let mut distance = 0.;

		for (x, y, dx, dy, length) in edges {
			let mut start = (distance / step).floor() * step;

			while start < distance + length {
				let a = start.max(distance) - distance;
				let b = (start + 8_f64.min(step)).min(distance + length) - distance;

				if b > a {
					path.moveToPoint(NSPoint::new(x + dx * a, y + dy * a));
					path.lineToPoint(NSPoint::new(x + dx * b, y + dy * b));
				}

				start += step;
			}

			distance += length;
		}

		stroke(&path, 1.55, 0.75, 116., 248.);

		if self.handles {
			let handles = NSBezierPath::bezierPath();

			for (x, dx) in [(r.origin.x, -1.), (r.origin.x + r.size.width, 1.)] {
				for (y, dy) in [(r.origin.y, -1.), (r.origin.y + r.size.height, 1.)] {
					let offset = if self.inward { 2.5 } else { 10.5 };
					let dir = if self.inward { 1. } else { -1. };
					let p = NSPoint::new(x + dx * offset, y + dy * offset);

					handles.moveToPoint(NSPoint::new(p.x + dx * dir * 8., p.y));
					handles.lineToPoint(p);
					handles.lineToPoint(NSPoint::new(p.x, p.y + dy * dir * 8.));
				}
			}

			stroke(&handles, 1.3, 0.8, 124., 246.);
		}

		self.badge(bounds, dimensions).draw();
	}
	fn badge(&self, bounds: NSRect, (width, height): (u32, u32)) -> Badge {
		let r = self.rect;
		let mut label = format!("{width}x{height}px");

		if (self.scale - 1.).abs() > 0.005 {
			label.push_str(&format!(" @{}x", self.scale));
		}

		let text = NSString::from_str(&label);
		let size =
			unsafe { text.sizeWithAttributes(Some(&badge_attributes(&NSColor::whiteColor()))) };
		let (w, h) = (size.width.ceil(), size.height.ceil());
		let x = r.origin.x + r.size.width - w;
		let outside = rect(x, r.origin.y - 8. - h, w, h);
		let intersects = |b: NSRect| {
			self.glass.is_some_and(|t| {
				b.origin.x - 4. < t.origin.x + t.size.width
					&& b.origin.x + b.size.width + 4. > t.origin.x
					&& b.origin.y - 4. < t.origin.y + t.size.height
					&& b.origin.y + b.size.height + 4. > t.origin.y
			})
		};
		let fits = |b: NSRect| {
			b.origin.x >= 8.
				&& b.origin.y >= 8.
				&& b.origin.x + b.size.width <= bounds.size.width - 8.
				&& b.origin.y + b.size.height <= bounds.size.height - 8.
		};
		let above = rect(x, r.origin.y + r.size.height + 8., w, h);
		let inside = rect(
			(x - 8.).clamp(8., (bounds.size.width - w - 8.).max(8.)),
			(r.origin.y + 8.).clamp(8., (bounds.size.height - h - 8.).max(8.)),
			w,
			h,
		);
		let frame = [outside, above, inside]
			.into_iter()
			.find(|&b| fits(b) && !intersects(b))
			.unwrap_or_else(|| {
				// A full-height selection can have the toolbar inside its lower edge.
				let mut frame = inside;

				if let Some(t) = self.glass {
					frame.origin.y = t.max().y + 8.;

					if !fits(frame) {
						frame.origin.y = t.origin.y - h - 8.;
					}
				}

				frame
			});

		Badge { text, frame }
	}

	fn bitmap_bounds(&self, bounds: NSRect, dimensions: (u32, u32)) -> NSRect {
		let badge = self.badge(bounds, dimensions);
		// Include the 10.5-point outer handles and the antialiased strokes.
		let border = CGRectInset(self.rect, -12.5, -12.5);
		let label = CGRectInset(badge.frame, -2., -2.);

		[self.glass, self.loupe]
			.into_iter()
			.flatten()
			.fold(CGRectUnion(border, label), |area, panel| {
				CGRectUnion(area, CGRectInset(panel, -1., -1.))
			})
	}
}

pub(super) struct SelectionState {
	selection: RefCell<Option<Selection>>,
	shade: Retained<CAShapeLayer>,
	cutout: Cell<Option<NSRect>>,
	mask: OnceCell<Retained<CAShapeLayer>>,
}

struct Badge {
	text: Retained<NSString>,
	frame: NSRect,
}
impl Badge {
	fn draw(&self) {
		let pos = self.frame.origin;

		for (dx, dy, v, a) in [
			(0., -1., 0., 0.6),
			(-1., 0., 0., 0.75),
			(1., 0., 0., 0.75),
			(0., 1., 0., 0.75),
			(0., 0., 1., 0.98),
		] {
			let color = NSColor::colorWithCalibratedWhite_alpha(v, a);

			unsafe {
				self.text.drawAtPoint_withAttributes(
					NSPoint::new(pos.x + dx, pos.y + dy),
					Some(&badge_attributes(&color)),
				)
			};
		}
	}
}

#[derive(Clone, Copy, PartialEq)]
struct LiveShade {
	selected: NSRect,
	corners: [f64; 4],
	cutouts: [Option<NSRect>; 2],
	scale: f64,
}
impl LiveShade {
	fn of(selection: &Selection) -> Option<Self> {
		selection.dimensions.is_none().then(|| Self {
			selected: selection.rect,
			corners: selection.corners,
			cutouts: [selection.glass, selection.loupe]
				.map(|r| r.filter(|r| !selection_contains(selection.rect, selection.corners, *r))),
			scale: selection.scale,
		})
	}

	fn path(self, bounds: NSRect) -> Option<CFRetained<CGPath>> {
		let screen = NSBezierPath::bezierPathWithRect(bounds).CGPath();
		let holes = selection_path(self.selected, self.corners);

		for cutout in self.cutouts.into_iter().flatten() {
			holes.appendBezierPathWithRoundedRect_xRadius_yRadius(cutout, 18., 18.);
		}

		CGPath::new_copy_by_subtracting_path(Some(&screen), Some(&holes.CGPath()), false)
	}
}

impl SelectionView {
	pub fn new(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
		let shade = CAShapeLayer::layer();

		shade.setFillColor(Some(
			&NSColor::colorWithCalibratedWhite_alpha(0., 176. / 255.).CGColor(),
		));

		let alloc = Self::alloc(mtm).set_ivars(SelectionState {
			selection: RefCell::default(),
			shade,
			cutout: Cell::default(),
			mask: OnceCell::new(),
		});
		let view: Retained<Self> = unsafe { objc2::msg_send![super(alloc),initWithFrame:frame] };

		view.setWantsLayer(true);
		view.layer().expect("layer-backed selection").addSublayer(&view.ivars().shade);

		view
	}

	/// Keep the window hit-testable where the screen beneath the overlay is visible.
	pub fn set_hit_region(&self, enabled: bool) {
		let layer = self.layer().expect("layer-backed selection");

		if layer.backgroundColor().is_some() != enabled {
			let color =
				enabled.then(|| NSColor::colorWithCalibratedWhite_alpha(0., 1. / 255.).CGColor());

			CATransaction::begin();
			CATransaction::setDisableActions(true);

			layer.setBackgroundColor(color.as_deref());

			CATransaction::commit();
		}
	}

	/// Open the sample footprint in the live shade and hover outline only where needed.
	pub fn set_sample_cutout(&self, cutout: Option<NSRect>) {
		let state = self.ivars();
		let old = state.cutout.replace(cutout);

		if old == cutout {
			return;
		}

		let layer = self.layer().expect("layer-backed selection");

		if let Some(cutout) = cutout {
			let mask = state.mask.get_or_init(|| {
				let mask = CAShapeLayer::layer();

				mask.setFillRule(unsafe { kCAFillRuleEvenOdd });

				mask
			});
			let bounds = self.bounds();
			let path = NSBezierPath::bezierPathWithRect(bounds);

			path.appendBezierPathWithRect(cutout);
			mask.setFrame(bounds);
			mask.setPath(Some(&path.CGPath()));

			if old.is_none() {
				// The owned mask is never installed as a sublayer.
				unsafe { layer.setMask(Some(mask)) };
			}
		} else {
			unsafe { layer.setMask(None) };
		}
	}

	pub fn update(&self, next: Option<Selection>) {
		let mut state = self.ivars().selection.borrow_mut();

		if *state == next {
			return;
		}

		let shade = next.as_ref().and_then(LiveShade::of);

		if shade != state.as_ref().and_then(LiveShade::of) {
			CATransaction::begin();
			CATransaction::setDisableActions(true);

			let layer = &self.ivars().shade;

			if let Some(shade) = shade {
				let bounds = self.bounds();

				layer.setFrame(bounds);
				layer.setContentsScale(shade.scale);
				layer.setPath(shade.path(bounds).as_deref());
			} else {
				layer.setPath(None);
			}

			CATransaction::commit();
		}

		let bitmap = |s: &Selection| s.dimensions.map(|d| s.bitmap_bounds(self.bounds(), d));

		match (state.as_ref().and_then(bitmap), next.as_ref().and_then(bitmap)) {
			(Some(before), Some(after)) => self.setNeedsDisplayInRect(CGRectUnion(before, after)),
			// Entering or leaving the bitmap-backed selection changes the whole dimmed background.
			(Some(_), None) | (None, Some(_)) => self.setNeedsDisplay(true),
			(None, None) => {},
		}

		*state = next;
	}
}

pub(super) fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
	NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn selection_contains(bounds: NSRect, corners: [f64; 4], inner: NSRect) -> bool {
	if !CGRectContainsRect(bounds, inner) {
		return false;
	}

	let left = inner.origin.x - bounds.origin.x;
	let right = bounds.max().x - inner.max().x;
	let bottom = inner.origin.y - bounds.origin.y;
	let top = bounds.max().y - inner.max().y;

	[(left, top), (right, top), (right, bottom), (left, bottom)]
		.into_iter()
		.zip(corners)
		.all(|((dx, dy), r)| dx >= r || dy >= r || (r - dx).powi(2) + (r - dy).powi(2) <= r * r)
}

fn selection_path(bounds: NSRect, corners: [f64; 4]) -> Retained<NSBezierPath> {
	if corners == [0.; 4] {
		return NSBezierPath::bezierPathWithRect(bounds);
	}

	let [tl, tr, br, bl] = corners;
	let (x, y) = (bounds.origin.x, bounds.origin.y);
	let (right, top) = (bounds.max().x, bounds.max().y);
	let path = NSBezierPath::bezierPath();
	// Match AppKit's counterclockwise paths so the glass cutouts union with the selection.
	let arcs = [
		(NSPoint::new(x + tl, top), NSPoint::new(x + tl, top - tl), tl, 90.),
		(NSPoint::new(x, y + bl), NSPoint::new(x + bl, y + bl), bl, 180.),
		(NSPoint::new(right - br, y), NSPoint::new(right - br, y + br), br, 270.),
		(NSPoint::new(right, top - tr), NSPoint::new(right - tr, top - tr), tr, 0.),
	];

	path.moveToPoint(NSPoint::new(x + tl, top));

	for (tangent, center, radius, start) in arcs {
		path.lineToPoint(tangent);

		if radius > 0. {
			path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
				center,
				radius,
				start,
				start + 90.,
				false,
			);
		}
	}

	path.closePath();

	path
}

fn badge_attributes(color: &NSColor) -> Retained<NSDictionary<NSString, AnyObject>> {
	thread_local! {
		static FONT: Retained<NSFont> = NSFont::monospacedSystemFontOfSize_weight(13., unsafe { NSFontWeightMedium });
	}

	FONT.with(|font| foreground::attrs(font, color))
}

fn stroke(path: &NSBezierPath, width: f64, outline: f64, a: f64, b: f64) {
	for (line, red, green, alpha) in [(width + outline, 229., 247., a), (width, 167., 223., b)] {
		NSColor::colorWithSRGBRed_green_blue_alpha(red / 255., green / 255., 1., alpha / 255.)
			.setStroke();

		path.setLineWidth(line);
		path.stroke();
	}
}

#[cfg(test)]
mod tests {
	use std::ptr;

	use objc2_core_graphics::CGPath;
	use objc2_foundation::NSPoint;

	use crate::macos::selection::{self, LiveShade, Selection};

	#[test]
	fn full_height_badge_clears_the_inset_toolbar() {
		let screen = selection::rect(0., 0., 1_440., 900.);

		for height in [30., 60.] {
			let glass = selection::rect(550., 10., 340., height);
			let selected = Selection {
				rect: selection::rect(500., 0., 440., 900.),
				corners: [0.; 4],
				glass: Some(glass),
				loupe: None,
				handles: true,
				inward: false,
				dimensions: Some((880, 1_800)),
				scale: 2.,
			};
			let badge = selected.badge(screen, (880, 1_800));

			assert!(badge.frame.origin.y > glass.max().y);
			assert!(objc2_core_graphics::CGRectContainsRect(screen, badge.frame));
		}
	}

	#[test]
	fn a_small_selection_invalidates_its_badge_and_external_glass() {
		let display = selection::rect(0., 0., 2_560., 1_080.);
		let glass = selection::rect(238., 176., 140., 35.);
		let loupe = selection::rect(152., 87., 80., 80.);
		let dimensions = (44, 32);
		let selected = Selection {
			rect: selection::rect(211., 203., 22., 16.),
			corners: [0.; 4],
			glass: Some(glass),
			loupe: Some(loupe),
			handles: true,
			inward: false,
			dimensions: Some(dimensions),
			scale: 2.,
		};
		let bounds = selected.bitmap_bounds(display, dimensions);
		let badge = selected.badge(display, dimensions);

		assert!(!objc2_core_graphics::CGRectContainsRect(selected.rect, badge.frame));

		for region in [badge.frame, glass, loupe, selected.rect] {
			assert!(objc2_core_graphics::CGRectContainsRect(bounds, region));
		}

		assert!(
			bounds.size.width < display.size.width / 4.
				&& bounds.size.height < display.size.height / 4.
		);
	}

	#[test]
	fn live_shade_excludes_selection_and_overlapping_rounded_panels() {
		let screen = selection::rect(0., 0., 200., 160.);
		let selected = selection::rect(10., 30., 80., 65.);
		let panels = [selection::rect(25., 15., 90., 36.), selection::rect(50., 41., 100., 100.)];
		let rounded = panels.map(|r| {
			objc2_app_kit::NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 18., 18.)
		});

		for corners in [[0.; 4], [18., 0., 12., 6.]] {
			let shade = LiveShade { selected, corners, cutouts: panels.map(Some), scale: 2. }
				.path(screen)
				.unwrap();
			let outline = selection::selection_path(selected, corners);

			for y in 0..160 {
				for x in 0..200 {
					let p = NSPoint::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
					let visible =
						!outline.containsPoint(p) && !rounded.iter().any(|r| r.containsPoint(p));

					assert_eq!(
						unsafe { CGPath::contains_point(Some(&shade), ptr::null(), p, false) },
						visible,
						"at {x},{y}"
					);
				}
			}
		}
	}

	#[test]
	fn selection_includes_the_interior_but_not_the_rounded_corner() {
		let bounds = selection::rect(10., 30., 80., 65.);
		let corners = [18., 0., 12., 6.];
		let inset_box = selection::rect(11., 83., 30., 11.);
		let outline = selection::selection_path(bounds, corners);

		assert!(!outline.containsPoint(NSPoint::new(11., 94.)));
		assert!(outline.containsPoint(NSPoint::new(89., 94.)));
		assert!(outline.containsPoint(NSPoint::new(37., 94.)));
		assert!(!selection::selection_contains(bounds, corners, inset_box));
		assert!(selection::selection_contains(bounds, [0.; 4], inset_box));
	}
}
