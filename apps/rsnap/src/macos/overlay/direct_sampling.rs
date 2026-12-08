//! Bind a clean pixel footprint to the native pose visible in a captured frame.
use std::cell::RefCell;
use std::ptr;

use image::RgbaImage;
use objc2::rc::Retained;
use objc2_core_foundation::{CFData, CFRetained, CFType};
use objc2_core_graphics::{
	CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
	kCGColorSpaceSRGB,
};
use objc2_foundation::NSRect;
use objc2_quartz_core::{CALayer, kCAFilterNearest};

use crate::macos::material::{self, Frame, Material};
use crate::macos::overlay::chrome::Loupe;
use crate::macos::overlay::direct_proof::{
	DirectProof, HollowRing, WITNESS_HEIGHT, WITNESS_PALETTE, WITNESS_WIDTH, Witness,
};
use crate::macos::stream::LiveFeed;
use rsnap_capture_core::{DisplayPointRect, GlobalRect, MonitorRect, RectPoints, Rgb};

type Sample = (Option<Rgb>, Option<RgbaImage>);

// The glass host clips its live material to this same padded footprint.
pub(in crate::macos) const PANEL_GUARD: f32 = 16.;

// The native hover outline can extend beyond the selected window's border.
const HOVER_GUARD: f32 = 8.;

pub(super) struct DirectSampling {
	monitor: MonitorRect,
	display: RectPoints,
	state: RefCell<State>,
	color_space: CFRetained<CGColorSpace>,
	#[cfg(feature = "hud-bench")]
	verify: bool,
}
impl DirectSampling {
	pub(super) fn new(monitor: MonitorRect) -> Option<Self> {
		let scale = monitor.scale_factor();
		let display = RectPoints::new(0, 0, monitor.width, monitor.height).scaled(scale);

		Some(Self {
			monitor,
			display,
			state: RefCell::new(State {
				proof: DirectProof::new(display.width, display.height),
				stamp: None,
			}),
			color_space: CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?,
			#[cfg(feature = "hud-bench")]
			verify: std::env::var_os("RSNAP_DIRECT_VERIFY").is_some(),
		})
	}

	pub(super) fn update(
		&self,
		mat: &Material,
		pointer: (f32, f32),
		panels: [Option<Frame>; 2],
		highlight: Option<GlobalRect>,
		corners: [f64; 4],
	) {
		let Some(center) = self.center(pointer) else {
			self.hide(mat);

			return;
		};
		let hole = self.around(center, 4);
		let interior = self.interior(mat, highlight, corners, hole);
		let aperture =
			(!interior.is_some_and(|clear| contains(clear, hole))).then(|| self.around(center, 5));

		mat.selection.set_sample_cutout(aperture.map(|r| mat.local(self.points(r))));

		let blocked = match panels {
			[Some(a), Some(b)] => Some(union(a, b)),
			[a, b] => a.or(b),
		}
		.and_then(|frame| self.pixels(inset(frame, -PANEL_GUARD)));
		let (outer, _, _) =
			material::sampling_halo_rings(f64::from(self.monitor.scale_factor()))[2];
		let radius = (outer * f64::from(self.monitor.scale_factor())).ceil() as u32 + 2;
		let ring = HollowRing { bounds: self.around(center, radius), center: hole };
		let Some(origin) = self.stamp_origin(center) else {
			self.hide(mat);

			return;
		};
		let mut state = self.state.borrow_mut();
		let witness =
			state.proof.record(origin, [interior, aperture.map(|_| hole)], blocked, Some(ring));

		if let Some(witness) = witness
			&& let Some(parent) = mat.selection.layer()
		{
			let stamp = state.stamp.get_or_insert_with(|| Stamp::new(&parent));
			let rect = RectPoints::new(origin.0, origin.1, WITNESS_WIDTH, WITNESS_HEIGHT);

			if stamp.paint(witness, mat.local(self.points(rect)), &self.color_space) {
				return;
			}
		}

		drop(state);

		self.hide(mat);
	}

	pub(super) fn hide(&self, mat: &Material) {
		mat.selection.set_sample_cutout(None);

		let mut state = self.state.borrow_mut();

		state.proof.clear();

		if let Some(stamp) = &mut state.stamp
			&& stamp.shown.take().is_some()
		{
			stamp.layer.setHidden(true);
		}
	}

	pub(super) fn sample(&self, feed: &LiveFeed, pointer: (f32, f32), loupe: bool) -> Sample {
		let Some(center) = self.center(pointer) else { return (None, None) };
		let bounds =
			DisplayPointRect::new(0., 0., self.display.width.into(), self.display.height.into());
		let x = f64::from(center.0) + 0.5;
		let y = bounds.height - f64::from(center.1) - 0.5;
		let side = if loupe { Loupe::CELLS } else { 1 };
		let state = self.state.borrow();

		feed.direct_frame(|pixels, _tick| {
			if !state.proof.permits(pixels, center, side) {
				return None;
			}

			let (_, _, rgb) = pixels.sample_at(bounds, x, y)?;
			let patch = if loupe {
				Some(rsnap_capture_core::loupe_patch_rgba_from_bgra_frame(
					pixels, bounds, x, y, side,
				)?)
			} else {
				None
			};

			#[cfg(feature = "hud-bench")]
			if self.verify
				&& let Some(patch) = &patch
			{
				let hash = patch.as_raw().iter().fold(0xcbf29ce484222325_u64, |hash, byte| {
					(hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
				});

				eprintln!(
					"rsnap_direct_sample x={} y={} frame={_tick} fnv={hash:016x}",
					center.0, center.1
				);
			}

			Some((Some(rgb), patch))
		})
		.unwrap_or_default()
	}

	fn center(&self, (x, y): (f32, f32)) -> Option<(u32, u32)> {
		if !x.is_finite() || !y.is_finite() || self.display.is_empty() {
			return None;
		}

		let scale = f64::from(self.monitor.scale_factor());

		Some((
			((f64::from(x) * scale).floor() as u32).min(self.display.width - 1),
			((f64::from(y) * scale).floor() as u32).min(self.display.height - 1),
		))
	}

	fn interior(
		&self,
		mat: &Material,
		highlight: Option<GlobalRect>,
		corners: [f64; 4],
		hole: RectPoints,
	) -> Option<RectPoints> {
		if !mat.liquid {
			// Classic Glass uses a faint screen-wide hit region.
			return None;
		}

		let Some(window) = highlight else { return Some(self.display) };

		self.window_interior(window, corners, hole)
	}

	fn window_interior(
		&self,
		window: GlobalRect,
		corners: [f64; 4],
		hole: RectPoints,
	) -> Option<RectPoints> {
		let (x, y, w, h) = (
			(window.x - self.monitor.origin.x) as f32,
			(window.y - self.monitor.origin.y) as f32,
			window.width as f32,
			window.height as f32,
		);
		let corner = corners.into_iter().fold(0., f64::max) as f32;

		if corner <= HOVER_GUARD {
			return self.pixels(inset((x, y, w, h), HOVER_GUARD));
		}

		// Either straight central strip is clear. Use the small sampling aperture near a corner.
		[(HOVER_GUARD, corner), (corner, HOVER_GUARD)].into_iter().find_map(|(dx, dy)| {
			self.pixels((x + dx, y + dy, w - 2. * dx, h - 2. * dy))
				.filter(|safe| contains(*safe, hole))
		})
	}

	fn around(&self, (x, y): (u32, u32), radius: u32) -> RectPoints {
		let left = x.saturating_sub(radius);
		let top = y.saturating_sub(radius);
		let right = (x + radius + 1).min(self.display.width);
		let bottom = (y + radius + 1).min(self.display.height);

		RectPoints::new(left, top, right - left, bottom - top)
	}

	fn stamp_origin(&self, (x, y): (u32, u32)) -> Option<(u32, u32)> {
		let left =
			x.saturating_sub(WITNESS_WIDTH / 2).min(self.display.width.checked_sub(WITNESS_WIDTH)?);
		let last = self.display.height.checked_sub(WITNESS_HEIGHT)?;
		let below = y.saturating_add(13);
		let top = if below <= last { below } else { y.checked_sub(12 + WITNESS_HEIGHT)? };

		Some((left, top))
	}

	fn points(&self, rect: RectPoints) -> Frame {
		let scale = self.monitor.scale_factor();

		(
			rect.x as f32 / scale,
			rect.y as f32 / scale,
			rect.width as f32 / scale,
			rect.height as f32 / scale,
		)
	}

	fn pixels(&self, (x, y, w, h): Frame) -> Option<RectPoints> {
		let scale = f64::from(self.monitor.scale_factor());
		let left = ((f64::from(x) * scale).floor() as u32).min(self.display.width);
		let top = ((f64::from(y) * scale).floor() as u32).min(self.display.height);
		let right = ((f64::from(x + w) * scale).ceil() as u32).min(self.display.width);
		let bottom = ((f64::from(y + h) * scale).ceil() as u32).min(self.display.height);
		let rect = RectPoints::new(left, top, right.checked_sub(left)?, bottom.checked_sub(top)?);

		(!rect.is_empty()).then_some(rect)
	}
}

struct State {
	proof: DirectProof,
	stamp: Option<Stamp>,
}

struct Stamp {
	layer: Retained<CALayer>,
	shown: Option<Witness>,
}
impl Stamp {
	fn new(parent: &CALayer) -> Self {
		let layer = CALayer::layer();

		layer.setHidden(true);
		layer.setZPosition(2.);
		layer.setMagnificationFilter(unsafe { kCAFilterNearest });
		layer.setMinificationFilter(unsafe { kCAFilterNearest });
		parent.addSublayer(&layer);

		Self { layer, shown: None }
	}

	fn paint(&mut self, witness: Witness, frame: NSRect, space: &CGColorSpace) -> bool {
		if self.shown == Some(witness) {
			return true;
		}

		let mut rgba = [0_u8; (WITNESS_WIDTH * WITNESS_HEIGHT * 4) as usize];

		for (pixel, level) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(witness.tones) {
			let value = WITNESS_PALETTE[usize::from(level)];

			*pixel = [value, value, value, 255];
		}

		let data = CFData::from_bytes(&rgba);
		let Some(provider) = CGDataProvider::with_cf_data(Some(&data)) else { return false };
		let Some(image) = (unsafe {
			CGImage::new(
				WITNESS_WIDTH as usize,
				WITNESS_HEIGHT as usize,
				8,
				32,
				WITNESS_WIDTH as usize * 4,
				Some(space),
				CGBitmapInfo(CGImageAlphaInfo::Last.0),
				Some(&provider),
				ptr::null(),
				false,
				CGColorRenderingIntent::RenderingIntentDefault,
			)
		}) else {
			return false;
		};
		let content: &CFType = &image;

		self.layer.setFrame(frame);
		unsafe { self.layer.setContents(Some(content.as_ref())) };
		self.layer.setHidden(false);

		self.shown = Some(witness);

		true
	}
}

impl Drop for Stamp {
	fn drop(&mut self) {
		self.layer.removeFromSuperlayer();
	}
}

fn inset((x, y, w, h): Frame, amount: f32) -> Frame {
	(x + amount, y + amount, w - 2. * amount, h - 2. * amount)
}

fn union((ax, ay, aw, ah): Frame, (bx, by, bw, bh): Frame) -> Frame {
	let x = ax.min(bx);
	let y = ay.min(by);

	(x, y, (ax + aw).max(bx + bw) - x, (ay + ah).max(by + bh) - y)
}

fn contains(outer: RectPoints, inner: RectPoints) -> bool {
	outer.contains((inner.x, inner.y))
		&& outer.contains((inner.x + inner.width - 1, inner.y + inner.height - 1))
}

#[cfg(test)]
mod tests {
	use crate::macos::overlay::direct_sampling::{self, DirectSampling};
	use rsnap_capture_core::{GlobalPoint, GlobalRect, MonitorRect, RectPoints};

	#[test]
	fn rounded_corner_uses_the_sampler_aperture() {
		let sampler = DirectSampling::new(MonitorRect {
			id: 1,
			origin: GlobalPoint::new(0, 0),
			width: 240,
			height: 200,
			scale_factor_x1000: 1_000,
		})
		.expect("sRGB sampling");
		let window = GlobalRect::new(20, 30, 120, 110);
		let corner = RectPoints::new(29, 39, 9, 9);
		let edge = RectPoints::new(30, 65, 9, 9);

		assert!(
			sampler
				.window_interior(window, [0.; 4], corner)
				.is_some_and(|r| direct_sampling::contains(r, corner))
		);
		assert!(sampler.window_interior(window, [32.; 4], corner).is_none());
		assert!(
			sampler
				.window_interior(window, [32.; 4], edge)
				.is_some_and(|r| direct_sampling::contains(r, edge))
		);
	}
}
