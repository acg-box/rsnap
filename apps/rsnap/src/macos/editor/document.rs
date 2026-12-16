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

	pub fn cut(&mut self, rows: Range<u32>, source_height: u32, marker: u32) {
		let mut start = self.source_y(rows.start);
		let mut end = self.source_y(rows.end - 1) + 1;

		self.strips.retain(|strip| {
			if strip.rows.start > end || strip.rows.end < start {
				return true;
			}

			start = start.min(strip.rows.start);
			end = end.max(strip.rows.end);

			false
		});

		// Adjacent cuts share a single marker. Trimming up to that marker removes it.
		let marker =
			if start == 0 || end == source_height { 0 } else { marker.min((end - start) / 2) };

		self.strips.push(Strip { rows: start..end, marker });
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

			from = strip.rows.end as usize * stride;

			if size > 0 {
				// Only middle cuts have markers. Both adjacent rows are retained.
				let (written, next) = bytes.split_at_mut(from);
				let (kept, gap) = written.split_at_mut(to);

				draw_marker(&mut gap[..size], &kept[to - stride..], &next[..stride]);
			}

			to += size;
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

fn brightness([r, g, b, _]: [u8; 4]) -> u16 {
	u16::from(r) + 2 * u16::from(g) + u16::from(b)
}

// Sample across the seam so a clipped glyph does not turn into a vertical streak.
fn edge_color(row: &[[u8; 4]], x: usize, step: usize) -> [u8; 4] {
	let mut samples = [-2, -1, 0, 1, 2]
		.map(|i| row[x.saturating_add_signed(i * step as isize).min(row.len() - 1)]);

	// Preserve the window outline where transparency changes across the row.
	if samples.iter().any(|pixel| pixel[3] != 255) {
		return row[x];
	}

	samples.sort_unstable_by_key(|&pixel| brightness(pixel));

	samples[2]
}

// Blend the two retained edges in premultiplied color. Never reuse RGB from a clear pixel.
fn backdrop(top: [u8; 4], bottom: [u8; 4], t: f32) -> [u8; 4] {
	if top == bottom && top[3] == 255 {
		return top;
	}

	let a = (1. - t) * f32::from(top[3]);
	let b = t * f32::from(bottom[3]);
	let alpha = a + b;

	if alpha < 0.5 {
		return [0; 4];
	}

	let channel =
		|i: usize| ((a * f32::from(top[i]) + b * f32::from(bottom[i])) / alpha).round() as u8;

	[channel(0), channel(1), channel(2), alpha.round() as u8]
}

fn draw_marker(bytes: &mut [u8], above: &[u8], below: &[u8]) {
	let above = above.as_chunks::<4>().0;
	let below = below.as_chunks::<4>().0;
	let pixels = bytes.as_chunks_mut::<4>().0;
	let width = above.len();
	let height = pixels.len() / width;
	let h = height as f32;
	let radius = (h * 0.13).min(width as f32 / 14.).max(0.6);
	let spacing = radius * 4.5;
	let gap = spacing * 2.2;
	let reach = (width as f32 * 0.24).min(h * 8.).max(gap + 1.);
	let step = (height / 2).max(1);

	for x in 0..width {
		let top = edge_color(above, x, step);
		let bottom = edge_color(below, x, step);
		let ink = if brightness(backdrop(top, bottom, 0.5)) < 512 { 255. } else { 0. };
		let dx = (x as f32 + 0.5 - width as f32 * 0.5).abs();
		let dot = dx.min((dx - spacing).abs());
		let fade = ((reach - dx) / (reach - gap)).clamp(0., 1.);
		let line = if dx > gap { 0.34 * fade * fade * (3. - 2. * fade) } else { 0. };

		for y in 0..height {
			let dy = (y as f32 + 0.5 - h * 0.5).abs();
			let circle = (radius + 0.5 - (dot * dot + dy * dy).sqrt()).clamp(0., 1.);
			let hairline = (0.5 + (h / 36.).max(0.5) - dy).clamp(0., 1.);
			let opacity = (circle * 0.66).max(line * hairline);
			let mut pixel = backdrop(top, bottom, (y as f32 + 0.5) / h);

			if opacity > 0. && pixel[3] > 0 {
				for value in &mut pixel[..3] {
					let channel = f32::from(*value);

					*value = (channel + (ink - channel) * opacity).round() as u8;
				}
			}

			pixels[y * width + x] = pixel;
		}
	}
}

#[cfg(test)]
mod tests {
	use image::{Rgba, RgbaImage};

	use crate::macos::editor::document::Document;

	#[test]
	fn marker_blends_only_the_kept_edges_and_fades_out_symmetrically() {
		let mut document = Document::default();

		document.cut(2..62, 64, 28);

		for width in [1, 2, 53, 312, 1_193] {
			let render = |hidden| {
				let image = RgbaImage::from_fn(width, 64, |_, y| {
					Rgba(match y {
						0..2 => [16, 24, 42, 255],
						2..62 => hidden,
						_ => [244, 248, 252, 255],
					})
				});

				document.compact(image)
			};
			let image = render([0, 0, 0, 255]);

			assert_eq!(image, render([255, 0, 255, 255]));
			assert_eq!(image.dimensions(), (width, 32));

			for row in image.rows().skip(2).take(28) {
				assert!(row.clone().eq(row.rev()));
			}

			if width >= 312 {
				let center = width / 2;
				let red = |x| image.get_pixel(x, 16)[0];

				assert_eq!(red(0), red(width / 8));
				assert!(red(0) > red(center - 42));
				assert!(red(center - 42) > red(center));
			}
		}
	}

	#[test]
	fn marker_respects_transparent_window_edges_even_for_short_cuts() {
		let mut document = Document::default();

		document.cut(1..4, 5, 28);

		let source = RgbaImage::from_fn(96, 5, |x, y| {
			Rgba(match (x, y) {
				(0, _) | (1, 0) => [255, 0, 0, 0],
				_ => [30, 40, 50, 255],
			})
		});
		let result = document.compact(source);

		assert_eq!(result.height(), 3);
		assert_eq!(result.get_pixel(0, 1).0, [0; 4]);
		assert_eq!(result.get_pixel(1, 1).0, [30, 40, 50, 128]);
		assert_eq!(result.get_pixel(2, 1).0, [30, 40, 50, 255]);
		assert!(result.get_pixel(48, 1)[0] > 30);
	}

	#[test]
	fn overlapping_cuts_map_visible_rows_to_the_original_pixels() {
		let mut document = Document::default();

		document.cut(30..50, 100, 5);
		document.cut(10..20, 100, 0);

		assert_eq!(document.height(100), 75);
		assert_eq!(document.source_y(9), 9);
		assert_eq!(document.source_y(10), 20);
		assert_eq!(document.source_y(19), 29);
		assert_eq!(document.source_y(20), 30);
		assert_eq!(document.source_y(24), 30);
		assert_eq!(document.source_y(25), 50);

		// Start inside the divider and remove it with the next five image rows.
		document.cut(22..30, 100, 0);

		assert_eq!(document.height(100), 65);
		assert_eq!(document.source_y(19), 29);
		assert_eq!(document.source_y(20), 55);
		assert_eq!(document.source_y(64), 99);
	}
}
