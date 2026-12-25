//! BGRA frame sampling primitives shared by native capture hosts.

use image::RgbaImage;

use crate::{DisplayPointRect, RectPoints, Rgb, RgbaExportImage};

/// Borrowed BGRA8 frame storage with row-stride metadata.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BgraFrameView<'a> {
	/// Frame width in pixels.
	pub width: u32,
	/// Frame height in pixels.
	pub height: u32,
	/// Source bytes per row, including any platform padding.
	pub bytes_per_row: usize,
	/// Packed BGRA8 source bytes.
	pub bytes: &'a [u8],
}
impl BgraFrameView<'_> {
	/// Returns the source pixel coordinates and color for a display-space point.
	#[must_use]
	pub fn sample_at(
		self,
		display_frame: DisplayPointRect,
		point_x: f64,
		point_y: f64,
	) -> Option<(usize, usize, Rgb)> {
		let (x, y) = display_point_to_pixel(self, display_frame, point_x, point_y)?;
		let offset = pixel_offset(self, x, y)?;

		Some((x, y, Rgb::new(self.bytes[offset + 2], self.bytes[offset + 1], self.bytes[offset])))
	}

	/// Copies only the requested pixels, skipping row padding and converting BGRA to RGBA.
	#[must_use]
	pub fn crop_rgba(self, rect: RectPoints) -> Option<RgbaExportImage> {
		let bottom = rect.y.checked_add(rect.height)?;

		if !self.is_valid()
			|| rect.is_empty()
			|| rect.x.checked_add(rect.width)? > self.width
			|| bottom > self.height
		{
			return None;
		}

		let row_length = (rect.width as usize).checked_mul(4)?;
		let mut rgba = Vec::with_capacity((rect.width as usize).checked_mul(rect.height as usize)?);

		for y in rect.y..bottom {
			let start = y as usize * self.bytes_per_row + rect.x as usize * 4;
			let (row, _) = self.bytes[start..start + row_length].as_chunks::<4>();

			// Reserve and convert a whole row at once. Flattening keeps the allocation.
			rgba.extend(row.iter().map(|&[b, g, r, a]| [r, g, b, a]));
		}

		RgbaExportImage::from_raw(rect.width, rect.height, rgba.into_flattened()).ok()
	}

	/// Returns true when the dimensions, stride, and byte storage can contain the frame.
	#[must_use]
	pub fn is_valid(self) -> bool {
		frame_is_valid(self)
	}
}

/// Samples an RGB value from a BGRA frame using display-space coordinates.
#[must_use]
pub fn sample_rgb_from_bgra_frame(
	frame: BgraFrameView<'_>,
	display_frame: DisplayPointRect,
	point_x: f64,
	point_y: f64,
) -> Option<Rgb> {
	frame.sample_at(display_frame, point_x, point_y).map(|(_, _, rgb)| rgb)
}

/// Builds a square RGBA loupe patch from a BGRA frame using display-space coordinates.
#[must_use]
pub fn loupe_patch_rgba_from_bgra_frame(
	frame: BgraFrameView<'_>,
	display_frame: DisplayPointRect,
	point_x: f64,
	point_y: f64,
	side_pixels: u32,
) -> Option<RgbaImage> {
	let (center_x, center_y) = display_point_to_pixel(frame, display_frame, point_x, point_y)?;
	let side = side_pixels.max(1);
	let half = (side / 2) as usize;
	let width = side as usize;
	let left = half.saturating_sub(center_x);
	let start_x = center_x.saturating_sub(half);
	let count = (width - left).min(frame.width as usize - start_x);
	let mut patch = RgbaImage::new(side, side);

	for (dy, row) in patch.as_mut().chunks_exact_mut(width * 4).enumerate() {
		let y = (center_y + dy).saturating_sub(half).min(frame.height as usize - 1);
		let offset = y * frame.bytes_per_row + start_x * 4;
		let source = &frame.bytes[offset..offset + count * 4];
		let pixels = row.as_chunks_mut::<4>().0;
		let (before, remaining) = pixels.split_at_mut(left);
		let (middle, after) = remaining.split_at_mut(count);

		for (dst, &[b, g, r, a]) in middle.iter_mut().zip(source.as_chunks::<4>().0) {
			*dst = [r, g, b, a];
		}

		before.fill(middle[0]);
		after.fill(middle[count - 1]);
	}

	Some(patch)
}

fn display_point_to_pixel(
	frame: BgraFrameView<'_>,
	display_frame: DisplayPointRect,
	point_x: f64,
	point_y: f64,
) -> Option<(usize, usize)> {
	if !frame_is_valid(frame) || !display_frame_is_valid(display_frame) {
		return None;
	}

	let display_max_x = display_frame.x + display_frame.width;
	let display_max_y = display_frame.y + display_frame.height;

	if !(point_x.is_finite()
		&& point_y.is_finite()
		&& point_x >= display_frame.x
		&& point_x < display_max_x
		&& point_y >= display_frame.y
		&& point_y < display_max_y)
	{
		return None;
	}

	let scale_x = f64::from(frame.width) / display_frame.width;
	let scale_y = f64::from(frame.height) / display_frame.height;
	let x = ((point_x - display_frame.x) * scale_x).floor() as usize;
	let y = ((display_max_y - point_y) * scale_y).floor() as usize;

	Some((x.min(frame.width as usize - 1), y.min(frame.height as usize - 1)))
}

fn frame_is_valid(frame: BgraFrameView<'_>) -> bool {
	if frame.width == 0 || frame.height == 0 {
		return false;
	}

	let width_bytes = usize::try_from(frame.width).ok().and_then(|width| width.checked_mul(4));
	let Some(width_bytes) = width_bytes else {
		return false;
	};

	if frame.bytes_per_row < width_bytes {
		return false;
	}

	let required_len = usize::try_from(frame.height)
		.ok()
		.and_then(|height| height.checked_mul(frame.bytes_per_row));
	let Some(required_len) = required_len else {
		return false;
	};

	frame.bytes.len() >= required_len
}

fn display_frame_is_valid(rect: DisplayPointRect) -> bool {
	rect.x.is_finite()
		&& rect.y.is_finite()
		&& rect.width.is_finite()
		&& rect.height.is_finite()
		&& rect.width > 0.0
		&& rect.height > 0.0
}

fn pixel_offset(frame: BgraFrameView<'_>, x: usize, y: usize) -> Option<usize> {
	if x >= usize::try_from(frame.width).ok()? || y >= usize::try_from(frame.height).ok()? {
		return None;
	}

	let row = y.checked_mul(frame.bytes_per_row)?;
	let column = x.checked_mul(4)?;
	let offset = row.checked_add(column)?;

	(offset + 3 < frame.bytes.len()).then_some(offset)
}

#[cfg(test)]
mod tests {
	use crate::{
		DisplayPointRect, RectPoints, Rgb,
		bgra_frame::{self, BgraFrameView},
	};

	#[test]
	fn crop_reads_the_last_column_without_row_padding() {
		let bytes = [
			1, 2, 3, 255, 4, 5, 6, 128, 99, 99, 99, 99, 7, 8, 9, 255, 10, 11, 12, 255, 99, 99, 99,
			99,
		];
		let frame = BgraFrameView { width: 2, height: 2, bytes_per_row: 12, bytes: &bytes };
		let result = frame.crop_rgba(RectPoints::new(1, 0, 1, 2)).expect("valid crop");

		assert_eq!(result.as_raw(), &[6, 5, 4, 128, 12, 11, 10, 255]);
		assert!(frame.crop_rgba(RectPoints::new(2, 0, 1, 1)).is_none());
	}

	#[test]
	fn samples_rgb_from_bgra_display_point() {
		let bytes = bgra_fixture(4, 3, 20);
		let rgb = bgra_frame::sample_rgb_from_bgra_frame(
			BgraFrameView { width: 4, height: 3, bytes_per_row: 20, bytes: &bytes },
			DisplayPointRect::new(10.0, 20.0, 40.0, 30.0),
			25.0,
			45.0,
		);

		assert_eq!(rgb, Some(Rgb::new(11, 21, 31)));
	}

	#[test]
	fn samples_exact_pixel_boundaries_on_a_retina_display() {
		let bytes = vec![0; 960 * 880 * 4];
		let frame =
			BgraFrameView { width: 960, height: 880, bytes_per_row: 960 * 4, bytes: &bytes };
		let display = DisplayPointRect::new(-480., 0., 480., 440.);

		for x in 0..960 {
			let point_x = display.x + f64::from(x) * 0.5;
			let (column, _, _) = frame.sample_at(display, point_x, 220.).expect("in bounds");

			assert_eq!(column, x as usize);
		}
		for y in 1..880 {
			let point_y = display.height - f64::from(y) * 0.5;
			let (_, row, _) = frame.sample_at(display, -240., point_y).expect("in bounds");

			assert_eq!(row, y as usize);
		}
	}

	#[test]
	fn samples_bottom_edge_like_native_mapping() {
		let bytes = bgra_fixture(4, 3, 16);
		let rgb = bgra_frame::sample_rgb_from_bgra_frame(
			BgraFrameView { width: 4, height: 3, bytes_per_row: 16, bytes: &bytes },
			DisplayPointRect::new(0.0, 0.0, 4.0, 3.0),
			0.0,
			0.0,
		);

		assert_eq!(rgb, Some(Rgb::new(20, 40, 60)));
	}

	#[test]
	fn loupe_patch_clamps_edges_and_converts_bgra_to_rgba() {
		let bytes = bgra_fixture(4, 3, 16);
		let patch = bgra_frame::loupe_patch_rgba_from_bgra_frame(
			BgraFrameView { width: 4, height: 3, bytes_per_row: 16, bytes: &bytes },
			DisplayPointRect::new(0.0, 0.0, 4.0, 3.0),
			0.0,
			2.0,
			3,
		)
		.expect("valid patch");

		assert_eq!(patch.dimensions(), (3, 3));
		assert_eq!(patch.get_pixel(0, 0).0, [10, 20, 30, 200]);
		assert_eq!(patch.get_pixel(2, 2).0, [21, 41, 61, 203]);
	}

	#[test]
	fn loupe_matches_padded_rows_at_every_edge() {
		let bytes = bgra_fixture(4, 3, 24);
		let frame = BgraFrameView { width: 4, height: 3, bytes_per_row: 24, bytes: &bytes };
		let display = DisplayPointRect::new(0., 0., 4., 3.);

		for side in [0, 1, 2, 3, 4, 7, 15, 31] {
			for y in 0..3_i32 {
				for x in 0..4_i32 {
					let patch = bgra_frame::loupe_patch_rgba_from_bgra_frame(
						frame,
						display,
						f64::from(x) + 0.5,
						2.5 - f64::from(y),
						side,
					)
					.unwrap();
					let half = patch.width() as i32 / 2;

					for (dx, dy, pixel) in patch.enumerate_pixels() {
						let sx = (x + dx as i32 - half).clamp(0, 3) as usize;
						let sy = (y + dy as i32 - half).clamp(0, 2) as usize;
						let i = sy * 24 + sx * 4;

						assert_eq!(pixel.0, [bytes[i + 2], bytes[i + 1], bytes[i], bytes[i + 3]]);
					}
				}
			}
		}
	}

	#[test]
	fn rejects_invalid_frame_inputs() {
		let bytes = bgra_fixture(4, 3, 16);

		assert_eq!(
			bgra_frame::sample_rgb_from_bgra_frame(
				BgraFrameView { width: 4, height: 3, bytes_per_row: 12, bytes: &bytes },
				DisplayPointRect::new(0.0, 0.0, 4.0, 3.0),
				1.0,
				1.0,
			),
			None
		);
		assert_eq!(
			bgra_frame::loupe_patch_rgba_from_bgra_frame(
				BgraFrameView { width: 4, height: 3, bytes_per_row: 16, bytes: &bytes[..12] },
				DisplayPointRect::new(0.0, 0.0, 4.0, 3.0),
				1.0,
				1.0,
				3,
			),
			None
		);
	}

	fn bgra_fixture(width: u32, height: u32, bytes_per_row: usize) -> Vec<u8> {
		let mut bytes = vec![0xEE; bytes_per_row * height as usize];

		for y in 0..height {
			for x in 0..width {
				let offset = y as usize * bytes_per_row + x as usize * 4;

				bytes[offset] = 30 + y as u8 * 15 + x as u8;
				bytes[offset + 1] = 20 + y as u8 * 10 + x as u8;
				bytes[offset + 2] = 10 + y as u8 * 5 + x as u8;
				bytes[offset + 3] = 200 + y as u8 + x as u8;
			}
		}

		bytes
	}
}
