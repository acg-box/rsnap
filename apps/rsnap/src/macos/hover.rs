//! Window hover uses a rotating conic stroke. Core Animation runs the
//! rotation without redrawing the screen-sized capture view.
use std::{cell::Cell, f64::consts::TAU};

use objc2::{rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSBezierPath, NSColor, NSView};
use objc2_core_foundation::CFType;
use objc2_foundation::{NSArray, NSNumber, NSPoint, NSRect, NSString};
use objc2_quartz_core::{
	CABasicAnimation, CAFrameRateRange, CAGradientLayer, CALayer, CAMediaTiming,
	CAMediaTimingFunction, CAShapeLayer, CATransaction, kCAGradientLayerConic,
	kCAMediaTimingFunctionLinear,
};

use crate::macos::selection;

pub(super) struct Hover {
	refresh_hz: f32,
	root: Retained<CALayer>,
	passes: [Pass; 2],
	corners: Retained<CAShapeLayer>,
	current: Cell<Option<(NSRect, bool, f64)>>,
}
impl Hover {
	pub fn new(view: &NSView) -> Option<Self> {
		view.setWantsLayer(true);

		let root = CALayer::layer();
		let passes = [Pass::new(&root), Pass::new(&root)];
		let corners = CAShapeLayer::layer();

		corners.setFillColor(None);
		root.addSublayer(&corners);
		root.setHidden(true);
		view.layer()?.addSublayer(&root);

		let refresh_hz = view
			.window()
			.and_then(|w| w.screen())
			.map_or(0., |s| s.maximumFramesPerSecond() as f32);

		Some(Self { root, passes, corners, current: Cell::new(None), refresh_hz })
	}
	pub fn update(&self, area: Option<NSRect>, dark: bool, scale: f64) {
		let next = area.map(|r| (r, dark, scale));

		if self.current.replace(next) == next {
			return;
		}

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		self.root.setHidden(area.is_none());

		if let Some(r) = area {
			self.show(r, dark, scale);
		} else {
			self.passes[1].gradient.removeAllAnimations();
		}

		CATransaction::commit();
	}
	fn show(&self, r: NSRect, dark: bool, scale: f64) {
		let palette = if dark {
			[0x70d7fffau32, 0xb09afff0, 0x6ef5d7e6, 0x4196fff5]
		} else {
			[0x004cc4ff, 0x532cc2fa, 0x007162fa, 0xc45200f5]
		};
		let w = r.size.width + 2.;
		let h = r.size.height + 2.;
		let diameter = w.hypot(h).ceil() + 8.;
		let stroke = NSBezierPath::bezierPathWithRect(selection::rect(0., 0., w, h)).CGPath();
		let origin = selection::rect(r.origin.x - 1., r.origin.y - 1., w, h);

		self.root.setFrame(origin);

		for (i, pass) in self.passes.iter().enumerate() {
			let colors = palette
				.into_iter()
				.chain([palette[0]])
				.map(|v| {
					let [r, g, b, a] = v.to_be_bytes().map(|v| f64::from(v) / 255.);

					NSColor::colorWithCalibratedRed_green_blue_alpha(
						r,
						g,
						b,
						a * if i == 0 { 0.24 } else { 1. },
					)
					.CGColor()
				})
				.collect::<Vec<_>>();
			let refs = colors
				.iter()
				.map(|c| {
					let cf: &CFType = c.as_ref();
					let obj: &AnyObject = cf.as_ref();

					obj
				})
				.collect::<Vec<_>>();

			pass.container.setFrame(selection::rect(0., 0., w, h));
			pass.container.setOpacity(if i == 0 { if dark { 0.30 } else { 0.34 } } else { 1. });
			pass.gradient.setFrame(selection::rect(
				(w - diameter) / 2.,
				(h - diameter) / 2.,
				diameter,
				diameter,
			));
			unsafe { pass.gradient.setColors(Some(&NSArray::from_slice(&refs))) };
			pass.mask.setFrame(selection::rect(0., 0., w, h));
			pass.mask.setContentsScale(scale);
			pass.mask.setLineWidth(match (i, dark) {
				(0, true) => 5.,
				(0, false) => 5.25,
				(_, true) => 1.8,
				_ => 1.9,
			});
			pass.mask.setPath(Some(&stroke));
		}

		let corners = NSBezierPath::bezierPath();

		for (x, dx) in [(0., 1.), (w, -1.)] {
			for (y, dy) in [(0., 1.), (h, -1.)] {
				corners.moveToPoint(NSPoint::new(x - 3. * dx, y));
				corners.lineToPoint(NSPoint::new(x + 4.2 * dx, y));
				corners.moveToPoint(NSPoint::new(x, y - 3. * dy));
				corners.lineToPoint(NSPoint::new(x, y + 4.2 * dy));
			}
		}

		let [red, green, blue, _] = palette[0].to_be_bytes().map(|v| f64::from(v) / 255.);

		self.corners.setStrokeColor(Some(
			&NSColor::colorWithCalibratedRed_green_blue_alpha(
				red,
				green,
				blue,
				if dark { 0.76 } else { 0.65 },
			)
			.CGColor(),
		));
		self.corners.setLineWidth(if dark { 1.8 } else { 1.9 });
		self.corners.setContentsScale(scale);
		self.corners.setPath(Some(&corners.CGPath()));

		let key = NSString::from_str("transform.rotation.z");
		let gradient = &self.passes[1].gradient;

		if unsafe { gradient.animationForKey(&key) }.is_none() {
			let animation = CABasicAnimation::animationWithKeyPath(Some(&key));

			unsafe {
				animation.setFromValue(Some(&NSNumber::new_f64(0.)));
				animation.setToValue(Some(&NSNumber::new_f64(TAU)));
				animation.setTimingFunction(Some(&CAMediaTimingFunction::functionWithName(
					kCAMediaTimingFunctionLinear,
				)));
			}

			if self.refresh_hz > 0. {
				let hz = self.refresh_hz;

				animation.setPreferredFrameRateRange(CAFrameRateRange::new(hz, hz, hz));
			}

			animation.setDuration(2.45);
			animation.setRepeatCount(f32::INFINITY);
			gradient.addAnimation_forKey(&animation, Some(&key));
		}
	}
}

struct Pass {
	gradient: Retained<CAGradientLayer>,
	mask: Retained<CAShapeLayer>,
	container: Retained<CALayer>,
}
impl Pass {
	fn new(parent: &CALayer) -> Self {
		let gradient = CAGradientLayer::layer();
		let mask = CAShapeLayer::layer();
		let container = CALayer::layer();

		gradient.setType(unsafe { kCAGradientLayerConic });
		gradient.setStartPoint(NSPoint::new(0.5, 0.5));
		gradient.setEndPoint(NSPoint::new(1., 0.5));
		mask.setFillColor(None);
		mask.setStrokeColor(Some(&NSColor::whiteColor().CGColor()));
		unsafe { container.setMask(Some(&mask)) };
		container.addSublayer(&gradient);
		parent.addSublayer(&container);

		Self { gradient, mask, container }
	}
}
