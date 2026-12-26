//! Scroll stitching API for Rust hosts.

mod registration;

use std::{mem, ops::Range, sync::Arc};

use color_eyre::eyre::{self, Result};
use image::{RgbaImage, imageops};

use self::registration::{Motion, Samples};
use crate::RgbaExportImage;

/// Tracks the visible viewport and verifies new rows against the end of the stored image.
pub struct ScrollStitchSession {
	reference: Samples,
	overlap_missing: bool,
	export: Arc<RgbaExportImage>,
	preview: RgbaImage,
	viewport_height: u32,
	rewind: Option<(u32, Samples)>,
	history: Vec<Append>,
}
impl ScrollStitchSession {
	/// Takes ownership of the first viewport and creates the preview.
	pub fn new(frame: RgbaImage, preview_width_px: u32) -> Result<Self> {
		eyre::ensure!(frame.width() > 0 && frame.height() > 0, "Empty scroll viewport.");

		let width = preview_width_px.clamp(1, frame.width());
		let height = preview_height(frame.height(), width, frame.width());
		let preview = RgbaImage::from_raw(width, height, preview_rows(&frame, width, 0..height, 0))
			.expect("initial preview rows");

		Ok(Self {
			reference: Samples::new(&frame),
			overlap_missing: false,
			viewport_height: frame.height(),
			rewind: None,
			export: Arc::new(RgbaExportImage::from_image(frame)),
			preview,
			history: Vec::new(),
		})
	}

	/// Check the original selection before applying its edits to a fresh first frame.
	#[must_use]
	pub fn matches_initial_viewport(&self, original: &RgbaImage) -> bool {
		self.export.height() == self.viewport_height
			&& self.export().dimensions() == original.dimensions()
			&& matches!(
				self.reference.motion_to(&Samples::new(original), self.export().as_raw(), original),
				Motion::Stationary
			)
	}

	/// Commits only a verified overlap with the current frontier.
	pub fn observe(&mut self, frame: RgbaImage) -> Result<ScrollStitchObserveOutcome> {
		eyre::ensure!(
			frame.dimensions() == (self.export.width(), self.viewport_height),
			"Scroll viewport dimensions changed."
		);

		let next = Samples::new(&frame);
		let previous_gap = self.overlap_missing;
		let frontier = self.export.height() - frame.height();
		let stride = frame.width() as usize * 4;
		let locate = |reference: &Samples, offset: u32| {
			let base = offset as usize * stride;

			reference.motion_to(&next, &self.export.as_raw()[base..], &frame)
		};
		let mut motion = if let Some((back, reference)) = &self.rewind
			&& frontier > 0
		{
			// A repeated section can also match the distant end of the page.
			// Follow the adjacent frame first. Only the frontier can prove growth.
			let back = (*back).min(frontier);

			match locate(reference, frontier - back) {
				Motion::Up { rows } => Motion::Up { rows: back.saturating_add(rows) },
				Motion::Down { rows, .. } if rows < back => Motion::Up { rows: back - rows },
				Motion::Stationary => Motion::Up { rows: back },
				_ => locate(&self.reference, frontier),
			}
		} else {
			locate(&self.reference, frontier)
		};

		if matches!(motion, Motion::Gap)
			&& let Some(top) = next.stored_top(self.export(), &frame)
		{
			motion = if top == frontier {
				Motion::Stationary
			} else {
				Motion::Up { rows: frontier - top }
			};
		}

		match motion {
			Motion::Gap => self.overlap_missing = true,
			Motion::Uncertain => {},
			_ => self.overlap_missing = false,
		}

		let (growth, replace) = match motion {
			Motion::Down { rows, replace } => (rows, replace),
			Motion::Up { rows } => {
				self.record_rewind(rows, frontier, next);

				return Ok(ScrollStitchObserveOutcome::UnsupportedDirection);
			},
			Motion::Stationary => {
				self.rewind = None;

				return Ok(ScrollStitchObserveOutcome::NoChange);
			},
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
		let preview_keep = preview_height(keep, pw, width).min(ph);
		let final_ph = preview_height(final_height, pw, width);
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
			previous_rewind: self.rewind.take(),
			reference: mem::replace(&mut self.reference, next),
			height: keep,
			tail,
			preview_height: preview_keep,
			preview_tail,
		});

		Ok(ScrollStitchObserveOutcome::Committed { growth_rows: growth })
	}

	fn record_rewind(&mut self, rows: u32, frontier: u32, next: Samples) {
		// Above the start there is no stored image to compare with the
		// incoming samples. Keep a reference to the first captured rows.
		let reference = if rows <= frontier || frontier == 0 {
			next
		} else if let Some((_, first)) = self.rewind.take().filter(|(back, _)| *back >= frontier) {
			first
		} else {
			let first =
				imageops::crop_imm(self.export(), 0, 0, self.export.width(), self.viewport_height);

			Samples::new(&first.to_image())
		};

		self.rewind = Some((rows, reference));
	}

	/// Whether a substantially different viewport lacks a verified overlap.
	pub fn overlap_missing(&self) -> bool {
		self.overlap_missing
	}

	/// Whether live screen points can be mapped into the stored page. A bounce
	/// above the first captured row must not place edits on the first viewport.
	#[must_use]
	pub fn viewport_aligned(&self) -> bool {
		!self.overlap_missing
			&& self
				.rewind
				.as_ref()
				.is_none_or(|(back, _)| *back <= self.export.height() - self.viewport_height)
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

	/// The verified end follows the page, even when the stored image extends past it.
	#[must_use]
	pub fn viewport_end(&self) -> u32 {
		self.export
			.height()
			.saturating_sub(self.rewind.as_ref().map_or(0, |(back, _)| *back))
			.max(self.viewport_height)
	}

	/// Keep the selected prefix, including all annotated rows. Leave the stored
	/// image and registration history intact so scrolling down can restore rows.
	#[must_use]
	pub fn selected_snapshot(&self, annotated_end: u32) -> Arc<RgbaExportImage> {
		let height = self.viewport_end().max(annotated_end);

		if height >= self.export.height() {
			return self.export_snapshot();
		}

		let prefix = imageops::crop_imm(self.export(), 0, 0, self.export.width(), height);

		Arc::new(RgbaExportImage::from_image(prefix.to_image()))
	}

	/// Returns the last verified viewport position within the stitched image.
	#[must_use]
	pub fn current_viewport_top_y(&self) -> i32 {
		i32::try_from(self.viewport_end() - self.viewport_height).unwrap_or(i32::MAX)
	}

	/// Reverts the last committed append, when one exists.
	#[must_use]
	pub fn undo_last_append(&mut self) -> bool {
		let Some(last) = self.history.pop() else {
			return false;
		};

		self.reference = last.reference;
		self.overlap_missing = last.previous_gap;
		self.rewind = last.previous_rewind;

		restore(Arc::make_mut(&mut self.export).as_image_mut(), last.height, &last.tail);
		restore(&mut self.preview, last.preview_height, &last.preview_tail);

		true
	}
}

struct Append {
	previous_gap: bool,
	previous_rewind: Option<(u32, Samples)>,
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

/// Count the thumbnail rows that sample the first `rows` of the full-width image.
#[must_use]
pub fn preview_height(rows: u32, preview_width: u32, width: u32) -> u32 {
	(u64::from(rows) * u64::from(preview_width)).div_ceil(u64::from(width)) as u32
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
	fn text_page() -> RgbaImage {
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

		doc
	}

	#[test]
	fn a_text_page_reconnects_after_a_jump_despite_the_fixed_toolbar_and_floating_actions() {
		let doc = text_page();
		let frame = |offset, phase: u8| {
			let mut frame = viewport(&doc, offset, 320, 24);

			for y in 0..320 {
				for x in 0..32 {
					frame.put_pixel(x, y, Rgba([60, y as u8, 120, 255]));
				}
			}
			for y in 6..14 {
				for x in 60..102 {
					frame.put_pixel(x, y, Rgba([phase, 64, 64, 255]));
				}
			}
			for y in 228..260_u32 {
				for x in 188..220_u32 {
					let radius = x.abs_diff(204).pow(2) + y.abs_diff(244).pow(2);

					if (14 * 14..15 * 15).contains(&radius) {
						frame.put_pixel(x, y, Rgba([28, 61, 186, 255]));
					}
				}
			}

			if phase > 100 {
				for y in 105..121 {
					for x in 254..300 {
						frame.put_pixel(x, y, Rgba([86, 100, 145, 255]));
					}
				}
			}

			frame
		};
		let mut session = ScrollStitchSession::new(frame(0, 0), 96).unwrap();

		for (from, to, phase) in [(0, 72, 130), (72, 118, 40), (118, 235, 210), (235, 268, 90)] {
			if from == 118 {
				assert_eq!(
					session.observe(frame(810, 180)).unwrap(),
					ScrollStitchObserveOutcome::NoChange
				);
				assert!(session.overlap_missing());
				assert_eq!(
					session.observe(frame(118, 175)).unwrap(),
					ScrollStitchObserveOutcome::NoChange
				);
				assert!(!session.overlap_missing());
			}

			assert_eq!(
				session.observe(frame(to, phase)).unwrap(),
				ScrollStitchObserveOutcome::Committed { growth_rows: to - from },
				"offset {to}"
			);
			assert!(!session.overlap_missing());
		}

		let text = |view: &RgbaImage| imageops::crop_imm(view, 32, 24, 156, 540).to_image();

		assert!(text(session.export()) == text(&doc));
	}

	#[test]
	fn changed_prices_in_an_otherwise_matching_dark_table_are_not_a_floating_control() {
		let mut doc = text_page();

		for pixel in doc.pixels_mut() {
			let shade = 255 - pixel[0];

			*pixel = Rgba([shade, shade, shade, 255]);
		}

		let initial = viewport(&doc, 0, 320, 10);
		let mut session = ScrollStitchSession::new(initial.clone(), 96).unwrap();
		let mut next = viewport(&doc, 70, 320, 10);

		for (digit, value) in "829565".chars().enumerate() {
			for (y, bits) in BASIC_FONTS.get(value).unwrap().iter().enumerate() {
				for x in 0..8 {
					let shade = if bits & (1 << x) != 0 { 223 } else { 5 };

					next.put_pixel(
						(105 + digit * 8 + x) as u32,
						104 + y as u32,
						Rgba([shade, shade, shade, 255]),
					);
				}
			}
		}

		assert_eq!(session.observe(next).unwrap(), ScrollStitchObserveOutcome::NoChange);
		assert!(session.export() == &initial);
		assert_eq!(
			session.observe(viewport(&doc, 70, 320, 10)).unwrap(),
			ScrollStitchObserveOutcome::Committed { growth_rows: 70 }
		);
	}

	#[test]
	fn small_rendering_differences_allow_a_verified_rewind_and_recovery() {
		let doc = page(440, 620);
		let frame = |offset: u32| {
			let mut view = viewport(&doc, offset, 180, 0);

			for (x, y, pixel) in view.enumerate_pixels_mut() {
				let noise = ((x * 83 + y * 17) % 5) as i8 - 2;

				for c in &mut pixel.0[..3] {
					*c = c.saturating_add_signed(noise);
				}
			}

			view
		};
		let mut session = ScrollStitchSession::new(frame(0), 96).unwrap();

		for (offset, expected, gap) in [
			(34, 34, false),
			(357, 34, true),
			(76, 76, false),
			(125, 125, false),
			(40, 40, false),
			(164, 164, false),
		] {
			session.observe(frame(offset)).unwrap();

			assert_eq!(session.current_viewport_top_y(), expected, "offset {offset}");
			assert_eq!(session.overlap_missing(), gap);
		}

		assert_eq!(session.export().height(), 344);
	}

	#[test]
	fn rewinding_more_than_a_viewport_tracks_the_capture_without_changing_it() {
		let doc = page(192, 980);
		let frame = |y| viewport(&doc, y, 180, 16);
		let mut session = ScrollStitchSession::new(frame(0), 96).unwrap();

		for y in [80, 160, 240, 320] {
			session.observe(frame(y)).unwrap();
			session.discard_undo_history();
		}

		let original = session.export_snapshot();

		for y in [244, 162, 72, 10, 111, 205, 306] {
			session.observe(frame(y)).unwrap();

			assert!(!session.overlap_missing(), "offset {y}");
			assert_eq!(session.current_viewport_top_y(), y as i32);
			assert!(session.export() == original.as_image());
		}

		assert_eq!(
			session.observe(frame(389)).unwrap(),
			ScrollStitchObserveOutcome::Committed { growth_rows: 69 }
		);
		assert!(session.export() == &viewport(&doc, 0, 569, 16));
	}

	#[test]
	fn rewind_tracks_the_previous_view_when_the_page_repeats_the_tail() {
		let mut doc = page(192, 1_000);
		let repeated = viewport(&doc, 0, 260, 0);

		imageops::replace(&mut doc, &repeated, 0, 640);

		let frame = |y| viewport(&doc, y, 180, 0);
		let mut stitch = ScrollStitchSession::new(frame(0), 96).unwrap();

		for y in (80..=640).step_by(80) {
			stitch.observe(frame(y)).unwrap();
		}

		// At row 160 the next viewport also looks like an append at row 800.
		// The overlap with the adjacent viewport still proves a rewind.
		let original = stitch.export_snapshot();

		for y in (0..640).step_by(80).rev().chain((80..=640).step_by(80)) {
			stitch.observe(frame(y)).unwrap();

			assert_eq!(stitch.viewport_end(), y + 180, "viewport at row {y}");
			assert!(stitch.viewport_aligned());
			assert!(stitch.export() == original.as_image());
		}

		stitch.observe(frame(720)).unwrap();

		assert_eq!(stitch.viewport_end(), 900);
		assert!(stitch.export() == &viewport(&doc, 0, 900, 0));
	}

	#[test]
	fn repetitive_list_rows_use_text_to_disambiguate_fast_motion() {
		let doc = text_page();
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
	fn a_scrollbar_can_appear_move_and_disappear_while_the_body_scrolls() {
		let doc = page(720, 900);
		let frame = |offset, height, thumb: Option<u32>| {
			let mut view = viewport(&doc, offset, height, 12);

			for y in 12..height - 12 {
				for x in 696..720 {
					let on_thumb = (702..714).contains(&x)
						&& thumb.is_some_and(|top| (top..top + 60).contains(&y));
					let shade = if on_thumb { 90 } else { 250 };

					view.put_pixel(x, y, Rgba([shade, shade, shade, 255]));
				}
			}

			view
		};
		let mut stitch = ScrollStitchSession::new(frame(0, 320, None), 96).unwrap();
		let mut previous = 0;

		for (offset, thumb) in [(60, Some(126)), (63, Some(127)), (166, Some(161)), (204, None)] {
			assert_eq!(
				stitch.observe(frame(offset, 320, thumb)).unwrap(),
				ScrollStitchObserveOutcome::Committed { growth_rows: offset - previous }
			);

			let expected = frame(0, 320 + offset, thumb.map(|top| offset + top));

			assert!(stitch.export() == &expected, "Unexpected seam at {offset}");

			previous = offset;
		}
	}

	#[test]
	fn changing_header_shadow_does_not_block_a_verified_body_scroll() {
		let doc = page(720, 600);
		let mut stitch = ScrollStitchSession::new(viewport(&doc, 0, 320, 12), 96).unwrap();
		let mut next = viewport(&doc, 64, 320, 12);

		for y in 12..18 {
			for x in 0..720 {
				let pixel = next.get_pixel_mut(x, y);

				pixel.0[0] /= 2;
			}
		}

		assert_eq!(
			stitch.observe(next).unwrap(),
			ScrollStitchObserveOutcome::Committed { growth_rows: 64 }
		);
		assert!(stitch.export() == &viewport(&doc, 0, 384, 12));
	}

	#[test]
	fn conflicting_text_between_sample_columns_invalidates_the_overlap() {
		let doc = page(1_440, 600);
		let initial = viewport(&doc, 0, 240, 10);
		let mut session = ScrollStitchSession::new(initial.clone(), 96).unwrap();

		for column in [0, 1_438] {
			let mut next = viewport(&doc, 79, 240, 10);

			for y in 40..52 {
				next.put_pixel(column, y, Rgba([255, 255, 255, 255]));
			}

			assert_eq!(session.observe(next).unwrap(), ScrollStitchObserveOutcome::NoChange);
			assert_eq!(session.export(), &initial);
		}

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
	fn only_an_aligned_first_viewport_can_inherit_existing_marks() {
		let doc = page(192, 440);
		let frame = |y| viewport(&doc, y, 160, 0);
		let mut stitch = ScrollStitchSession::new(frame(60), 48).unwrap();

		assert!(stitch.matches_initial_viewport(&frame(60)));
		assert!(!stitch.matches_initial_viewport(&frame(25)));
		assert!(!stitch.matches_initial_viewport(&frame(115)));
		assert!(!stitch.matches_initial_viewport(&frame(240)));
		assert!(!stitch.matches_initial_viewport(&doc));

		stitch.observe(frame(120)).unwrap();

		assert!(!stitch.matches_initial_viewport(&frame(120)));
	}

	#[test]
	fn rewinding_selects_a_prefix_and_restores_it_before_extending() {
		let doc = page(160, 400);
		let mut stitch = ScrollStitchSession::new(viewport(&doc, 0, 160, 0), 48).unwrap();

		stitch.observe(viewport(&doc, 90, 160, 0)).unwrap();

		for offset in [65, 12, 0, 24, 90] {
			stitch.observe(viewport(&doc, offset, 160, 0)).unwrap();

			assert_eq!(stitch.current_viewport_top_y(), offset as i32);
			assert_eq!(stitch.viewport_end(), offset + 160);
			assert!(stitch.selected_snapshot(0).as_image() == &viewport(&doc, 0, offset + 160, 0));
			assert!(
				stitch.selected_snapshot(211).as_image()
					== &viewport(&doc, 0, (offset + 160).max(211), 0)
			);
			assert!(stitch.export() == &viewport(&doc, 0, 250, 0));
		}

		stitch.observe(viewport(&doc, 144, 160, 0)).unwrap();

		assert!(stitch.selected_snapshot(0).as_image() == &viewport(&doc, 0, 304, 0));
	}

	#[test]
	fn going_above_the_start_preserves_the_first_viewport_until_realigned() {
		let doc = page(192, 640);
		let frame = |offset| viewport(&doc, offset, 160, 0);
		let mut stitch = ScrollStitchSession::new(frame(40), 48).unwrap();

		for offset in [115, 193, 264, 156, 66, 22] {
			stitch.observe(frame(offset)).unwrap();
		}

		assert!(!stitch.viewport_aligned());
		assert_eq!(stitch.viewport_end(), 160);
		assert!(stitch.selected_snapshot(0).as_image() == &frame(40));

		stitch.observe(frame(40)).unwrap();

		assert!(stitch.viewport_aligned());
		assert_eq!(stitch.viewport_end(), 160);
	}

	#[test]
	fn a_missed_viewport_can_rejoin_a_unique_position_in_the_saved_page() {
		let doc = page(192, 1_200);
		let frame = |offset| viewport(&doc, offset, 160, 0);
		let mut stitch = ScrollStitchSession::new(frame(0), 48).unwrap();

		for offset in (80..=800).step_by(80).chain([745, 690]) {
			stitch.observe(frame(offset)).unwrap();
		}

		let original = stitch.export_snapshot();
		// A stalled capture lost every intermediate frame between 690 and 147.
		let mut live = frame(147);

		for p in live.pixels_mut() {
			p.0[0] = p.0[0].saturating_add(2);
		}

		stitch.observe(live).unwrap();

		assert!(stitch.viewport_aligned());
		assert_eq!(stitch.viewport_end(), 307);
		assert!(stitch.selected_snapshot(0).as_image() == &viewport(&doc, 0, 307, 0));
		assert!(stitch.export() == original.as_image());

		for offset in [98, 462, 580, 710, 800] {
			stitch.observe(frame(offset)).unwrap();

			assert_eq!(stitch.current_viewport_top_y(), offset as i32);
		}

		assert_eq!(
			stitch.observe(frame(870)).unwrap(),
			ScrollStitchObserveOutcome::Committed { growth_rows: 70 }
		);
	}

	#[test]
	fn a_missed_viewport_cannot_rejoin_ambiguous_or_modified_rows() {
		let mut doc = page(192, 1_500);
		let copy = viewport(&doc, 100, 160, 0);

		imageops::replace(&mut doc, &copy, 0, 500);

		let frame = |offset| viewport(&doc, offset, 160, 0);
		let mut stitch = ScrollStitchSession::new(frame(0), 48).unwrap();

		for offset in (80..=1_120).step_by(80).chain([1_064]) {
			stitch.observe(frame(offset)).unwrap();
		}

		let mut changed = frame(287);

		changed.get_pixel_mut(0, 81).0[0] ^= 0x80;

		for incoming in [frame(100), changed, frame(1_330)] {
			stitch.observe(incoming).unwrap();

			assert!(stitch.overlap_missing());
			assert_eq!(stitch.viewport_end(), 1_224);
		}
	}

	#[test]
	fn a_gap_while_rewound_preserves_the_verified_end() {
		let doc = page(160, 900);
		let mut stitch = ScrollStitchSession::new(viewport(&doc, 0, 160, 0), 48).unwrap();

		for offset in [70, 110, 50, 680] {
			stitch.observe(viewport(&doc, offset, 160, 0)).unwrap();
		}

		assert!(stitch.overlap_missing());
		assert_eq!(stitch.viewport_end(), 210);
		assert!(stitch.selected_snapshot(0).as_image() == &viewport(&doc, 0, 210, 0));
		assert_eq!(stitch.selected_snapshot(u32::MAX).height(), 270);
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
