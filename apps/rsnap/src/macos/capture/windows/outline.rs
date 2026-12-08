//! Fit the screen's visible corner arcs from one small, isolated BGRA window frame.
use std::f64::consts::FRAC_1_SQRT_2;

use rsnap_capture_core::BgraFrameView;

const MAX_SIDE: f64 = 1_024.;
const MAX_RADIUS: f64 = 96.;
const EDGE_ALPHA: u8 = 128;
const SOLID_ALPHA: u8 = 224;
const DIAGONAL_RATIO: f64 = 1. - FRAC_1_SQRT_2;

pub(super) fn sample_size(width: u32, height: u32) -> (usize, usize) {
	let scale = (MAX_SIDE / f64::from(width.max(height))).min(1.);
	let dimension = |points| (f64::from(points) * scale).round().max(1.) as usize;

	(dimension(width), dimension(height))
}

pub(super) fn fit(pixels: BgraFrameView<'_>, width: u32, height: u32) -> Option<[f64; 4]> {
	let w = pixels.width as usize;
	let h = pixels.height as usize;
	let short = w.min(h);

	if short < 8 {
		return None;
	}

	let scale = (w as f64 / f64::from(width)).min(h as f64 / f64::from(height));
	let alpha = |x, y| pixels.bytes[y * pixels.bytes_per_row + x * 4 + 3];

	// Check the straight edges and their interior, before accepting a circular approximation.
	for (x, y) in [(w / 3, h / 3), (w / 2, h / 2), (w * 2 / 3, h * 2 / 3)] {
		if [(x, 0), (x, h - 1), (0, y), (w - 1, y), (x, y)]
			.into_iter()
			.any(|(x, y)| alpha(x, y) < SOLID_ALPHA)
		{
			return None;
		}
	}

	let limit = (short as f64 / 2.).min(MAX_RADIUS * scale);
	let max_points = f64::from(width.min(height)) / 2.;
	let mut radii = [0.; 4];

	for (radius, (right, bottom)) in
		radii.iter_mut().zip([(false, false), (true, false), (true, true), (false, true)])
	{
		let inward =
			|x, y| alpha(if right { w - 1 - x } else { x }, if bottom { h - 1 - y } else { y });
		let points = (corner_radius(inward, limit, short)? / scale).min(max_points);

		*radius = if points > 1.25 { points } else { 0. };
	}

	Some(radii)
}

fn corner_radius(alpha: impl Fn(usize, usize) -> u8, limit: f64, short: usize) -> Option<f64> {
	if alpha(0, 0) >= SOLID_ALPHA {
		return Some(0.);
	}

	let diagonal = first_edge((limit * DIAGONAL_RATIO).ceil() as usize + 2, |i| alpha(i, i))?;
	let radius = diagonal / DIAGONAL_RATIO;

	if radius <= 0. || radius > limit {
		return None;
	}

	let scan = ((radius * 1.15 + 3.).ceil() as usize).min(short);

	for fraction in [0.05, 0.15, 0.38, 0.67, 0.87] {
		let row = (radius * fraction) as usize;
		let y = (row as f64 + 0.5).min(radius);
		let expected = radius - (radius.powi(2) - (radius - y).powi(2)).sqrt();

		for (edge, center) in [
			(first_edge(scan, |i| alpha(i, row))?, alpha(scan - 1, row)),
			(first_edge(scan, |i| alpha(row, i))?, alpha(row, scan - 1)),
		] {
			// A continuous macOS corner need not be a perfect circle, especially by its tangents.
			if (edge - expected).abs() > 1.5 + radius * 0.04 || center < SOLID_ALPHA {
				return None;
			}
		}
	}

	Some(radius)
}

fn first_edge(limit: usize, alpha: impl Fn(usize) -> u8) -> Option<f64> {
	let mut previous = 0;

	for index in 0..limit {
		let opacity = alpha(index);

		if opacity >= EDGE_ALPHA {
			if index == 0 {
				return Some(0.);
			}

			// The samples land at pixel centers. Interpolate the crossing between them.
			let fraction = f64::from(EDGE_ALPHA - previous) / f64::from(opacity - previous);

			return Some(index as f64 - 0.5 + fraction);
		}

		previous = opacity;
	}

	None
}

#[cfg(test)]
mod tests {
	use crate::macos::capture::windows::outline::{self};
	use rsnap_capture_core::BgraFrameView;

	const WIDTH: usize = 136;
	const HEIGHT: usize = 104;

	fn raster(visible: impl Fn(f64, f64) -> bool) -> Vec<u8> {
		let mut bgra = vec![0; WIDTH * HEIGHT * 4];

		for (i, p) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
			let x = (i % WIDTH) as f64;
			let y = (i / WIDTH) as f64;
			let mut samples = 0;

			for dy in [0.125, 0.375, 0.625, 0.875] {
				for dx in [0.125, 0.375, 0.625, 0.875] {
					samples += u16::from(visible(x + dx, y + dy));
				}
			}

			p[3] = (samples * 255 / 16) as u8;
		}

		bgra
	}

	fn measured(bgra: &[u8], scale: u32) -> Option<[f64; 4]> {
		outline::fit(
			BgraFrameView {
				width: WIDTH as u32,
				height: HEIGHT as u32,
				bytes_per_row: WIDTH * 4,
				bytes: bgra,
			},
			WIDTH as u32 * scale,
			HEIGHT as u32 * scale,
		)
	}

	#[test]
	fn fits_corners_independently_and_converts_pixels_to_points() {
		let expected: [f64; 4] = [0., 16., 24., 10.];
		let bgra = raster(|x, y| {
			let right = x > WIDTH as f64 / 2.;
			let bottom = y > HEIGHT as f64 / 2.;
			let i = if bottom { 3 - usize::from(right) } else { usize::from(right) };
			let r = expected[i];
			let x = if right { WIDTH as f64 - x } else { x };
			let y = if bottom { HEIGHT as f64 - y } else { y };

			x >= r || y >= r || (r - x).powi(2) + (r - y).powi(2) <= r.powi(2)
		});
		let actual = measured(&bgra, 2).expect("fits each corner");

		for (radius, expected) in actual.into_iter().zip(expected) {
			assert!((radius - expected * 2.).abs() < 1.7, "{actual:?}");
		}

		assert_eq!(measured(&raster(|_, _| true), 1), Some([0.; 4]));
	}

	#[test]
	fn rejects_a_clipped_translucent_or_chamfered_window() {
		assert_eq!(measured(&raster(|x, _| x >= 2.), 1), None);
		assert_eq!(measured(&vec![100; WIDTH * HEIGHT * 4], 1), None);
		assert_eq!(measured(&raster(|x, y| x + y >= 25.), 1), None);
	}

	#[test]
	fn caps_the_long_edge_without_upscaling_small_windows() {
		assert_eq!(outline::sample_size(640, 384), (640, 384));
		assert_eq!(outline::sample_size(2_560, 1_280), (1_024, 512));
	}
}
