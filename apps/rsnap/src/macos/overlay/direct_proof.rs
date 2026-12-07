//! Admit only pixels clear of Rsnap in the captured scene.

use std::array;
use std::{
	collections::VecDeque,
	hash::{BuildHasher as _, RandomState},
};

use rsnap_capture_core::{BgraFrameView, RectPoints};

pub(in crate::macos) const WITNESS_WIDTH: u32 = 7;
pub(in crate::macos) const WITNESS_HEIGHT: u32 = 4;
pub(in crate::macos) const WITNESS_PALETTE: [u8; 4] = [30, 44, 58, 72];

const HISTORY: usize = 32;
const CELLS: usize = WITNESS_WIDTH as usize * WITNESS_HEIGHT as usize;
const DIGITS: usize = CELLS - WITNESS_PALETTE.len();

/// The device-aligned, opaque grayscale receipt rendered with a capture pose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::macos) struct Witness {
	pub origin: (u32, u32),
	pub tones: [u8; CELLS],
}
impl Witness {
	fn bounds(self) -> RectPoints {
		RectPoints::new(self.origin.0, self.origin.1, WITNESS_WIDTH, WITNESS_HEIGHT)
	}
}

/// A painted bounding box with a certified transparent center.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::macos) struct HollowRing {
	pub bounds: RectPoints,
	pub center: RectPoints,
}

/// Keeps recent layer transactions until their exact painted receipt is observed.
pub(in crate::macos) struct DirectProof {
	display: RectPoints,
	key: RandomState,
	serial: u64,
	entries: VecDeque<Entry>,
}
impl DirectProof {
	pub fn new(width: u32, height: u32) -> Self {
		Self {
			display: RectPoints::new(0, 0, width, height),
			key: RandomState::new(),
			serial: 0,
			entries: VecDeque::with_capacity(HISTORY),
		}
	}

	/// Record the geometry before painting this receipt alongside its layers.
	pub fn record(
		&mut self,
		origin: (u32, u32),
		clear: [Option<RectPoints>; 2],
		blocked: Option<RectPoints>,
		ring: Option<HollowRing>,
	) -> Option<Witness> {
		let scene = Scene { clear, blocked, ring };
		let bounds = RectPoints::new(origin.0, origin.1, WITNESS_WIDTH, WITNESS_HEIGHT);

		if !contains(self.display, bounds)
			|| clear.into_iter().flatten().chain(blocked).any(|area| !contains(self.display, area))
			|| scene.ring.is_some_and(|ring| {
				!contains(self.display, ring.bounds) || !contains(ring.bounds, ring.center)
			}) {
			return None;
		}

		if let Some(previous) = self.entries.back()
			&& previous.witness.origin == origin
			&& previous.scene == scene
		{
			return Some(previous.witness);
		}

		self.serial += 1;

		let geometry = |r: RectPoints| (r.x, r.y, r.width, r.height);
		let word = self.key.hash_one((
			self.serial,
			geometry(bounds),
			scene.clear.map(|item| item.map(geometry)),
			scene.blocked.map(geometry),
			scene.ring.map(|ring| (geometry(ring.bounds), geometry(ring.center))),
		)) & ((1_u64 << (2 * DIGITS)) - 1);
		let tones = array::from_fn(|i| {
			if i < WITNESS_PALETTE.len() {
				i as u8
			} else {
				(word >> ((i - WITNESS_PALETTE.len()) * 2) & 3) as u8
			}
		});
		let witness = Witness { origin, tones };

		if self.entries.len() == HISTORY {
			self.entries.pop_front();
		}

		self.entries.push_back(Entry { witness, scene, word });

		Some(witness)
	}

	/// Old receipts remain eligible only within the same visual state.
	pub fn clear(&mut self) {
		self.entries.clear();
	}

	/// Verify the clamped footprint in the very buffer used to read the sample.
	pub fn permits(&self, frame: BgraFrameView<'_>, point: (u32, u32), side: u32) -> bool {
		if frame.width != self.display.width
			|| frame.height != self.display.height
			|| !frame.is_valid()
		{
			return false;
		}

		let Some(footprint) = sample_footprint((frame.width, frame.height), point, side) else {
			return false;
		};
		let mut matched = None;

		// Most poses share a receipt site. Read it once, including during motion,
		// but continue to reject a buffer with evidence of two different poses.
		for (index, entry) in self.entries.iter().enumerate().rev() {
			let bounds = entry.witness.bounds();

			if self
				.entries
				.iter()
				.skip(index + 1)
				.any(|item| item.witness.origin == entry.witness.origin)
			{
				continue;
			}

			let Some(word) = read_word(frame, bounds) else { continue };

			for candidate in &self.entries {
				if candidate.witness.origin == entry.witness.origin
					&& candidate.word == word
					&& matched.replace(candidate).is_some()
				{
					return false;
				}
			}
		}

		matched.is_some_and(|entry| entry.permits(footprint))
	}
}

/// Screen-space guarantees of one visual transaction, in physical pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Scene {
	clear: [Option<RectPoints>; 2],
	blocked: Option<RectPoints>,
	ring: Option<HollowRing>,
}

struct Entry {
	witness: Witness,
	scene: Scene,
	word: u64,
}
impl Entry {
	fn permits(&self, footprint: RectPoints) -> bool {
		self.scene.clear.iter().flatten().any(|area| contains(*area, footprint))
			&& intersection(self.witness.bounds(), footprint).is_empty()
			&& self.scene.blocked.is_none_or(|area| intersection(area, footprint).is_empty())
			&& self.scene.ring.is_none_or(|ring| {
				let overlap = intersection(ring.bounds, footprint);

				overlap.is_empty() || contains(ring.center, overlap)
			})
	}
}

/// Clamping replicates display-edge pixels in the output, so it needs only
/// the distinct physical pixels that are inside the source image.
pub(in crate::macos) fn sample_footprint(
	size: (u32, u32),
	point: (u32, u32),
	side: u32,
) -> Option<RectPoints> {
	if side == 0 || point.0 >= size.0 || point.1 >= size.1 {
		return None;
	}

	let before = side / 2;
	let after = side - before;
	let x = point.0.saturating_sub(before);
	let y = point.1.saturating_sub(before);
	let right = point.0.saturating_add(after).min(size.0);
	let bottom = point.1.saturating_add(after).min(size.1);

	Some(RectPoints::new(x, y, right - x, bottom - y))
}

fn contains(outer: RectPoints, inner: RectPoints) -> bool {
	!inner.is_empty()
		&& inner.x >= outer.x
		&& inner.y >= outer.y
		&& inner.x.checked_add(inner.width).is_some_and(|right| right <= outer.x + outer.width)
		&& inner.y.checked_add(inner.height).is_some_and(|bottom| bottom <= outer.y + outer.height)
}

fn intersection(a: RectPoints, b: RectPoints) -> RectPoints {
	let x = a.x.max(b.x);
	let y = a.y.max(b.y);
	let right = (a.x + a.width).min(b.x + b.width);
	let bottom = (a.y + a.height).min(b.y + b.height);

	RectPoints::new(x, y, right.saturating_sub(x), bottom.saturating_sub(y))
}

fn read_word(frame: BgraFrameView<'_>, bounds: RectPoints) -> Option<u64> {
	let mut cells = (0..CELLS).map(|i| {
		let y = bounds.y as usize + i / WITNESS_WIDTH as usize;
		let x = bounds.x as usize + i % WITNESS_WIDTH as usize;
		let offset = y * frame.bytes_per_row + 4 * x;

		<[u8; 4]>::try_from(frame.bytes.get(offset..offset + 4)?).ok()
	});
	let palette = [cells.next()??, cells.next()??, cells.next()??, cells.next()??];

	if !palette.windows(2).all(|pair| {
		pair[0][3] == 255
			&& pair[1][3] == 255
			&& (0..3).all(|c| pair[1][c].saturating_sub(pair[0][c]) >= 3)
	}) {
		return None;
	}

	cells.enumerate().try_fold(0, |word, (at, cell)| {
		let pixel = cell?;
		let value = palette.iter().position(|pilot| *pilot == pixel)? as u64;

		Some(word | value << (2 * at))
	})
}

#[cfg(test)]
mod tests {
	use crate::macos::overlay::direct_proof::{
		self, DirectProof, HollowRing, WITNESS_PALETTE, WITNESS_WIDTH, Witness,
	};
	use rsnap_capture_core::{BgraFrameView, RectPoints};

	const WIDTH: u32 = 128;
	const HEIGHT: u32 = 96;
	const STRIDE: usize = 4 * WIDTH as usize + 8;
	const DISPLAY: RectPoints = RectPoints::new(0, 0, WIDTH, HEIGHT);
	const OPEN: [Option<RectPoints>; 2] = [Some(DISPLAY), None];

	fn frame(bytes: &[u8]) -> BgraFrameView<'_> {
		BgraFrameView { width: WIDTH, height: HEIGHT, bytes_per_row: STRIDE, bytes }
	}

	fn paint(bytes: &mut [u8], witness: Witness) {
		for (i, level) in witness.tones.into_iter().enumerate() {
			let tone = WITNESS_PALETTE[level as usize];
			let x = witness.origin.0 as usize + i % WITNESS_WIDTH as usize;
			let y = witness.origin.1 as usize + i / WITNESS_WIDTH as usize;
			let at = y * STRIDE + 4 * x;

			bytes[at..at + 4].copy_from_slice(&[tone, tone, tone, 255]);
		}
	}

	#[test]
	fn large_jump_rejects_the_previous_glass_location() {
		let mut proof = DirectProof::new(WIDTH, HEIGHT);
		let first = proof
			.record((2, 2), OPEN, Some(RectPoints::new(70, 28, 25, 36)), None)
			.expect("first pose");
		let second = proof.record((59, 25), OPEN, None, None).expect("jump pose");
		let mut bytes = vec![0; STRIDE * HEIGHT as usize];

		paint(&mut bytes, first);

		assert!(proof.permits(frame(&bytes), (12, 18), 9));
		assert!(!proof.permits(frame(&bytes), (74, 35), 9));
		assert!(!proof.permits(frame(&bytes), (66, 35), 9));

		bytes.fill(0);

		paint(&mut bytes, second);

		assert!(proof.permits(frame(&bytes), (74, 35), 9));
	}

	#[test]
	fn corners_require_only_the_physical_pixels_that_the_loupe_replicates() {
		let cases = [
			((0, 0), RectPoints::new(0, 0, 5, 5)),
			((WIDTH - 1, 0), RectPoints::new(WIDTH - 5, 0, 5, 5)),
			((0, HEIGHT - 1), RectPoints::new(0, HEIGHT - 5, 5, 5)),
			((WIDTH - 1, HEIGHT - 1), RectPoints::new(WIDTH - 5, HEIGHT - 5, 5, 5)),
		];

		for (point, clear) in cases {
			assert_eq!(direct_proof::sample_footprint((WIDTH, HEIGHT), point, 9), Some(clear));

			let mut proof = DirectProof::new(WIDTH, HEIGHT);
			let witness =
				proof.record((20, 20), [Some(clear), None], None, None).expect("edge pose");
			let mut bytes = vec![0; STRIDE * HEIGHT as usize];

			paint(&mut bytes, witness);

			assert!(proof.permits(frame(&bytes), point, 9));
		}
	}

	#[test]
	fn reuses_identical_geometry_and_rejects_a_footprint_spanning_two_clear_regions() {
		let mut proof = DirectProof::new(WIDTH, HEIGHT);
		let clear = [Some(RectPoints::new(30, 30, 10, 20)), Some(RectPoints::new(40, 30, 10, 20))];
		let witness = proof.record((20, 20), clear, None, None).expect("clear pose");

		assert_eq!(proof.record((20, 20), clear, None, None), Some(witness));

		let mut bytes = vec![0; STRIDE * HEIGHT as usize];

		paint(&mut bytes, witness);

		assert!(proof.permits(frame(&bytes), (44, 39), 9));
		assert!(!proof.permits(frame(&bytes), (40, 39), 9));
	}

	#[test]
	fn refuses_own_paint_outside_the_hole_and_any_ambiguous_receipt() {
		let mut proof = DirectProof::new(WIDTH, HEIGHT);
		let first = proof
			.record(
				(20, 20),
				OPEN,
				None,
				Some(HollowRing {
					bounds: RectPoints::new(38, 38, 25, 25),
					center: RectPoints::new(46, 46, 9, 9),
				}),
			)
			.expect("ring pose");
		let second = proof.record((40, 20), OPEN, None, None).expect("next pose");
		let mut bytes = vec![0; STRIDE * HEIGHT as usize];

		paint(&mut bytes, first);

		assert!(proof.permits(frame(&bytes), (50, 50), 9));
		assert!(!proof.permits(frame(&bytes), (51, 50), 9));
		assert!(!proof.permits(frame(&bytes), (20, 20), 1));

		paint(&mut bytes, second);

		assert!(!proof.permits(frame(&bytes), (50, 50), 9));

		proof.clear();

		assert!(!proof.permits(frame(&bytes), (50, 50), 9));
	}
}
