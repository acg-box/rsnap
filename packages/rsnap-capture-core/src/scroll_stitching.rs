//! Scroll stitching API for Rust hosts.

mod registration;

use std::ops::Range;
use std::{mem, sync::Arc};

use color_eyre::eyre::{self, Result};
use image::RgbaImage;

use self::registration::{Motion, Samples};
use crate::RgbaExportImage;

/// Registers viewports against the last committed position.
pub struct ScrollStitchSession {
	reference: Samples,
	overlap_missing: bool,
	export: Arc<RgbaExportImage>,
	preview: RgbaImage,
	viewport_height: u32,
	history: Vec<Append>,
}
impl ScrollStitchSession {
	/// Takes ownership of the first viewport and creates the preview.
	pub fn new(frame: RgbaImage, preview_width_px: u32) -> Result<Self> {
		eyre::ensure!(frame.width() > 0 && frame.height() > 0, "Empty scroll viewport.");

		let width = preview_width_px.clamp(1, frame.width());
		let height = scaled_height(frame.height(), width, frame.width());
		let preview = RgbaImage::from_raw(width, height, preview_rows(&frame, width, 0..height, 0))
			.expect("initial preview rows");

		Ok(Self {
			reference: Samples::new(&frame),
			overlap_missing: false,
			viewport_height: frame.height(),
			export: Arc::new(RgbaExportImage::from_image(frame)),
			preview,
			history: Vec::new(),
		})
	}

	/// Commits only a verified overlap with the current frontier.
	pub fn observe(&mut self, frame: RgbaImage) -> Result<ScrollStitchObserveOutcome> {
		eyre::ensure!(
			frame.dimensions() == (self.export.width(), self.viewport_height),
			"Scroll viewport dimensions changed."
		);

		let next = Samples::new(&frame);
		let previous_gap = self.overlap_missing;
		let stride = frame.width() as usize * 4;
		let frontier = (self.export.height() - frame.height()) as usize * stride;
		// Sparse samples propose shifts. Verify the whole overlap so a changed
		// digit between sample columns cannot join unrelated rows in a table.
		let motion = self.reference.motion_to(&next, |old, new, count| {
			let old = frontier + old * stride;
			let new = new * stride;
			let bytes = count * stride;
			let a = &self.export.as_raw()[old..old + bytes];
			let b = &frame.as_raw()[new..new + bytes];

			a == b || a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 2)
		});

		match motion {
			Motion::Gap => self.overlap_missing = true,
			Motion::Uncertain => {},
			_ => self.overlap_missing = false,
		}

		let (growth, replace) = match motion {
			Motion::Down { rows, replace } => (rows, replace),
			Motion::Up => return Ok(ScrollStitchObserveOutcome::UnsupportedDirection),
			_ => return Ok(ScrollStitchObserveOutcome::NoChange),
		};
		let width = frame.width();
		let height = self.export.height();
		let final_height =
			height.checked_add(growth).ok_or_else(|| eyre::eyre!("Scroll image is too tall."))?;
		let mut keep = height - replace;
		let mut start = frame.height() - replace - growth;
		// Extend the trusted seam only over identical full-width rows. A small
		// footer or scrollbar between sampled columns still gets replaced exactly.
		let equal = self.export.as_raw()[keep as usize * stride..]
			.chunks_exact(stride)
			.zip(frame.as_raw()[start as usize * stride..].chunks_exact(stride))
			.take_while(|(a, b)| a == b)
			.count() as u32;

		keep += equal;
		start += equal;

		let pw = self.preview.width();
		let ph = self.preview.height();
		// Anchor the preview sample grid to document rows. Tiny consecutive scrolls
		// produce the same preview as a single large scroll.
		let preview_keep = scaled_height(keep, pw, width).min(ph);
		let final_ph = scaled_height(final_height, pw, width);
		let preview_suffix =
			preview_rows(&frame, pw, preview_keep..final_ph, final_height - frame.height());
		let preview_tail = splice(&mut self.preview, preview_keep, final_ph, &preview_suffix);
		let export = Arc::make_mut(&mut self.export);
		let tail = splice(
			export.as_image_mut(),
			keep,
			final_height,
			&frame.as_raw()[start as usize * width as usize * 4..],
		);

		self.history.push(Append {
			previous_gap,
			reference: mem::replace(&mut self.reference, next),
			height: keep,
			tail,
			preview_height: preview_keep,
			preview_tail,
		});

		Ok(ScrollStitchObserveOutcome::Committed { growth_rows: growth })
	}

	/// Whether a substantially different viewport lacks a verified overlap.
	pub fn overlap_missing(&self) -> bool {
		self.overlap_missing
	}

	/// Number of rows replaced at the previous output seam. Native HDR uses the same cut.
	#[must_use]
	pub fn last_replaced_rows(&self) -> u32 {
		self.history
			.last()
			.map_or(0, |a| (a.tail.len() / (self.export.width() as usize * 4)) as u32)
	}

	/// Release rollback data after the host accepts a commit in all output formats.
	pub fn discard_undo_history(&mut self) {
		self.history.clear();
	}

	/// Borrows the current preview without copying pixels.
	pub fn preview(&self) -> &RgbaImage {
		&self.preview
	}

	/// Borrows the committed export without copying pixels.
	pub fn export(&self) -> &RgbaImage {
		self.export.as_image()
	}

	/// Shares the current export without modifying previous snapshots.
	#[must_use]
	pub fn export_snapshot(&self) -> Arc<RgbaExportImage> {
		self.export.clone()
	}

	/// Returns the current committed viewport top offset in pixels.
	#[must_use]
	pub fn current_viewport_top_y(&self) -> i32 {
		i32::try_from(self.export.height() - self.viewport_height).unwrap_or(i32::MAX)
	}

	/// Reverts the last committed append, when one exists.
	#[must_use]
	pub fn undo_last_append(&mut self) -> bool {
		let Some(last) = self.history.pop() else {
			return false;
		};

		self.reference = last.reference;
		self.overlap_missing = last.previous_gap;

		restore(Arc::make_mut(&mut self.export).as_image_mut(), last.height, &last.tail);
		restore(&mut self.preview, last.preview_height, &last.preview_tail);

		true
	}
}

struct Append {
	previous_gap: bool,
	reference: Samples,
	height: u32,
	tail: Vec<u8>,
	preview_height: u32,
	preview_tail: Vec<u8>,
}

/// Result of observing one candidate scroll-capture frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScrollStitchObserveOutcome {
	/// The candidate did not change the committed stitched image.
	NoChange,
	/// Downward growth was committed.
	Committed {
		/// Number of appended pixel rows.
		growth_rows: u32,
	},
	/// The candidate proved motion in a direction that this wrapper does not append.
	UnsupportedDirection,
}

/// Horizontal sample positions for scroll registration and capture-change detection.
/// Keep small glyphs visible even across a wide desktop selection.
pub fn scroll_sample_columns(width: usize) -> impl ExactSizeIterator<Item = usize> {
	let count = width.div_ceil(48).max(8) * 8;

	(0..count).map(move |i| (2 * i + 1) * width / (2 * count))
}

fn preview_rows(frame: &RgbaImage, width: u32, rows: Range<u32>, viewport_top: u32) -> Vec<u8> {
	let mut bytes = Vec::with_capacity(rows.len() * width as usize * 4);

	for py in rows {
		let doc_y = (u64::from(py) * u64::from(frame.width()) / u64::from(width)) as u32;
		let y = doc_y - viewport_top;

		for px in 0..width {
			let x = ((2 * u64::from(px) + 1) * u64::from(frame.width()) / (2 * u64::from(width)))
				as u32;

			bytes.extend_from_slice(&frame.get_pixel(x, y).0);
		}
	}

	bytes
}

fn scaled_height(rows: u32, preview_width: u32, width: u32) -> u32 {
	(u64::from(rows) * u64::from(preview_width)).div_ceil(u64::from(width)) as u32
}

fn splice(image: &mut RgbaImage, keep: u32, height: u32, suffix: &[u8]) -> Vec<u8> {
	let width = image.width();
	let mut bytes = mem::take(image).into_raw();
	let offset = keep as usize * width as usize * 4;
	let tail = bytes[offset..].to_vec();

	bytes.truncate(offset);
	bytes.extend_from_slice(suffix);

	*image = RgbaImage::from_raw(width, height, bytes).expect("row-aligned scroll splice");

	tail
}

fn restore(image: &mut RgbaImage, keep: u32, tail: &[u8]) {
	let width = image.width();
	let height = keep + (tail.len() / (width as usize * 4)) as u32;
	let mut bytes = mem::take(image).into_raw();

	bytes.truncate(keep as usize * width as usize * 4);
	bytes.extend_from_slice(tail);

	*image = RgbaImage::from_raw(width, height, bytes).expect("row-aligned scroll restore");
}

#[cfg(test)]
mod tests {
	use font8x8::{BASIC_FONTS, UnicodeFonts as _};
	use image::{Rgba, RgbaImage, imageops};

	use crate::{ScrollStitchObserveOutcome, ScrollStitchSession};

	fn page(w: u32, h: u32) -> RgbaImage {
		RgbaImage::from_fn(w, h, |x, y| {
			let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519);

			Rgba([(v >> 17) as u8, (v >> 11) as u8, (v >> 21) as u8, 255])
		})
	}
	fn viewport(doc: &RgbaImage, offset: u32, height: u32, chrome: u32) -> RgbaImage {
		let mut image = imageops::crop_imm(doc, 0, offset, doc.width(), height).to_image();

		for y in 0..chrome {
			for x in 0..doc.width() {
				image.put_pixel(x, y, Rgba([32, y as u8, 32, 255]));
				image.put_pixel(x, height - 1 - y, Rgba([64, y as u8, 64, 255]));
			}
		}

		image
	}
	#[test]
	fn fast_scroll_splices_between_fixed_bars_without_tearing() {
		let doc = page(192, 700);
		let mut stitch = ScrollStitchSession::new(viewport(&doc, 0, 160, 12), 64).unwrap();

		for (from, to) in [(0, 99), (99, 104), (104, 211), (211, 265)] {
			assert_eq!(
				stitch.observe(viewport(&doc, to, 160, 12)).unwrap(),
				ScrollStitchObserveOutcome::Committed { growth_rows: to - from }
			);
			assert_eq!(
				stitch.export().as_raw(),
				viewport(&doc, 0, to + 160, 12).as_raw(),
				"seam at {to}"
			);
		}

		let frozen = stitch.export_snapshot();

		assert!(stitch.undo_last_append());
		assert_eq!(stitch.export().as_raw(), viewport(&doc, 0, 371, 12).as_raw());
		assert_eq!(frozen.height(), 425);
	}
	#[test]
	fn repetitive_list_rows_use_text_to_disambiguate_fast_motion() {
		let mut doc = RgbaImage::from_pixel(400, 1_600, Rgba([250, 250, 250, 255]));

		for line in 0..65_usize {
			let label = format!("Library  Item {:04}  Group {:03}", line, line * 17);

			for (i, c) in label.chars().enumerate() {
				for (y, bits) in BASIC_FONTS.get(c).unwrap().iter().enumerate() {
					for x in 0..8 {
						if bits & (1 << x) != 0 {
							doc.put_pixel(
								(10 + i * 8 + x) as u32,
								(line * 24 + 6 + y) as u32,
								Rgba([32, 32, 32, 255]),
							);
						}
					}
				}
			}
		}

		let mut session = ScrollStitchSession::new(viewport(&doc, 0, 320, 15), 87).unwrap();

		for far_offset in [700, 845, 968, 1_180] {
			let outcome = session.observe(viewport(&doc, far_offset, 320, 15)).unwrap();

			assert!(
				!matches!(outcome, ScrollStitchObserveOutcome::Committed { .. }),
				"fabricated overlap at {far_offset}"
			);
		}

		let mut previous = 0;

		for y in [209, 215, 432, 549] {
			assert_eq!(
				session.observe(viewport(&doc, y, 320, 15)).unwrap(),
				ScrollStitchObserveOutcome::Committed { growth_rows: y - previous }
			);
			assert!(session.export() == &viewport(&doc, 0, 320 + y, 15));

			previous = y;
		}

		let expected = ScrollStitchSession::new(session.export().clone(), 87).unwrap();

		assert_eq!(session.preview(), expected.preview());
	}

	#[test]
	fn conflicting_text_between_sample_columns_invalidates_the_overlap() {
		let doc = page(1_440, 600);
		let initial = viewport(&doc, 0, 240, 10);
		let mut next = viewport(&doc, 79, 240, 10);
		let mut session = ScrollStitchSession::new(initial.clone(), 96).unwrap();

		for y in 40..52 {
			next.put_pixel(0, y, Rgba([255, 255, 255, 255]));
		}

		assert_eq!(session.observe(next).unwrap(), ScrollStitchObserveOutcome::NoChange);
		assert_eq!(session.export(), &initial);
		assert_eq!(
			session.observe(viewport(&doc, 79, 240, 10)).unwrap(),
			ScrollStitchObserveOutcome::Committed { growth_rows: 79 }
		);
	}

	#[test]
	fn indistinguishable_periodic_content_does_not_grow() {
		let period = page(160, 18);
		let frame =
			|top: u32| RgbaImage::from_fn(160, 220, |x, y| *period.get_pixel(x, (top + y) % 18));
		let mut session = ScrollStitchSession::new(frame(0), 48).unwrap();

		assert_eq!(session.observe(frame(50)).unwrap(), ScrollStitchObserveOutcome::NoChange);
		assert_eq!(session.export().dimensions(), (160, 220));
	}

	#[test]
	fn local_animation_does_not_report_missing_overlap() {
		let initial = page(160, 128);
		let mut stitch = ScrollStitchSession::new(initial.clone(), 48).unwrap();
		let mut next = initial.clone();

		for y in 46..72 {
			for x in 30..75 {
				next.put_pixel(x, y, Rgba([27, 56, 91, 255]));
			}
		}

		assert_eq!(stitch.observe(next).unwrap(), ScrollStitchObserveOutcome::NoChange);
		assert!(!stitch.overlap_missing());
		assert_eq!(stitch.export(), &initial);
	}

	#[test]
	fn missing_overlap_and_reverse_motion_cannot_invent_rows() {
		let doc = page(160, 900);
		let mut stitch = ScrollStitchSession::new(viewport(&doc, 50, 128, 0), 48).unwrap();

		for (position, gap) in [(450, true), (475, true), (40, false), (450, true), (50, false)] {
			let result = stitch.observe(viewport(&doc, position, 128, 0)).unwrap();

			assert!(!matches!(result, ScrollStitchObserveOutcome::Committed { .. }));
			assert_eq!(stitch.overlap_missing(), gap, "viewport at {position}");
		}

		assert_eq!(
			stitch.observe(viewport(&doc, 136, 128, 0)).unwrap(),
			ScrollStitchObserveOutcome::Committed { growth_rows: 86 }
		);
		assert_eq!(stitch.export().as_raw(), viewport(&doc, 50, 214, 0).as_raw());
	}
}
