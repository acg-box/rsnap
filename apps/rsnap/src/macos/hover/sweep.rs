//! Move one light band around the window while its color changes.
use std::{cell::Cell, ptr};

use objc2::rc::Retained;
use objc2_core_foundation::{CFData, CFRetained, CFType};
use objc2_core_graphics::{
	CGAffineTransformMake, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider,
	CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSValue};
use objc2_quartz_core::{
	CABasicAnimation, CACurrentMediaTime, CAFrameRateRange, CALayer, CAMediaTiming,
	CAMediaTimingFunction, kCAMediaTimingFunctionLinear,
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
	edges: [Retained<CALayer>; 4],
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

		Some(Self { edges, strips, rates, cycle: Cell::new(None) })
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
	}

	pub fn start(&self, area: NSRect, dark: bool, scale: f64) {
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
		let perimeter = 2. * (w + h);
		let vertices = [
			NSPoint::new(x, y + h),
			NSPoint::new(x + w, y + h),
			NSPoint::new(x + w, y),
			NSPoint::new(x, y),
		];
		let animate = self.animation(perimeter, dark, scale);
		let mut offset = 0.;

		for (i, (edge, direction)) in self.edges.iter().zip(DIRECTIONS).enumerate() {
			// The horizontal strips cover the square joins without overlapping the vertical strips.
			let shift = if i % 2 == 0 { -half } else { half };
			let extent = if i % 2 == 0 { w } else { h };
			let length = extent - 2. * shift;

			edge.setPosition(advance(vertices[i], direction, shift));
			edge.setBounds(rect(0., 0., length, STROKE_WIDTH));

			animate(edge, offset + shift, length);

			offset += extent;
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
