//! Draw the selection between the captured desktop and the native glass.
use std::cell::RefCell;

use objc2::{
	DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained, runtime::AnyObject,
};
use objc2_app_kit::{
	NSBezierPath, NSColor, NSFont, NSFontWeightMedium, NSStringDrawing as _, NSView,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGPath, CGRectContainsRect, CGRectInset};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::{CAShapeLayer, CATransaction};

use crate::macos::foreground;

objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name = "RsnapSelectionView"]
	#[ivars=SelectionState]
	pub(super) struct SelectionView;
);

objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name="RsnapSelectionBadge"]
	#[ivars=RefCell<Option<Retained<NSString>>>]
	struct BadgeView;
	impl BadgeView {
		#[unsafe(method(drawRect:))]
		fn draw(&self, _: NSRect) {
			if let Some(text) = self.ivars().borrow().as_ref() {
				draw_badge(text);
			}
		}
	}
);

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
	pub rect: NSRect,
	pub glass: Option<NSRect>,
	pub loupe: Option<NSRect>,
	pub handles: bool,
	pub inward: bool,
	pub dimensions: Option<(u32, u32)>,
	pub scale: f64,
}
impl Selection {
	fn border(&self) -> Retained<CGPath> {
		let r = self.rect;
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

		path.CGPath()
	}

	fn handle_path(&self) -> Retained<CGPath> {
		let r = self.rect;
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

		handles.CGPath()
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
}

pub(super) struct SelectionState {
	selection: RefCell<Option<Selection>>,
	shade: Retained<CAShapeLayer>,
	border: Stroke,
	handles: Stroke,
	badge: Retained<BadgeView>,
}

struct Badge {
	text: Retained<NSString>,
	frame: NSRect,
}

#[derive(Clone, Copy, PartialEq)]
struct LiveShade {
	selected: NSRect,
	cutouts: [Option<NSRect>; 2],
	scale: f64,
}
impl LiveShade {
	fn of(selection: &Selection) -> Self {
		Self {
			selected: selection.rect,
			cutouts: [selection.glass, selection.loupe]
				.map(|r| r.filter(|r| !CGRectContainsRect(selection.rect, *r))),
			scale: selection.scale,
		}
	}

	fn path(self, bounds: NSRect) -> Option<CFRetained<CGPath>> {
		let screen = NSBezierPath::bezierPathWithRect(bounds).CGPath();
		let holes = NSBezierPath::bezierPathWithRect(self.selected);

		for cutout in self.cutouts.into_iter().flatten() {
			holes.appendBezierPathWithRoundedRect_xRadius_yRadius(cutout, 18., 18.);
		}

		CGPath::new_copy_by_subtracting_path(Some(&screen), Some(&holes.CGPath()), false)
	}
}

struct Stroke([Retained<CAShapeLayer>; 2]);
impl Stroke {
	fn new(width: f64, outline: f64, a: f64, b: f64) -> Self {
		Self([(width + outline, 229., 247., a), (width, 167., 223., b)].map(
			|(line, red, green, alpha)| {
				let layer = CAShapeLayer::layer();
				let color = NSColor::colorWithSRGBRed_green_blue_alpha(
					red / 255.,
					green / 255.,
					1.,
					alpha / 255.,
				);

				layer.setFillColor(None);
				layer.setStrokeColor(Some(&color.CGColor()));
				layer.setLineWidth(line);

				layer
			},
		))
	}

	fn update(&self, bounds: NSRect, scale: f64, path: Option<&CGPath>) {
		for layer in &self.0 {
			if path.is_some() {
				layer.setFrame(bounds);
				layer.setContentsScale(scale);
			}

			layer.setPath(path);
		}
	}
}

impl BadgeView {
	fn update(&self, badge: Option<Badge>) {
		let Some(badge) = badge else {
			self.setHidden(true);

			return;
		};

		// Keep the antialiased one-point outline inside the small backing store.
		self.setFrame(CGRectInset(badge.frame, -2., -2.));

		if self.ivars().borrow().as_deref() != Some(&badge.text) {
			*self.ivars().borrow_mut() = Some(badge.text);

			self.setNeedsDisplay(true);
		}

		self.setHidden(false);
	}
}

impl SelectionView {
	pub fn new(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
		let shade = CAShapeLayer::layer();

		shade.setFillColor(Some(
			&NSColor::colorWithCalibratedWhite_alpha(0., 176. / 255.).CGColor(),
		));

		let alloc = BadgeView::alloc(mtm).set_ivars(RefCell::default());
		let badge: Retained<BadgeView> =
			unsafe { objc2::msg_send![super(alloc),initWithFrame:NSRect::ZERO] };

		badge.setHidden(true);

		let alloc = Self::alloc(mtm).set_ivars(SelectionState {
			selection: RefCell::default(),
			shade,
			border: Stroke::new(1.55, 0.75, 116., 248.),
			handles: Stroke::new(1.3, 0.8, 124., 246.),
			badge,
		});
		let view: Retained<Self> = unsafe { objc2::msg_send![super(alloc),initWithFrame:frame] };

		view.setWantsLayer(true);

		let state = view.ivars();
		let parent = view.layer().expect("layer-backed selection");

		parent.addSublayer(&state.shade);

		for layer in state.border.0.iter().chain(&state.handles.0) {
			parent.addSublayer(layer);
		}

		view.addSubview(&state.badge);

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

	pub fn update(&self, next: Option<Selection>) {
		let mut state = self.ivars().selection.borrow_mut();

		if *state == next {
			return;
		}

		let layers = self.ivars();
		let shade = next.as_ref().map(LiveShade::of);
		let previous = state.as_ref();
		let bounds = self.bounds();

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		if shade != previous.map(LiveShade::of) {
			if let Some(shade) = shade {
				layers.shade.setFrame(bounds);
				layers.shade.setContentsScale(shade.scale);
				layers.shade.setPath(shade.path(bounds).as_deref());
			} else {
				layers.shade.setPath(None);
			}
		}

		// Keep the transparent interior out of AppKit's bitmap invalidation during drags.
		if let Some((s, d)) = next.as_ref().and_then(|s| Some((s, s.dimensions?))) {
			// Scrolling changes the output size without moving the selection.
			if previous.is_none_or(|p| {
				p.dimensions.is_none()
					|| p.rect != s.rect
					|| p.scale != s.scale
					|| p.handles != s.handles
					|| p.inward != s.inward
			}) {
				layers.border.update(bounds, s.scale, Some(&s.border()));
				layers.handles.update(
					bounds,
					s.scale,
					s.handles.then(|| s.handle_path()).as_deref(),
				);
			}

			layers.badge.update(Some(s.badge(bounds, d)));
		} else if previous.is_some_and(|s| s.dimensions.is_some()) {
			layers.border.update(bounds, 1., None);
			layers.handles.update(bounds, 1., None);
			layers.badge.update(None);
		}

		CATransaction::commit();

		*state = next;
	}
}

pub(super) fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
	NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn draw_badge(text: &NSString) {
	let pos = NSPoint::new(2., 2.);

	for (dx, dy, v, a) in [
		(0., -1., 0., 0.6),
		(-1., 0., 0., 0.75),
		(1., 0., 0., 0.75),
		(0., 1., 0., 0.75),
		(0., 0., 1., 0.98),
	] {
		let color = NSColor::colorWithCalibratedWhite_alpha(v, a);

		unsafe {
			text.drawAtPoint_withAttributes(
				NSPoint::new(pos.x + dx, pos.y + dy),
				Some(&badge_attributes(&color)),
			)
		};
	}
}

fn badge_attributes(color: &NSColor) -> Retained<NSDictionary<NSString, AnyObject>> {
	thread_local! {
		static FONT: Retained<NSFont> = NSFont::monospacedSystemFontOfSize_weight(13., unsafe { NSFontWeightMedium });
	}

	FONT.with(|font| foreground::attrs(font, color))
}

#[cfg(test)]
mod tests {
	use std::ptr;

	use objc2_core_graphics::{CGPath, CGRectContainsPoint};
	use objc2_foundation::NSPoint;

	use crate::macos::selection::{self, LiveShade, Selection};

	#[test]
	fn full_height_badge_clears_the_inset_toolbar() {
		let screen = selection::rect(0., 0., 1_440., 900.);

		for height in [30., f64::from(crate::macos::overlay::chrome::EXPANDED_HEIGHT)] {
			let glass = selection::rect(550., 10., 340., height);
			let selected = Selection {
				rect: selection::rect(500., 0., 440., 900.),
				glass: Some(glass),
				loupe: None,
				handles: true,
				inward: false,
				dimensions: Some((880, 1_800)),
				scale: 2.,
			};
			let badge = selected.badge(screen, (880, 1_800));

			assert_eq!(badge.text.to_string(), "880x1800px @2x");
			assert!(badge.frame.origin.y > glass.max().y);
			assert!(objc2_core_graphics::CGRectContainsRect(screen, badge.frame));
		}
	}

	#[test]
	fn dragging_and_editing_keep_overlapping_panel_cutouts() {
		let glass = selection::rect(238., 176., 140., 35.);
		let loupe = selection::rect(152., 87., 80., 80.);

		for handles in [false, true] {
			let selected = Selection {
				rect: selection::rect(211., 203., 22., 16.),
				glass: Some(glass),
				loupe: Some(loupe),
				handles,
				inward: false,
				dimensions: Some((44, 32)),
				scale: 2.,
			};

			assert_eq!(LiveShade::of(&selected).cutouts, [Some(glass), Some(loupe)]);
		}
	}

	#[test]
	fn live_shade_excludes_the_rectangle_and_overlapping_rounded_panels() {
		let screen = selection::rect(0., 0., 200., 160.);
		let selected = selection::rect(10., 30., 80., 65.);
		let panels = [selection::rect(25., 15., 90., 36.), selection::rect(50., 41., 100., 100.)];
		let rounded = panels.map(|r| {
			objc2_app_kit::NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 18., 18.)
		});

		for (cutouts, rounded) in [([None; 2], &rounded[..0]), (panels.map(Some), &rounded[..])] {
			let shade = LiveShade { selected, cutouts, scale: 2. }.path(screen).unwrap();

			for y in 0..160 {
				for x in 0..200 {
					let p = NSPoint::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
					let visible = !CGRectContainsPoint(selected, p)
						&& !rounded.iter().any(|r| r.containsPoint(p));

					assert_eq!(
						unsafe { CGPath::contains_point(Some(&shade), ptr::null(), p, false) },
						visible,
						"at {x},{y}"
					);
				}
			}
		}
	}
}
