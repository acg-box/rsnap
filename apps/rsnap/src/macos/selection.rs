//! Draw the selection between the captured desktop and the native glass.
use std::cell::RefCell;

use objc2::{
	DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained, runtime::AnyObject,
};
use objc2_app_kit::{
	NSBezierPath, NSColor, NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext,
	NSStringDrawing as _, NSView, NSWindingRule,
};
use objc2_core_graphics::CGRectContainsRect;
use objc2_core_graphics::CGRectInset;
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

use crate::macos::foreground;

objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name="RsnapSelectionView"]
	#[ivars=RefCell<Option<Selection>>]
	pub(super) struct SelectionView;
	impl SelectionView {
		#[unsafe(method(drawRect:))]
		fn draw(&self, _: NSRect) {
			if let Some(state) = self.ivars().borrow().as_ref() { state.draw(self.bounds()); }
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

		let Some((width, height)) = self.dimensions else {
			return;
		};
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

		self.draw_badge(bounds, width, height);
	}
	fn draw_badge(&self, bounds: NSRect, width: u32, height: u32) {
		let r = self.rect;
		let mut label = format!("{width}x{height}px");

		if (self.scale - 1.).abs() > 0.005 {
			label.push_str(&format!(" @{}x", self.scale));
		}

		let text = NSString::from_str(&label);
		let font = foreground::mono_font();
		let attrs = |color: &NSColor| unsafe {
			NSDictionary::<NSString, AnyObject>::from_slices(
				&[NSFontAttributeName, NSForegroundColorAttributeName],
				&[&*font, color],
			)
		};
		let white = NSColor::colorWithCalibratedWhite_alpha(1., 0.98);
		let size = unsafe { text.sizeWithAttributes(Some(&attrs(&white))) };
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
		let pos = if fits(outside) && !intersects(outside) {
			outside.origin
		} else if intersects(outside) && fits(above) && !intersects(above) {
			above.origin
		} else {
			NSPoint::new(
				(x - 8.).clamp(8., (bounds.size.width - w - 8.).max(8.)),
				(r.origin.y + 8.).clamp(8., (bounds.size.height - h - 8.).max(8.)),
			)
		};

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
					Some(&attrs(&color)),
				)
			};
		}
	}
}

impl SelectionView {
	pub fn new(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
		let alloc = Self::alloc(mtm).set_ivars(RefCell::default());

		unsafe { objc2::msg_send![super(alloc),initWithFrame:frame] }
	}
	pub fn update(&self, next: Option<Selection>) {
		let mut state = self.ivars().borrow_mut();

		if *state == next {
			return;
		}

		if let (Some(old), Some(new)) = (state.as_ref(), next.as_ref())
			&& old.dimensions.is_none()
			&& new.dimensions.is_none()
			&& old.rect == new.rect
		{
			// Behind the highlighted window the scrim is already transparent.
			for glass in [old.glass, old.loupe, new.glass, new.loupe].into_iter().flatten() {
				if !CGRectContainsRect(old.rect, glass) {
					self.setNeedsDisplayInRect(CGRectInset(glass, -1., -1.));
				}
			}
		} else {
			self.setNeedsDisplay(true);
		}

		*state = next;
	}
}

pub(super) fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
	NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn stroke(path: &NSBezierPath, width: f64, outline: f64, a: f64, b: f64) {
	for (line, red, green, alpha) in [(width + outline, 229., 247., a), (width, 167., 223., b)] {
		NSColor::colorWithSRGBRed_green_blue_alpha(red / 255., green / 255., 1., alpha / 255.)
			.setStroke();

		path.setLineWidth(line);
		path.stroke();
	}
}
