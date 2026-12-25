//! Render local pixelation, blur and opaque redaction in capture coordinates.

use std::{iter, ops::Range};

use image::{
	RgbaImage,
	imageops::{self, FilterType},
};

use crate::{MosaicStyle, RectPoints};

const BLOCK_POINTS: f32 = 8.;
const BLUR_SIGMA_POINTS: f32 = 8.;

/// Keep the pixelation grid fixed to the page. Include neighboring blocks so
/// filtering a moving viewport does not treat its edges as mask boundaries.
#[must_use]
pub fn preview_rows(viewport: Range<u32>, height: u32, scale: f32) -> Range<u32> {
	let size = block_size(scale);
	let padding = size.saturating_mul(3);
	let start = viewport.start.saturating_sub(padding);

	(start - start % size)..viewport.end.saturating_add(padding).min(height)
}

pub(crate) fn render(image: &mut RgbaImage, masks: &[(RectPoints, MosaicStyle)], scale: f32) {
	let solids =
		masks.iter().filter_map(|&(rect, style)| (style == MosaicStyle::Solid).then_some(rect));

	// Remove covered pixels before a filter can sample them into adjacent blocks.
	// Restore the black rectangles afterwards, regardless of annotation order.
	if masks.iter().any(|&(_, style)| style != MosaicStyle::Solid) {
		for rect in solids.clone() {
			fill(image, rect, [0, 0, 0, 255]);
		}
		for &(rect, style) in masks {
			match style {
				MosaicStyle::Pixelate => pixelate(image, rect, block_size(scale)),
				MosaicStyle::Blur => blur(image, rect, BLUR_SIGMA_POINTS * scale),
				MosaicStyle::Solid => {},
			}
		}
	}

	for rect in solids {
		fill(image, rect, [0, 0, 0, 255]);
	}
}

fn block_size(scale: f32) -> u32 {
	(BLOCK_POINTS * scale).round().max(1.) as u32
}

fn fill(image: &mut RgbaImage, rect: RectPoints, color: [u8; 4]) {
	let stride = image.width() as usize;
	let pixels = image.as_mut().as_chunks_mut::<4>().0;

	for y in rect.y..rect.y + rect.height {
		let start = y as usize * stride + rect.x as usize;

		pixels[start..start + rect.width as usize].fill(color);
	}
}

// Anchor the grid to the image as the mask moves. Merge narrow edge slivers
// into their neighbors so a partial block cannot isolate a row of text.
fn blocks(mut start: u32, end: u32, size: u32) -> impl Iterator<Item = Range<u32>> {
	iter::from_fn(move || {
		if start >= end {
			return None;
		}

		let mut next = start.saturating_add(size - start % size);

		if next - start < size.div_ceil(2) {
			next = next.saturating_add(size);
		}
		if end.saturating_sub(next) < size.div_ceil(2) {
			next = end;
		}

		let block = start..next;

		start = next;

		Some(block)
	})
}

fn pixelate(image: &mut RgbaImage, rect: RectPoints, size: u32) {
	for rows in blocks(rect.y, rect.y + rect.height, size) {
		for cols in blocks(rect.x, rect.x + rect.width, size) {
			let mut sums = [0_u64; 3];
			let count = (rows.len() * cols.len()) as u64;

			for y in rows.clone() {
				for x in cols.clone() {
					let pixel = image.get_pixel(x, y);

					for i in 0..3 {
						sums[i] += u64::from(pixel[i]);
					}
				}
			}

			let [r, g, b] = sums.map(|sum| ((sum + count / 2) / count) as u8);
			let block =
				RectPoints::new(cols.start, rows.start, cols.len() as u32, rows.len() as u32);

			fill(image, block, [r, g, b, 255]);
		}
	}
}

fn blur(image: &mut RgbaImage, rect: RectPoints, sigma: f32) {
	let crop = imageops::crop_imm(image, rect.x, rect.y, rect.width, rect.height);
	let step = (sigma / 3.).round().max(1.) as u32;
	let mut small =
		imageops::thumbnail(&*crop, rect.width.div_ceil(step), rect.height.div_ceil(step));

	for pixel in small.pixels_mut() {
		pixel[3] = 255;
	}

	let blurred = imageops::fast_blur(&small, sigma / step as f32);
	let patch = imageops::resize(&blurred, rect.width, rect.height, FilterType::Triangle);

	imageops::replace(image, &patch, rect.x.into(), rect.y.into());
}

#[cfg(test)]
mod tests {
	use image::{Rgba, RgbaImage};

	use crate::{MosaicStyle, RectPoints};

	#[test]
	fn pixelation_averages_source_colors_at_display_scale_and_merges_thin_edges() {
		for scale in [1, 2] {
			let mut image = RgbaImage::from_fn(19 * scale, 17 * scale, |x, y| {
				Rgba([(2 * x) as u8, (2 * y) as u8, 127, 180])
			});
			let rect = RectPoints::new(0, 0, image.width(), image.height());

			super::render(&mut image, &[(rect, MosaicStyle::Pixelate)], scale as f32);

			let first = (8 * scale - 1) as u8;
			let edge = 8 * scale;

			assert_eq!(image.get_pixel(0, 0).0, [first, first, 127, 255]);
			assert_eq!(image.get_pixel(edge - 1, edge - 1), image.get_pixel(0, 0));
			assert_eq!(
				image.get_pixel(edge, edge).0,
				[(27 * scale - 1) as u8, (25 * scale - 1) as u8, 127, 255]
			);
			assert_eq!(
				image.get_pixel(rect.width - 1, rect.height - 1),
				image.get_pixel(edge, edge)
			);
		}
	}

	#[test]
	fn blur_softens_a_sharp_edge_and_samples_only_the_masked_region() {
		let rect = RectPoints::new(8, 8, 48, 24);
		let outside = Rgba([0, 0, 255, 64]);
		let mut image = RgbaImage::from_fn(64, 40, |x, y| {
			if rect.contains((x, y)) {
				Rgba([if x < 32 { 255 } else { 0 }, 0, 0, 150])
			} else {
				outside
			}
		});

		super::render(&mut image, &[(rect, MosaicStyle::Blur)], 1.);

		assert!(image.get_pixel(24, 20)[0] > image.get_pixel(31, 20)[0]);
		assert!((100..155).contains(&image.get_pixel(32, 20)[0]));
		assert!(image.get_pixel(32, 20)[0] > image.get_pixel(40, 20)[0]);

		for (x, y, pixel) in image.enumerate_pixels() {
			if rect.contains((x, y)) {
				assert_eq!(&pixel.0[1..], &[0, 0, 255]);
			} else {
				assert_eq!(*pixel, outside);
			}
		}
	}
}
