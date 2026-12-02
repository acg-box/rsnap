//! Use distinctive row patterns to propose motion, then verify a continuous overlap.
use std::cmp::Reverse;
use std::collections::HashMap;

use image::RgbaImage;

const BAND: usize = 8;

pub(super) struct Samples {
	pixels: Vec<[u8; 3]>,
	columns: usize,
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

		Self { pixels, columns }
	}
	fn row(&self, y: usize) -> &[[u8; 3]] {
		&self.pixels[y * self.columns..(y + 1) * self.columns]
	}
	fn anchors(&self) -> impl Iterator<Item = ((usize, u64), usize)> + '_ {
		let height = self.pixels.len() / self.columns;

		(0..height.saturating_sub(2)).flat_map(move |y| {
			let rows = [self.row(y), self.row(y + 1), self.row(y + 2)];

			(0..self.columns / BAND).filter_map(move |band| {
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
						let [r, g, b] = pixel.map(|c| u64::from(c >> 3));

						hash = (hash ^ (r << 10 | g << 5 | b)).wrapping_mul(0x100000001b3);
					}
				}

				Some(((band, hash), y + 1))
			})
		})
	}

	pub(super) fn motion_to(
		&self,
		next: &Self,
		pixels_agree: impl Fn(usize, usize, usize) -> bool,
	) -> Motion {
		if self.pixels == next.pixels {
			return Motion::Stationary;
		}

		let h = self.pixels.len() / self.columns;
		let mut index = HashMap::new();

		for (key, y) in self.anchors() {
			index.entry(key).and_modify(|pos| *pos = None).or_insert(Some(y));
		}

		let mut votes = vec![0_u32; 2 * h + 1];

		for (key, y) in next.anchors() {
			if let Some(&Some(old)) = index.get(&key)
				&& old != y
			{
				votes[h + old - y] += 1;
			}
		}

		// A repeated list layout can give the wrong offset more anchor votes.
		// Rank plausible offsets by agreement over the whole moving body.
		let mut candidates: Vec<_> =
			votes.into_iter().enumerate().filter(|(_, n)| *n >= 4).collect();

		candidates.sort_unstable_by_key(|(_, n)| Reverse(*n));

		let moving_row = |y: usize| {
			self.row(y).iter().zip(next.row(y)).filter(|(a, b)| !similar(a, b, 8)).nth(1).is_some()
		};
		let Some(top) = (0..h).find(|y| moving_row(*y)) else {
			return Motion::Stationary;
		};
		let bottom = (top..h).rfind(|y| moving_row(*y)).unwrap_or(top) + 1;
		let columns: Vec<_> = (0..self.columns)
			.filter(|&x| (top..bottom).any(|y| !similar(&self.row(y)[x], &next.row(y)[x], 8)))
			.collect();
		let mut matches = Vec::new();

		for (peak, votes) in candidates.into_iter().take(8) {
			let shift = peak.abs_diff(h);
			let (before, after) = if peak > h { (self, next) } else { (next, self) };

			if let Some((error, seam)) = verified_seam(before, after, shift, top, bottom, &columns)
			{
				let (a, b) = if peak > h { (top + shift, top) } else { (top, top + shift) };

				if !pixels_agree(a, b, bottom - top - shift) {
					continue;
				}

				matches.push((error, Reverse(votes), peak, seam));
			}
		}

		matches.sort_unstable();

		let unmatched = || {
			// Local animations and blinking carets are not evidence of a scroll jump.
			let changed = (0..4)
				.filter(|band| {
					(band * h / 4..(band + 1) * h / 4).filter(|&y| moving_row(y)).nth(1).is_some()
				})
				.count();

			if changed >= 3 { Motion::Gap } else { Motion::Uncertain }
		};
		let Some(&(error, Reverse(votes), peak, seam)) = matches.first() else {
			return unmatched();
		};

		if matches.iter().skip(1).any(|(runner, support, _, _)| {
			*runner == error || (*runner <= error + 10 && support.0 * 2 >= votes)
		}) {
			return unmatched();
		}
		if peak < h {
			return Motion::Up;
		}

		let shift = peak - h;

		Motion::Down { rows: shift as u32, replace: (h - shift - seam) as u32 }
	}
}

pub(super) enum Motion {
	Down { rows: u32, replace: u32 },
	Up,
	Stationary,
	Gap,
	Uncertain,
}

fn similar(a: &[u8; 3], b: &[u8; 3], tolerance: u8) -> bool {
	a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= tolerance)
}

fn verified_seam(
	before: &Samples,
	after: &Samples,
	shift: usize,
	top: usize,
	bottom: usize,
	columns: &[usize],
) -> Option<(u32, usize)> {
	let end = bottom.checked_sub(shift)?;

	if end < top + 8 {
		return None;
	}

	let mut errors = 0_u64;
	let mut signal = 0_u64;
	let mut agreeing_rows = Vec::new();

	for y in top..end {
		let row = after.row(y);
		let aligned = before.row(y + shift);
		let stationary = before.row(y);
		let mut mismatch = 0;
		let mut changed = 0;

		for &i in columns {
			mismatch += u32::from(!similar(&row[i], &aligned[i], 5));
			changed += u32::from(!similar(&row[i], &stationary[i], 8));
		}

		errors += u64::from(mismatch);
		signal += u64::from(changed);

		if mismatch <= 2 && changed > mismatch && changed >= 2 {
			agreeing_rows.push(y);
		}
	}

	// Judge residual differences relative to the pixels that actually moved.
	// In a sparse list the unchanged white canvas provides no match evidence.
	if agreeing_rows.len() < 3 || errors * 32 > signal {
		return None;
	}

	Some(((1_000 * errors / signal) as u32, agreeing_rows[agreeing_rows.len() / 2] + 1))
}
