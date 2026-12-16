//! Store omitted rows in source pixels. History never copies the source bitmap.
use std::ops::Range;

use image::RgbaImage;

#[derive(Clone, Default)]
pub(super) struct Document {
	strips: Vec<Strip>,
}
impl Document {
	pub fn has_cuts(&self) -> bool {
		!self.strips.is_empty()
	}

	pub fn height(&self, height: u32) -> u32 {
		self.strips.iter().fold(height, |h, s| h - s.rows.len() as u32 + s.marker)
	}

	pub fn source_y(&self, mut y: u32) -> u32 {
		for strip in &self.strips {
			if y < strip.rows.start {
				break;
			}
			if y < strip.rows.start + strip.marker {
				return strip.rows.start;
			}

			y += strip.rows.len() as u32 - strip.marker;
		}

		y
	}

	pub fn cut(&mut self, rows: Range<u32>, marker: u32) {
		let mut start = self.source_y(rows.start);
		let mut end = self.source_y(rows.end - 1) + 1;

		self.strips.retain(|strip| {
			if strip.rows.start >= end || strip.rows.end <= start {
				return true;
			}

			start = start.min(strip.rows.start);
			end = end.max(strip.rows.end);

			false
		});

		self.strips.push(Strip { rows: start..end, marker: marker.min((end - start) / 2) });
		self.strips.sort_unstable_by_key(|s| s.rows.start);
	}

	// A filter that crosses a cut must not sample pixels from omitted rows.
	pub fn clear_omitted_rows(&self, image: &mut RgbaImage) {
		let width = image.width() as usize;
		let pixels = image.as_mut().as_chunks_mut::<4>().0;

		for strip in &self.strips {
			let start = strip.rows.start as usize * width;
			let end = strip.rows.end as usize * width;

			pixels[start..end].fill([0, 0, 0, 255]);
		}
	}

	pub fn compact(&self, image: RgbaImage) -> RgbaImage {
		let width = image.width();
		let height = image.height();
		let stride = width as usize * 4;

		if self.strips.is_empty() {
			return image;
		}

		let mut bytes = image.into_raw();
		let mut from = 0;
		let mut to = 0;

		for strip in &self.strips {
			let top = strip.rows.start as usize * stride;

			bytes.copy_within(from..top, to);

			to += top - from;

			let size = strip.marker as usize * stride;

			if size > 0 {
				draw_marker(&mut bytes[to..to + size], width, strip.marker);
			}

			to += size;
			from = strip.rows.end as usize * stride;
		}

		bytes.copy_within(from.., to);
		bytes.truncate(to + bytes.len() - from);

		RgbaImage::from_raw(width, self.height(height), bytes).expect("compact RGBA rows")
	}
}

#[derive(Clone)]
struct Strip {
	rows: Range<u32>,
	marker: u32,
}

// A full-width divider with a centered ellipsis remains legible in either theme.
fn draw_marker(bytes: &mut [u8], width: u32, height: u32) {
	let radius = (height / 10).max(1) as i32;
	let spacing = 4 * radius;

	for (i, pixel) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
		let x = (i % width as usize) as i32 - (width / 2) as i32;
		let y = (i / width as usize) as i32 - (height / 2) as i32;
		let dot = [-spacing, 0, spacing].iter().any(|c| (x - c).pow(2) + y * y <= radius * radius);

		*pixel = if dot {
			[235, 239, 248, 255]
		} else if x.abs() > spacing * 2 && y.abs() <= radius / 4 {
			[122, 133, 150, 255]
		} else {
			[43, 50, 63, 255]
		};
	}
}

#[cfg(test)]
mod tests {
	use crate::macos::editor::document::Document;

	#[test]
	fn overlapping_cuts_map_visible_rows_to_the_original_pixels() {
		let mut document = Document::default();

		document.cut(30..50, 5);
		document.cut(10..20, 0);

		assert_eq!(document.height(100), 75);
		assert_eq!(document.source_y(9), 9);
		assert_eq!(document.source_y(10), 20);
		assert_eq!(document.source_y(19), 29);
		assert_eq!(document.source_y(20), 30);
		assert_eq!(document.source_y(24), 30);
		assert_eq!(document.source_y(25), 50);

		// Start inside the divider and remove it with the next five image rows.
		document.cut(22..30, 0);

		assert_eq!(document.height(100), 65);
		assert_eq!(document.source_y(19), 29);
		assert_eq!(document.source_y(20), 55);
		assert_eq!(document.source_y(64), 99);
	}
}
