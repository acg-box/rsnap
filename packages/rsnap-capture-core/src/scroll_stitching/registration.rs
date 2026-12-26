//! Use distinctive row patterns to propose motion, then verify a continuous overlap.
use std::{cmp::Reverse, collections::HashMap, ops::Range};

use image::RgbaImage;

const BAND: usize = 8;

pub(super) struct Samples {
	pixels: Vec<[u8; 3]>,
	width: usize,
	columns: usize,
	body_width: usize,
	body_columns: usize,
}
impl Samples {
	pub(super) fn new(image: &RgbaImage) -> Self {
		let width = image.width() as usize;
		let offsets: Vec<_> = super::scroll_sample_columns(width).map(|x| 4 * x).collect();
		let columns = offsets.len();
		let mut pixels = Vec::with_capacity(columns * image.height() as usize);

		for line in image.as_raw().chunks_exact(4 * width) {
			pixels.extend(offsets.iter().map(|&x| [line[x], line[x + 1], line[x + 2]]));
		}

		let body_width = body_width(image);
		let body_columns = offsets.partition_point(|&x| x < body_width * 4);

		Self { pixels, width, columns, body_width, body_columns }
	}

	fn row(&self, y: usize) -> &[[u8; 3]] {
		&self.pixels[y * self.columns..(y + 1) * self.columns]
	}

	fn anchors(&self) -> impl Iterator<Item = ((usize, u64), usize)> + '_ {
		let height = self.pixels.len() / self.columns;

		(0..height.saturating_sub(2)).flat_map(move |y| {
			let rows = [self.row(y), self.row(y + 1), self.row(y + 2)];

			(0..self.body_columns / BAND).filter_map(move |band| {
				let start = band * BAND;
				let first = &rows[0][start..start + BAND];

				if rows[1..].iter().all(|row| {
					row[start..start + BAND].iter().zip(first).all(|(a, b)| similar(a, b, 8))
				}) {
					return None;
				}

				let mut hash = 0xcbf29ce484222325u64;

				for row in rows {
					for pixel in &row[start..start + BAND] {
						// Dither can change each color channel independently. Vote on
						// coarse luminance and verify the resulting shift in full color.
						let [r, g, b] = pixel.map(u64::from);
						let luma = (r + 2 * g + b) >> 6;

						hash = (hash ^ luma).wrapping_mul(0x100000001b3);
					}
				}

				Some(((band, hash), y + 1))
			})
		})
	}

	// A fast reversal can skip the entire overlap. Only recover coordinates
	// inside the existing image. This path can never append or replace rows.
	pub(super) fn stored_top(&self, page: &RgbaImage, frame: &RgbaImage) -> Option<u32> {
		let last = page.height().checked_sub(frame.height())?;
		let height = frame.height() as usize;

		if last < frame.height() || height < 4 {
			return None;
		}

		// Use a band with vertical detail to reject most positions before
		// comparing the full viewport. A repeated section has no unique answer.
		let (y, column) = (height / 4..height * 3 / 4).find_map(|y| {
			let column =
				self.row(y).iter().zip(self.row(y + 1)).position(|(a, b)| !similar(a, b, 16))?;

			Some((y, column))
		})?;
		let x = super::scroll_sample_columns(self.width).nth(column)?;
		let stride = self.width * 4;
		let start = y * stride + x * 4;
		let saved = page.as_raw();
		let live = frame.as_raw();
		let same = |a: &[u8], b: &[u8]| a == b || a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 5);
		let mut positions = (0..=last).filter(|&top| {
			let base = top as usize * stride;
			let candidate = &saved[base..base + live.len()];

			(0..2).all(|i| {
				let first = start + i * stride;
				let end = first + 4;

				same(&candidate[first..end], &live[first..end])
			}) && same(candidate, live)
		});
		let first = positions.next()?;

		positions.next().is_none().then_some(first)
	}

	pub(super) fn motion_to(&self, next: &Self, previous: &[u8], frame: &RgbaImage) -> Motion {
		if self.pixels == next.pixels {
			return Motion::Stationary;
		}

		let h = self.pixels.len() / self.columns;
		let mut index = HashMap::new();

		for (key, y) in self.anchors() {
			index.entry(key).and_modify(|pos| *pos = None).or_insert(Some(y));
		}

		let mut votes = vec![Support::default(); 2 * h + 1];

		for (key, y) in next.anchors() {
			if let Some(&Some(old)) = index.get(&key) {
				votes[h + old - y].add(old.min(y));
			}
		}

		// A repeated layout can give the wrong offset more anchor votes.
		// Only accept a unique match across the moving body.
		let stationary = votes[h];
		let mut candidates: Vec<_> = votes
			.into_iter()
			.enumerate()
			.filter(|(i, support)| *i != h && support.count >= 4)
			.collect();

		candidates.sort_unstable_by_key(|(_, support)| Reverse(support.count));

		// A few repeated glyphs must not veto a well-supported alignment.
		let threshold = candidates.first().map_or(4, |(_, best)| best.count.div_ceil(4));
		let width = self.body_width.min(next.body_width);
		let body = self.body_columns.min(next.body_columns);
		let moving_row = |y: usize| {
			self.row(y)[..body]
				.iter()
				.zip(next.row(y))
				.filter(|(a, b)| !similar(a, b, 8))
				.nth(1)
				.is_some()
		};
		let mut matches = candidates.into_iter().take(8).filter_map(|(peak, support)| {
			if support.count < threshold {
				return None;
			}

			let shift = peak.abs_diff(h);
			// The supporting anchors bound the real overlap. Changes to a clock or
			// controls in a fixed header are unrelated to the moving document.
			let overlap = support.first - 1..support.last + 2;

			if overlap.len() < 8 || overlap.clone().filter(|&y| moving_row(y)).nth(2).is_none() {
				return None;
			}

			// Reject a single moving widget on an otherwise unrelated page.
			let outside = (0..overlap.start).chain(overlap.end..h - shift);

			if outside.filter(|&y| moving_row(y)).nth(2 * overlap.len()).is_some() {
				return None;
			}

			let y = overlap.start;
			let (a, b) = if peak > h { (y + shift, y) } else { (y, y + shift) };
			let columns = self.moving_columns(next, overlap.clone(), body, width)?;
			let seam = verified_seam(previous, frame, a, b, overlap.len(), columns, support.count)?;

			Some((peak, y + seam))
		});
		let Some((peak, seam)) = matches.next().filter(|_| matches.next().is_none()) else {
			// Local animations and blinking carets are not evidence of a scroll jump.
			let changed = (0..4)
				.filter(|band| {
					(band * h / 4..(band + 1) * h / 4).filter(|&y| moving_row(y)).nth(1).is_some()
				})
				.count();

			return if changed >= 3 {
				Motion::Gap
			} else if stationary.count >= 4 && stationary.last - stationary.first >= h / 3 {
				Motion::Stationary
			} else {
				Motion::Uncertain
			};
		};

		if peak < h {
			return Motion::Up { rows: (h - peak) as u32 };
		}

		let shift = peak - h;

		Motion::Down { rows: shift as u32, replace: (h - shift - seam) as u32 }
	}

	// Fixed side panels stay at their original screen coordinates.
	fn moving_columns(
		&self,
		next: &Self,
		rows: Range<usize>,
		body: usize,
		width: usize,
	) -> Option<Range<usize>> {
		let moving =
			|&x: &usize| rows.clone().any(|y| !similar(&self.row(y)[x], &next.row(y)[x], 8));
		let first = (0..body).find(moving)?;
		let last = (first..body).rfind(moving)?;
		let sample = |i: usize| (2 * i + 1) * self.width / (2 * self.columns);
		let left = if first == 0 { 0 } else { sample(first) };
		let right = if last + 1 == body { width } else { sample(last) + 1 };

		Some(left..right)
	}
}

#[derive(Clone, Copy, Default)]
struct Support {
	count: u32,
	first: usize,
	last: usize,
}
impl Support {
	fn add(&mut self, y: usize) {
		if self.count == 0 {
			self.first = y;
		}

		self.count += 1;
		self.last = y;
	}
}

pub(super) enum Motion {
	Down { rows: u32, replace: u32 },
	Up { rows: u32 },
	Stationary,
	Gap,
	Uncertain,
}

fn similar(a: &[u8; 3], b: &[u8; 3], tolerance: u8) -> bool {
	a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= tolerance)
}

// An overlay can interrupt an otherwise exact match. Tolerate only localized,
// solid patches with a separate clean seam. Scattered text differences, even
// between the sampled columns, must not join unrelated rows of a table.
fn verified_seam(
	previous: &[u8],
	frame: &RgbaImage,
	old: usize,
	new: usize,
	count: usize,
	columns: Range<usize>,
	support: u32,
) -> Option<usize> {
	let stride = frame.width() as usize * 4;
	let a = &previous[old * stride..(old + count) * stride];
	let b = &frame.as_raw()[new * stride..(new + count) * stride];

	if a == b {
		return Some(0);
	}

	// A stationary outline or icon remains at the same screen coordinates.
	// Ignore flat backgrounds since they also surround changing text.
	let fixed = |x: usize, y: usize| {
		let start = y * stride + x.saturating_sub(2) * 4;
		let end = y * stride + ((x + 3) * 4).min(stride);
		let patch = &previous[start..end];

		patch == &frame.as_raw()[start..end]
			&& patch.as_chunks::<4>().0.iter().any(|p| p != &patch[..4])
	};
	let bytes = columns.start * 4..columns.end * 4;
	let budget = columns.len() * count / 10;
	let mut changed_pixels = 0;
	let mut fixed_pixels = 0;
	let mut wide_rows = 0;
	let mut clean = 0;
	let mut longest = 0..0;

	for (y, (a, b)) in a.chunks_exact(stride).zip(b.chunks_exact(stride)).enumerate() {
		let (a, b) = (&a[bytes.clone()], &b[bytes.clone()]);
		let mut changed = 0;
		let mut adjacent = 0;
		let mut wide = false;

		if a != b {
			for (i, (p, q)) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).enumerate() {
				if p.iter().zip(q).any(|(a, b)| a.abs_diff(*b) > 5) {
					let x = columns.start + i;

					changed += 1;
					adjacent += 1;
					wide |= adjacent >= 12;

					if !wide {
						fixed_pixels += usize::from(fixed(x, old + y) || fixed(x, new + y));
					}
				} else {
					adjacent = 0;
				}
			}
		}
		if changed > 0 {
			changed_pixels += changed;
			wide_rows += usize::from(wide);
			clean = 0;

			if support < 12 || changed_pixels > budget {
				return None;
			}
		} else {
			clean += 1;

			if clean > longest.len() {
				longest = y + 1 - clean..y + 1;
			}
		}
	}

	// A solid button has contiguous changed pixels. For thin outlines,
	// require stable detail at the original screen position instead.
	let control = wide_rows >= 2 || fixed_pixels * 10 >= changed_pixels;
	let clean_seam = longest.len() >= 32 && longest.len() * 6 >= count;

	(longest.len() == count || (control && clean_seam)).then_some(longest.start)
}

// A scrollbar thumb has a solid vertical edge with a contrasting track.
// Keep narrow text and arbitrary changes at the right edge in the pixel check.
fn body_width(image: &RgbaImage) -> usize {
	let width = image.width() as usize;
	let gutter = (width / 16).min(32);
	let mut runs = [0; 32];

	for line in image.as_raw().chunks_exact(width * 4).step_by(4) {
		let color = |x: usize| [line[4 * x], line[4 * x + 1], line[4 * x + 2]];

		for (i, run) in runs.iter_mut().enumerate().take(gutter.saturating_sub(5)) {
			let x = width - gutter + i;
			let fill = color(x + 2);

			if !similar(&color(x), &fill, 12)
				&& similar(&color(x + 4), &fill, 4)
				&& !similar(&color(width - 1), &fill, 12)
			{
				*run += 1;

				if *run == 5 {
					return x + 1;
				}
			} else {
				*run = 0;
			}
		}
	}

	width
}
