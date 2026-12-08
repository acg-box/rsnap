//! Move one light band around the window while its color changes.
use std::array;
use std::{
	cell::{Cell, OnceCell},
	f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, SQRT_2},
	ptr,
};

use objc2::{Message as _, rc::Retained};
use objc2_app_kit::{NSBezierPath, NSColor};
use objc2_core_foundation::{CFData, CFRetained, CFType};
use objc2_core_graphics::{
	CGAffineTransformMake, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider,
	CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSValue};
use objc2_quartz_core::{
	CABasicAnimation, CACurrentMediaTime, CAFrameRateRange, CALayer, CAMediaTiming,
	CAMediaTimingFunction, CAShapeLayer, kCAMediaTimingFunctionLinear,
};

thread_local! {
	static STRIPS: Option<[CFRetained<CGImage>; 2]> = Some([
		color_strip([[9, 43, 144], [71, 10, 143], [154, 38, 8]])?,
		color_strip([[94, 200, 255], [165, 103, 255], [255, 150, 60]])?,
	]);
}

const SPEED_POINTS_PER_SECOND: f64 = 900.;
const STROKE_WIDTH: f64 = 2.5;
const DISTANCE_SAMPLES: usize = 384;
const HUE_SAMPLES: usize = 48;
const REPEATED_PERIODS: usize = 3;
const BAND_RADIUS: f32 = 0.053;
// Local x points clockwise on every side. Integer rotations keep the clips axis-aligned.
const DIRECTIONS: [(f64, f64); 4] = [(1., 0.), (0., -1.), (-1., 0.), (0., 1.)];

pub(super) struct Sweep {
	parent: Retained<CALayer>,
	edges: [Retained<CALayer>; 4],
	corners: OnceCell<[Corner; 4]>,
	strips: [CFRetained<CGImage>; 2],
	rates: Option<CAFrameRateRange>,
	cycle: Cell<Option<(f64, f64)>>,
}
impl Sweep {
	pub fn new(parent: &CALayer, rates: Option<CAFrameRateRange>) -> Option<Self> {
		let strips = STRIPS.with(Clone::clone)?;
		let edges = DIRECTIONS.map(|(dx, dy)| {
			let layer = strip_layer(parent);

			layer.setAffineTransform(CGAffineTransformMake(dx, dy, -dy, dx, 0., 0.));

			layer
		});

		Some(Self {
			parent: parent.retain(),
			edges,
			corners: OnceCell::new(),
			strips,
			rates,
			cycle: Cell::new(None),
		})
	}
	pub fn stop(&self) {
		self.cycle.set(None);
		self.hide_layers();
	}
	fn hide_layers(&self) {
		for edge in &self.edges {
			edge.setHidden(true);
			edge.removeAllAnimations();
		}

		if let Some(corners) = self.corners.get() {
			for corner in corners {
				corner.container.setHidden(true);
				corner.strip.removeAllAnimations();
			}
		}
	}
	pub fn start(&self, area: NSRect, dark: bool, scale: f64, corners: [f64; 4]) {
		let x = area.origin.x;
		let y = area.origin.y;
		let w = area.size.width;
		let h = area.size.height;

		if w <= STROKE_WIDTH || h <= STROKE_WIDTH {
			self.stop();

			return;
		}

		self.hide_layers();

		let half = STROKE_WIDTH / 2.;
		let radii = corners.map(|r| if r > half { r.min(w.min(h) / 2.) } else { 0. });
		let perimeter = 2. * (w + h) - radii.iter().sum::<f64>() * (2. - FRAC_PI_2);
		let vertices = [
			NSPoint::new(x, y + h),
			NSPoint::new(x + w, y + h),
			NSPoint::new(x + w, y),
			NSPoint::new(x, y),
		];
		let animate = self.animation(perimeter, dark, scale);
		let mut offset = 0.;

		for (i, (edge, direction)) in self.edges.iter().zip(DIRECTIONS).enumerate() {
			let next = (i + 1) % 4;
			let shift = if i % 2 == 0 { -half } else { half };
			// A horizontal strip owns a square corner. Rounded corners have their own mask.
			let start = if radii[i] == 0. { shift } else { radii[i] };
			let end = if radii[next] == 0. { shift } else { radii[next] };
			let extent = if i % 2 == 0 { w } else { h };
			let length = extent - start - end;

			if length > 0. {
				edge.setPosition(advance(vertices[i], direction, start));
				edge.setBounds(rect(0., 0., length, STROKE_WIDTH));

				animate(edge, offset + start - radii[i], length);
			}

			offset += extent - radii[i] - radii[next];

			let radius = radii[next];

			if radius > 0. {
				let corners =
					self.corners.get_or_init(|| array::from_fn(|_| Corner::new(&self.parent)));
				let corner = &corners[next];
				let arc = FRAC_PI_2 * radius;
				let overscan = corner.place(vertices[next], i, radius, scale);

				animate(&corner.strip, offset - overscan, arc + 2. * overscan);

				corner.container.setHidden(false);

				offset += arc;
			}
		}
	}
	fn animation(&self, perimeter: f64, dark: bool, scale: f64) -> impl Fn(&CALayer, f64, f64) {
		let lap_seconds = perimeter / SPEED_POINTS_PER_SECOND;
		let image: &CFType = &self.strips[usize::from(dark)];
		let timing =
			CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionLinear });
		let key = objc2_foundation::ns_string!("contentsRect");
		let now = CACurrentMediaTime();
		let texture_length = REPEATED_PERIODS as f64 * perimeter;
		let phase = self
			.cycle
			.get()
			.map_or(0., |(begin, duration)| ((now - begin) / duration).rem_euclid(1.));
		let begin = now - phase * lap_seconds;

		self.cycle.set(Some((begin, lap_seconds)));

		move |layer, offset, length| {
			// X controls position. Y changes hue twice per lap and joins at the same color.
			let sample = |shift, hue_phase| {
				NSRect::new(
					NSPoint::new(
						(offset + shift) / texture_length,
						hue_phase / REPEATED_PERIODS as f64,
					),
					NSSize::new(
						length / texture_length,
						1. / (HUE_SAMPLES * REPEATED_PERIODS) as f64,
					),
				)
			};
			let from = sample(1.5 * perimeter, 0.5);
			let to = sample(0.5 * perimeter, 2.5);

			layer.setContentsScale(scale);
			layer.setContentsRect(sample((1.5 - phase) * perimeter, 0.5 + 2. * phase));
			unsafe { layer.setContents(Some(image.as_ref())) };

			let animation = CABasicAnimation::animationWithKeyPath(Some(key));

			unsafe {
				animation.setFromValue(Some(&NSValue::new(from)));
				animation.setToValue(Some(&NSValue::new(to)));
				animation.setTimingFunction(Some(&timing));
			}
			animation.setBeginTime(layer.convertTime_fromLayer(begin, None));
			animation.setDuration(lap_seconds);
			animation.setRepeatCount(f32::INFINITY);

			if let Some(rates) = self.rates {
				animation.setPreferredFrameRateRange(rates);
			}

			layer.addAnimation_forKey(&animation, Some(key));
			layer.setHidden(false);
		}
	}
}

struct Corner {
	container: Retained<CALayer>,
	mask: Retained<CAShapeLayer>,
	strip: Retained<CALayer>,
}
impl Corner {
	fn new(parent: &CALayer) -> Self {
		let container = CALayer::layer();
		let mask = CAShapeLayer::layer();
		let strip = strip_layer(&container);

		mask.setFillColor(None);
		mask.setStrokeColor(Some(&NSColor::whiteColor().CGColor()));
		mask.setLineWidth(STROKE_WIDTH);
		unsafe { container.setMask(Some(&mask)) };
		container.setHidden(true);
		parent.addSublayer(&container);

		Self { container, mask, strip }
	}
	fn place(&self, vertex: NSPoint, incoming: usize, radius: f64, scale: f64) -> f64 {
		let from = DIRECTIONS[incoming];
		let to = DIRECTIONS[(incoming + 1) % 4];
		let center = advance(advance(vertex, from, -radius), to, radius);
		let half = STROKE_WIDTH / 2.;
		let x = vertex.x.min(center.x) - half;
		let y = vertex.y.min(center.y) - half;
		let extent = radius + STROKE_WIDTH;
		let center = NSPoint::new(center.x - x, center.y - y);
		let vertex = NSPoint::new(vertex.x - x, vertex.y - y);
		let start_angle = 90. - 90. * incoming as f64;
		let path = NSBezierPath::bezierPath();

		path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
			center,
			radius,
			start_angle,
			start_angle - 90.,
			true,
		);
		self.container.setFrame(rect(x, y, extent, extent));
		self.mask.setFrame(rect(0., 0., extent, extent));
		self.mask.setContentsScale(scale);
		self.mask.setPath(Some(&path.CGPath()));

		// Only this small quarter-ring has a mask. Project its arc onto its chord
		// and give the texture exactly one arc length between the two joins.
		let dx = (from.0 + to.0) * FRAC_1_SQRT_2;
		let dy = (from.1 + to.1) * FRAC_1_SQRT_2;
		let start = advance(advance(vertex, from, -radius), (dx, dy), -half);

		self.strip.setPosition(start);
		self.strip.setAffineTransform(CGAffineTransformMake(dx, dy, -dy, dx, 0., 0.));
		self.strip.setBounds(rect(
			0.,
			0.,
			radius * SQRT_2 + STROKE_WIDTH,
			2. * radius * (1. - FRAC_1_SQRT_2) + STROKE_WIDTH,
		));

		half * FRAC_PI_2 / SQRT_2
	}
}

fn strip_layer(parent: &CALayer) -> Retained<CALayer> {
	let layer = CALayer::layer();

	layer.setAnchorPoint(NSPoint::new(0., 0.5));
	layer.setHidden(true);
	parent.addSublayer(&layer);

	layer
}

fn advance(point: NSPoint, (dx, dy): (f64, f64), amount: f64) -> NSPoint {
	NSPoint::new(point.x + dx * amount, point.y + dy * amount)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
	NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn color_strip(palette: [[u8; 3]; 3]) -> Option<CFRetained<CGImage>> {
	let width = DISTANCE_SAMPLES * REPEATED_PERIODS;
	let height = HUE_SAMPLES * REPEATED_PERIODS;
	let mut tile = Vec::with_capacity(width * HUE_SAMPLES * 4);

	for row in 0..HUE_SAMPLES {
		let hue = (row as f32 + 0.5) / HUE_SAMPLES as f32;
		let mut period = [0_u8; DISTANCE_SAMPLES * 4];

		for (i, pixel) in period.as_chunks_mut::<4>().0.iter_mut().enumerate() {
			let phase = (i as f32 + 0.5) / DISTANCE_SAMPLES as f32;
			let distance = (phase + 0.5).rem_euclid(1.) - 0.5;
			let opacity = (1. - (distance / BAND_RADIUS).powi(4)).max(0.).powi(2) * 0.98;

			if opacity == 0. {
				continue;
			}

			let color = (hue + distance * 2.75).rem_euclid(1.) * palette.len() as f32;
			let index = color as usize % palette.len();
			let blend = color.fract();

			for (channel, sample) in pixel[..3].iter_mut().enumerate() {
				let from = f32::from(palette[index][channel]);
				let to = f32::from(palette[(index + 1) % palette.len()][channel]);

				*sample = ((from + (to - from) * blend) * opacity).round() as u8;
			}

			pixel[3] = (opacity * 255.).round() as u8;
		}
		for _ in 0..REPEATED_PERIODS {
			tile.extend_from_slice(&period);
		}
	}

	let provider =
		CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&tile.repeat(REPEATED_PERIODS))))?;
	let color_space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;

	// The provider owns packed premultiplied RGBA, repeated along both animation axes.
	unsafe {
		CGImage::new(
			width,
			height,
			8,
			32,
			width * 4,
			Some(&color_space),
			CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0),
			Some(&provider),
			ptr::null(),
			true,
			CGColorRenderingIntent::RenderingIntentDefault,
		)
	}
}
