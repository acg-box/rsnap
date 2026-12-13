//! Frozen auto-center content detection owned by the Rust product core.

use std::array;

use image::RgbaImage;

use crate::{GlobalRect, RectPoints};

const FLAT_MARGIN_MAX_DELTA: u32 = 2;

/// Error returned when an auto-center image payload is invalid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoCenterImageError {
	/// The image dimensions are too small or overflow platform sizes.
	InvalidDimensions,
	/// The RGBA payload does not contain exactly `width * height * 4` bytes.
	InvalidRgbaLength,
}

/// Result of separating screenshot content from its surrounding background.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoCenterContent {
	/// Subject bounds in selection pixels.
	Subject(RectPoints),
	/// No useful crop for this selection.
	NoChange,
	/// The perimeter has texture that a flat or gradient background cannot describe.
	Textured,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MarginPattern {
	Rows(usize),
	Columns(usize),
}
impl MarginPattern {
	fn detect(w: usize, h: usize, pixels: &[u8], rows: bool) -> Option<Self> {
		let (length, span) = if rows { (h, w) } else { (w, h) };
		let offset = |line: usize, i: usize| 4 * if rows { line * w + i } else { i * w + line };

		for period in 1..=32.min(length / 4) {
			let equal = |a: usize, b: usize, i: usize| {
				let x = offset(a, i);
				let y = offset(b, i);

				pixels[x..x + 4] == pixels[y..y + 4]
			};

			if !(0..span).step_by((span / 32).max(1)).all(|i| equal(0, period, i)) {
				continue;
			}

			let repeats = (0..period).all(|line| {
				let last = line + (length - 1 - line) / period * period;

				(0..span).all(|i| {
					equal(line, line + period, i)
						&& equal(line, last, i)
						&& equal(line, last - period, i)
				})
			});

			if repeats {
				return Some(if rows { Self::Rows(period) } else { Self::Columns(period) });
			}
		}

		None
	}
	fn matches(self, width: usize, pixels: &[u8], x: usize, y: usize) -> bool {
		let height = pixels.len() / (4 * width);
		let (first, last) = match self {
			Self::Rows(period) => {
				let row = y % period;

				(row * width + x, (row + (height - 1 - row) / period * period) * width + x)
			},
			Self::Columns(period) => {
				let col = x % period;

				(y * width + col, y * width + col + (width - 1 - col) / period * period)
			},
		};
		let here = 4 * (y * width + x);
		let pixel = &pixels[here..here + 4];

		pixel == &pixels[4 * first..4 * first + 4] && pixel == &pixels[4 * last..4 * last + 4]
	}
	fn explains(
		patterns: &[Option<Self>],
		width: usize,
		pixels: &[u8],
		x: usize,
		y: usize,
	) -> bool {
		patterns.iter().flatten().any(|pattern| pattern.matches(width, pixels, x, y))
	}
}

/// Background sampled from the original selection. Use the same colors when
/// checking pixels that would enter a translated frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectionBackground {
	corners: [[u32; 4]; 4],
	width: u32,
	height: u32,
	threshold: u32,
	flat: bool,
	protected: RectPoints,
	patterns: [Option<MarginPattern>; 2],
}
impl SelectionBackground {
	/// Check that a proposed frame retains all detected original detail, including isolated pixels.
	pub fn preserves_detail(&self, source: RectPoints, proposed: RectPoints) -> bool {
		let fits = |origin: u32, offset: u32, length: u32, target: u32, extent: u32| {
			let start = u64::from(origin) + u64::from(offset);

			start >= u64::from(target)
				&& start + u64::from(length) <= u64::from(target) + u64::from(extent)
		};

		fits(source.x, self.protected.x, self.protected.width, proposed.x, proposed.width)
			&& fits(source.y, self.protected.y, self.protected.height, proposed.y, proposed.height)
	}

	/// Test an incoming pixel against the source colors and the destination's background margins.
	pub fn exterior_foreground(
		&self,
		scan: &RgbaImage,
		offset: (i64, i64),
		x: u32,
		y: u32,
	) -> bool {
		let rgba = scan.get_pixel(x, y).0;

		if self.flat && color(rgba) == self.corners[0] {
			return false;
		}

		!self.matches(offset.0 + i64::from(x), offset.1 + i64::from(y), rgba)
			|| (self.patterns.iter().any(Option::is_some)
				&& !MarginPattern::explains(
					&self.patterns,
					scan.width() as usize,
					scan.as_raw(),
					x as usize,
					y as usize,
				))
	}

	/// Test a pixel at an offset from the original selection, including offsets outside it.
	fn matches(&self, x: i64, y: i64, rgba: [u8; 4]) -> bool {
		let [tl, tr, bl, br] = self.corners;
		let expected = if self.flat {
			tl
		} else {
			let tx = x as f64 / f64::from(self.width - 1);
			let ty = y as f64 / f64::from(self.height - 1);

			array::from_fn(|c| {
				let top = f64::from(tl[c]) + (f64::from(tr[c]) - f64::from(tl[c])) * tx;
				let bottom = f64::from(bl[c]) + (f64::from(br[c]) - f64::from(bl[c])) * tx;

				(top + (bottom - top) * ty).round().clamp(0., 255.) as u32
			})
		};

		distance(color(rgba), expected) <= self.threshold
	}
}

/// A frame centered on the selected subject along each usable display axis.
pub struct CenterPlacement {
	/// The planned frame at the original size.
	pub frame: GlobalRect,
	subject: GlobalRect,
	centered: (bool, bool),
}
impl CenterPlacement {
	/// Translate each axis at the original size if its centered bounds fit the display.
	pub fn new(
		original: GlobalRect,
		pixel_size: (u32, u32),
		subject: RectPoints,
		screen: GlobalRect,
	) -> Option<Self> {
		let axis = |origin: i32,
		            points: u32,
		            pixels: u32,
		            start: u32,
		            length: u32,
		            edge: i32,
		            extent: u32| {
			let end = start.checked_add(length)?;

			if length == 0 || end > pixels || points == 0 {
				return None;
			}

			let lo = i64::from(origin)
				+ i64::try_from(u64::from(start) * u64::from(points) / u64::from(pixels)).ok()?;
			let hi = i64::from(origin)
				+ i64::try_from((u64::from(end) * u64::from(points)).div_ceil(u64::from(pixels)))
					.ok()?;
			// Use the exact pixel margins. Only the bounds used for clipping need
			// the outward rounding above.
			let shift = auto_center_margin_balance_shift_points(
				f64::from(start),
				f64::from(length),
				f64::from(pixels),
				f64::from(points),
			);
			let start = i64::from(origin) + shift as i64;
			let fits = |start: i64| {
				start >= i64::from(edge)
					&& start + i64::from(points) <= i64::from(edge) + i64::from(extent)
			};
			let centered = i32::try_from(start).ok().filter(|_| fits(start));
			let position = centered.unwrap_or(origin);

			if !fits(position.into()) {
				return None;
			}

			Some((position, i32::try_from(lo).ok()?, (hi - lo) as u32, centered.is_some()))
		};
		let (x, sx, sw, horizontal) = axis(
			original.x,
			original.width,
			pixel_size.0,
			subject.x,
			subject.width,
			screen.x,
			screen.width,
		)?;
		let (y, sy, sh, vertical) = axis(
			original.y,
			original.height,
			pixel_size.1,
			subject.y,
			subject.height,
			screen.y,
			screen.height,
		)?;
		let frame = GlobalRect::new(x, y, original.width, original.height);

		(frame != original).then_some(Self {
			frame,
			subject: GlobalRect::new(sx, sy, sw, sh),
			centered: (horizontal, vertical),
		})
	}

	/// Check the planned frame and try single-axis moves if the combined move is unsafe.
	/// If both alternatives pass, keep the one with the larger area.
	pub fn best_safe_frame(
		&self,
		original: GlobalRect,
		mut check: impl FnMut(&Self) -> Option<GlobalRect>,
	) -> Option<GlobalRect> {
		check(self).or_else(|| {
			if self.frame.x == original.x || self.frame.y == original.y {
				return None;
			}

			[
				Self {
					frame: GlobalRect { x: original.x, ..self.frame },
					subject: self.subject,
					centered: (false, true),
				},
				Self {
					frame: GlobalRect { y: original.y, ..self.frame },
					subject: self.subject,
					centered: (true, false),
				},
			]
			.iter()
			.filter_map(check)
			.max_by_key(|frame| u64::from(frame.width) * u64::from(frame.height))
		})
	}

	/// Find the largest centered subrectangle that excludes new foreground pixels.
	/// Keep the original bounds on axes where the subject could not be centered.
	pub fn avoid_new_content(
		&self,
		original: GlobalRect,
		size: (u32, u32),
		foreground: impl Fn(u32, u32) -> bool,
	) -> GlobalRect {
		let r = self.frame;
		let margins = |centered, offset: i32, extent: u32, subject: u32| {
			let start = offset as u32;

			if centered { (start, extent - start - subject) } else { (0, 0) }
		};
		let (left, right) =
			margins(self.centered.0, self.subject.x - r.x, r.width, self.subject.width);
		let (top, bottom) =
			margins(self.centered.1, self.subject.y - r.y, r.height, self.subject.height);
		let max_x = left.max(right);
		let max_y = top.max(bottom);
		// A pixel within the subject span can only be excluded on the other axis.
		let trim = |pos: u32, size: u32, start: u32, end: u32| {
			if pos < start {
				pos + 1
			} else if size - pos <= end {
				size - pos
			} else {
				start.max(end) + 1
			}
		};
		let mut cuts = vec![0; max_x as usize + 2];
		// Only the strips outside the original frame can introduce new content.
		let overlap = |source: i32, target: i32, points: u32, pixels: u32| {
			let offset = i64::from(source) - i64::from(target);
			let pixel = |p: i64| {
				let p = p.clamp(0, i64::from(points)) as u64;

				(p * u64::from(pixels)).div_ceil(u64::from(points)) as u32
			};

			pixel(offset)..pixel(offset + i64::from(points))
		};
		let inside_x = overlap(original.x, r.x, r.width, size.0);
		let inside_y = overlap(original.y, r.y, r.height, size.1);

		for y in 0..size.1 {
			let py = (u64::from(y) * u64::from(r.height) / u64::from(size.1)) as u32;
			let skip = if inside_y.contains(&y) { inside_x.clone() } else { 0..0 };

			for x in (0..skip.start).chain(skip.end..size.0) {
				if !foreground(x, y) {
					continue;
				}

				let px = (u64::from(x) * u64::from(r.width) / u64::from(size.0)) as u32;
				let trim_x = trim(px, r.width, left, right) as usize;

				cuts[trim_x] = cuts[trim_x].max(trim(py, r.height, top, bottom));
			}
		}

		// Opposite margins can differ by one point. Stop each side at the subject.
		let trimmed = |dx: u32, dy: u32| {
			GlobalRect::new(
				r.x + dx.min(left) as i32,
				r.y + dy.min(top) as i32,
				r.width - dx.min(left) - dx.min(right),
				r.height - dy.min(top) - dy.min(bottom),
			)
		};
		let area = |rect: GlobalRect| u64::from(rect.width) * u64::from(rect.height);
		let mut best = trimmed(max_x, max_y);
		let mut dy = 0;

		for dx in (0..=max_x).rev() {
			dy = dy.max(cuts[dx as usize + 1]);

			if dy > max_y {
				break;
			}

			let candidate = trimmed(dx, dy);

			if area(candidate) >= area(best) {
				best = candidate;
			}
		}

		best
	}
}

/// Identify the selected subject and retain the background model for placement.
pub fn analyze_content(
	width: u32,
	height: u32,
	rgba: &[u8],
) -> Result<(AutoCenterContent, Option<SelectionBackground>), AutoCenterImageError> {
	let (w, h) = (width as usize, height as usize);

	if w < 2 || h < 2 {
		return Ok((AutoCenterContent::NoChange, None));
	}

	let expected = w
		.checked_mul(h)
		.and_then(|n| n.checked_mul(4))
		.ok_or(AutoCenterImageError::InvalidDimensions)?;

	if rgba.len() != expected {
		return Err(AutoCenterImageError::InvalidRgbaLength);
	}

	let pixel = |x: usize, y: usize| {
		let i = 4 * (y * w + x);

		color([rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]])
	};
	let perimeter: Vec<_> = (0..64)
		.flat_map(|i| {
			let x = i * (w - 1) / 63;
			let y = i * (h - 1) / 63;

			[(x, 0), (x, h - 1), (0, y), (w - 1, y)]
		})
		.collect();
	let (corners, flat) = sample_corners(w, h, &perimeter, pixel);
	let solid = corners[0];
	let edges: Vec<_> = (0..w)
		.map(|x| {
			[
				interpolate(corners[0], corners[1], x, w - 1),
				interpolate(corners[2], corners[3], x, w - 1),
			]
		})
		.collect();
	let background = |x: usize, y: usize| interpolate(edges[x][0], edges[x][1], y, h - 1);
	let mut residuals: Vec<_> =
		perimeter.iter().map(|&(x, y)| distance(pixel(x, y), background(x, y))).collect();
	let noise = *residuals.select_nth_unstable(perimeter.len() * 3 / 4).1;

	if !flat && noise > 18 {
		return Ok((AutoCenterContent::Textured, None));
	}

	let threshold = (noise * 2 + 3).clamp(5, 24);
	// Check both axes so a solid top edge cannot hide a pattern across a row.
	let rows = MarginPattern::detect(w, h, rgba, true);
	let columns =
		(flat || rows.is_none()).then(|| MarginPattern::detect(w, h, rgba, false)).flatten();
	let patterns = [rows, columns];
	let repeats = |x, y| MarginPattern::explains(&patterns, w, rgba, x, y);
	// A diagonal gradient does not repeat along either axis. Allow its
	// measured edge noise and one level of rounding error in the interior.
	let require_repeat = flat || patterns.iter().any(Option::is_some);
	let detail_threshold = if flat {
		FLAT_MARGIN_MAX_DELTA
	} else if require_repeat {
		threshold
	} else {
		noise + 1
	};
	let mut protected = (w, h, 0, 0);
	let Some(rect) = connected_bounds(w, h, |x, y| {
		let bg = if flat { solid } else { background(x, y) };
		let residual = distance(pixel(x, y), bg);

		if residual > detail_threshold || (residual > 0 && require_repeat && !repeats(x, y)) {
			protected.0 = protected.0.min(x);
			protected.1 = protected.1.min(y);
			protected.2 = protected.2.max(x + 1);
			protected.3 = protected.3.max(y + 1);
		}

		residual > threshold
	}) else {
		return Ok((AutoCenterContent::NoChange, None));
	};

	// Text and tables often fill both axes while leaving visibly uneven margins.
	// Let placement decide which axes can move and which pixels are safe to trim.
	if rect.x == width - rect.x - rect.width && rect.y == height - rect.y - rect.height {
		return Ok((AutoCenterContent::NoChange, None));
	}

	Ok((
		AutoCenterContent::Subject(rect),
		Some(SelectionBackground {
			corners,
			width,
			height,
			threshold: if flat {
				perimeter
					.iter()
					.map(|&(x, y)| (x, y, distance(pixel(x, y), solid)))
					.filter(|&(x, y, residual)| residual <= detail_threshold && repeats(x, y))
					.map(|(_, _, residual)| residual)
					.max()
					.unwrap_or(0)
			} else {
				threshold
			},
			patterns,
			flat,
			protected: RectPoints::new(
				protected.0 as u32,
				protected.1 as u32,
				(protected.2 - protected.0) as u32,
				(protected.3 - protected.1) as u32,
			),
		}),
	))
}

/// Identify salient content in the original selection.
pub fn classify_content(
	width: u32,
	height: u32,
	rgba: &[u8],
) -> Result<AutoCenterContent, AutoCenterImageError> {
	Ok(analyze_content(width, height, rgba)?.0)
}

/// Detect content against a flat or gradient selection background.
pub fn detect_auto_center_content_bounds_rgba(
	width: u32,
	height: u32,
	rgba: &[u8],
) -> Result<Option<RectPoints>, AutoCenterImageError> {
	Ok(match classify_content(width, height, rgba)? {
		AutoCenterContent::Subject(bounds) => Some(bounds),
		_ => None,
	})
}

/// Resolves the point shift that balances content margins inside a frozen crop.
#[must_use]
pub fn auto_center_margin_balance_shift_points(
	content_origin_px: f64,
	content_size_px: f64,
	crop_size_px: f64,
	capture_size_points: f64,
) -> f64 {
	if crop_size_px <= 0.0 || capture_size_points <= 0.0 {
		return 0.0;
	}

	let leading_margin_px = content_origin_px;
	let trailing_margin_px = crop_size_px - (content_origin_px + content_size_px);
	let delta_px = (leading_margin_px - trailing_margin_px) * 0.5;

	// Leave a half-point offset in place when neither adjacent point is closer.
	(delta_px * capture_size_points / crop_size_px).round_ties_even()
}

fn color([r, g, b, a]: [u8; 4]) -> [u32; 4] {
	let a = u32::from(a);

	[u32::from(r) * a / 255, u32::from(g) * a / 255, u32::from(b) * a / 255, a]
}

fn sample_corners(
	w: usize,
	h: usize,
	perimeter: &[(usize, usize)],
	pixel: impl Fn(usize, usize) -> [u32; 4],
) -> ([[u32; 4]; 4], bool) {
	let samples: Vec<_> = perimeter.iter().map(|&(x, y)| pixel(x, y)).collect();
	let solid = median(&samples);
	let close = samples.iter().filter(|&&p| distance(p, solid) <= FLAT_MARGIN_MAX_DELTA).count();

	if close >= samples.len() * 3 / 4 {
		return ([solid; 4], true);
	}

	let corner = |x: usize, y: usize| {
		let patch: Vec<_> = (0..5.min(w).min(h))
			.flat_map(|i| [pixel(x.abs_diff(i), y), pixel(x, y.abs_diff(i))])
			.collect();

		median(&patch)
	};

	([corner(0, 0), corner(w - 1, 0), corner(0, h - 1), corner(w - 1, h - 1)], false)
}

fn connected_bounds(
	w: usize,
	h: usize,
	mut is_foreground: impl FnMut(usize, usize) -> bool,
) -> Option<RectPoints> {
	let mut previous = vec![false; w];
	let mut bounds: Option<(usize, usize, usize, usize)> = None;
	let mut include = |x: usize, y: usize| {
		let b = bounds.get_or_insert((x, y, x, y));

		b.0 = b.0.min(x);
		b.1 = b.1.min(y);
		b.2 = b.2.max(x);
		b.3 = b.3.max(y);
	};

	for y in 0..h {
		let mut left = false;
		let mut upper_left = false;

		for x in 0..w {
			let above = previous[x];
			let active = is_foreground(x, y);

			// Eight-connected foreground retains thin diagonal strokes. An isolated pixel is noise.
			if active {
				let upper_right = previous.get(x + 1) == Some(&true);

				if left {
					include(x - 1, y);
				}
				if upper_left {
					include(x - 1, y - 1);
				}
				if above {
					include(x, y - 1);
				}
				if upper_right {
					include(x + 1, y - 1);
				}
				if left || upper_left || above || upper_right {
					include(x, y);
				}
			}

			upper_left = above;
			previous[x] = active;
			left = active;
		}
	}

	let (x, y, right, bottom) = bounds?;

	Some(RectPoints::new(x as u32, y as u32, (right - x + 1) as u32, (bottom - y + 1) as u32))
}

fn median(pixels: &[[u32; 4]]) -> [u32; 4] {
	array::from_fn(|c| {
		let mut values: Vec<_> = pixels.iter().map(|p| p[c]).collect();

		*values.select_nth_unstable(pixels.len() / 2).1
	})
}

fn interpolate(a: [u32; 4], b: [u32; 4], pos: usize, span: usize) -> [u32; 4] {
	array::from_fn(|c| ((a[c] as usize * (span - pos) + b[c] as usize * pos) / span) as u32)
}

fn distance(a: [u32; 4], b: [u32; 4]) -> u32 {
	(a[0].abs_diff(b[0])).max(a[1].abs_diff(b[1])).max(a[2].abs_diff(b[2])).max(a[3].abs_diff(b[3]))
}

#[cfg(test)]
mod tests {
	use image::{Rgba, RgbaImage};

	use crate::auto_center::{self, AutoCenterImageError};
	use crate::{GlobalRect, RectPoints};

	#[test]
	fn detects_centered_content_bounds_from_rgba() {
		let rgba = auto_center_fixture(100, 80, Some(RectPoints::new(30, 20, 24, 18)));
		let bounds = auto_center::detect_auto_center_content_bounds_rgba(100, 80, &rgba)
			.expect("valid RGBA fixture");

		assert_eq!(bounds, Some(RectPoints::new(30, 20, 24, 18)));
	}

	#[test]
	fn returns_empty_for_uniform_or_balanced_content() {
		let uniform = auto_center_fixture(100, 80, None);
		let full = auto_center_fixture(100, 80, Some(RectPoints::new(2, 2, 96, 76)));

		assert_eq!(
			auto_center::detect_auto_center_content_bounds_rgba(100, 80, &uniform)
				.expect("valid uniform fixture"),
			None
		);
		assert_eq!(
			auto_center::detect_auto_center_content_bounds_rgba(100, 80, &full)
				.expect("valid full fixture"),
			None
		);
	}

	#[test]
	fn a_dense_document_can_center_even_when_a_control_touches_the_bottom() {
		let mut image = RgbaImage::from_pixel(312, 316, Rgba([9, 9, 14, 255]));

		// A low-contrast bubble, a wide table rule, and a floating control.
		for (x, y, pixel) in image.enumerate_pixels_mut() {
			if (101..307).contains(&x) && (6..42).contains(&y) {
				*pixel = Rgba([20, 20, 26, 255]);
			} else if ((13..308).contains(&x) && y == 150) || ((157..166).contains(&x) && y >= 307)
			{
				*pixel = Rgba([221, 221, 225, 255]);
			}
		}

		let (content, background) = auto_center::analyze_content(312, 316, image.as_raw()).unwrap();
		let subject = RectPoints::new(13, 6, 295, 310);

		assert_eq!(content, auto_center::AutoCenterContent::Subject(subject));

		let original = GlobalRect::new(20, 10, 156, 158);
		let plan = auto_center::CenterPlacement::new(
			original,
			image.dimensions(),
			subject,
			GlobalRect::new(0, 0, 200, 200),
		)
		.unwrap();
		let safe = plan.avoid_new_content(original, image.dimensions(), |x, y| {
			y >= 312 && (160..170).contains(&x)
		});

		assert_eq!(safe, GlobalRect::new(22, 13, 156, 155));
		assert!(background.unwrap().preserves_detail(
			RectPoints::new(40, 20, 312, 316),
			RectPoints::new(44, 26, 312, 310),
		));
	}

	#[test]
	fn rejects_invalid_rgba_length() {
		assert!(matches!(
			auto_center::detect_auto_center_content_bounds_rgba(100, 80, &[0, 1, 2, 3]),
			Err(AutoCenterImageError::InvalidRgbaLength)
		));
	}

	#[test]
	fn margin_balance_shift_matches_native_math() {
		assert_eq!(
			auto_center::auto_center_margin_balance_shift_points(30.0, 24.0, 100.0, 50.0),
			-4.0
		);
		assert_eq!(
			auto_center::auto_center_margin_balance_shift_points(0.0, 24.0, 100.0, 50.0),
			-19.0
		);
		assert_eq!(
			auto_center::auto_center_margin_balance_shift_points(30.0, 24.0, 0.0, 50.0),
			0.0
		);
	}

	#[test]
	fn diagonal_gradient_allows_centering_but_a_separate_mark_stays_in_frame() {
		let screen = GlobalRect::new(0, 0, 256, 180);
		let original = GlobalRect::new(40, 30, 180, 120);
		let subject = RectPoints::new(64, 64, 52, 36);
		let source = RectPoints::new(40, 30, 180, 120);
		let target = RectPoints::new(0, 22, 180, 120);
		let crop = |r: GlobalRect, step| {
			RgbaImage::from_fn(r.width, r.height, |x, y| {
				let (x, y) = (x + r.x as u32, y + r.y as u32);
				let v = (40 + (x / 2 + y / 3) / step) as u8;

				if subject.contains((x, y)) {
					Rgba([225, 38, 54, 255])
				} else {
					Rgba([v, v + 4, v, 255])
				}
			})
		};

		for step in [1, 10] {
			let mut image = crop(original, step);
			let bounds = RectPoints::new(24, 34, 52, 36);
			let analyze = |img: &RgbaImage| {
				let (content, background) =
					auto_center::analyze_content(180, 120, img.as_raw()).unwrap();

				assert_eq!(content, auto_center::AutoCenterContent::Subject(bounds));

				background.unwrap()
			};
			let background = analyze(&image);
			let plan =
				auto_center::CenterPlacement::new(original, image.dimensions(), bounds, screen)
					.unwrap();
			let scan = crop(plan.frame, step);
			let safe = plan.avoid_new_content(original, scan.dimensions(), |x, y| {
				background.exterior_foreground(&scan, (-40, -8), x, y)
			});

			assert_eq!(safe, GlobalRect::new(0, 22, 180, 120));
			assert!(background.preserves_detail(source, target));

			image.put_pixel(178, 0, Rgba([255, 0, 0, 255]));

			assert!(!analyze(&image).preserves_detail(source, target));
		}
	}

	#[test]
	fn retina_offsets_round_once_and_keep_the_nearest_frame() {
		let screen = GlobalRect::new(-400, -100, 600, 320);
		let original = GlobalRect::new(-150, 10, 100, 60);
		let plan = |x| {
			auto_center::CenterPlacement::new(
				original,
				(200, 120),
				RectPoints::new(x, 40, 77, 40),
				screen,
			)
		};

		// The subject center is 0.25 points to the left or right of the frame center.
		assert!(plan(61).is_none());
		assert!(plan(62).is_none());
		assert_eq!(plan(59).unwrap().frame.x, original.x - 1);
		assert_eq!(plan(64).unwrap().frame.x, original.x + 1);

		for x in [60, 62] {
			let subject = RectPoints::new(x, 40, 78, 40);

			assert!(
				auto_center::CenterPlacement::new(original, (200, 120), subject, screen).is_none()
			);
		}
	}

	#[test]
	fn low_contrast_diagonal_and_disconnected_subjects_share_one_crop() {
		let mut pixels = auto_center_fixture(80, 64, None);

		for (x, y) in [(12, 8), (13, 9), (14, 10), (15, 11), (53, 44), (54, 45)] {
			let offset = 4 * (y * 80 + x);

			pixels[offset..offset + 3].fill(172);
		}

		assert_eq!(
			auto_center::detect_auto_center_content_bounds_rgba(80, 64, &pixels).unwrap(),
			Some(RectPoints::new(12, 8, 43, 38))
		);
	}

	#[test]
	fn keeps_the_original_selection_when_no_axis_can_move() {
		let screen = GlobalRect::new(-200, -100, 300, 200);

		for (original, subject) in [
			(GlobalRect::new(-200, -25, 100, 60), RectPoints::new(1, 50, 10, 20)),
			(GlobalRect::new(0, -25, 100, 60), RectPoints::new(181, 50, 10, 20)),
			(GlobalRect::new(-50, -100, 100, 60), RectPoints::new(90, 2, 20, 10)),
			(GlobalRect::new(-50, 40, 100, 60), RectPoints::new(90, 108, 20, 10)),
			(GlobalRect::new(0, 40, 100, 60), RectPoints::new(181, 108, 10, 10)),
		] {
			assert!(
				auto_center::CenterPlacement::new(original, (200, 120), subject, screen).is_none()
			);
		}
	}

	#[test]
	fn centers_one_axis_when_the_other_hits_a_screen_edge() {
		let screen = GlobalRect::new(-200, -100, 300, 200);

		for (x, y, subject, target) in [
			(-200, -25, RectPoints::new(1, 30, 10, 20), (-200, -35)),
			(0, -25, RectPoints::new(181, 30, 10, 20), (0, -35)),
			(-50, -100, RectPoints::new(50, 2, 20, 10), (-70, -100)),
			(-50, 40, RectPoints::new(50, 108, 20, 10), (-70, 40)),
		] {
			let original = GlobalRect::new(x, y, 100, 60);
			let plan =
				auto_center::CenterPlacement::new(original, (200, 120), subject, screen).unwrap();

			assert_eq!(plan.frame, GlobalRect::new(target.0, target.1, 100, 60));
		}
	}

	#[test]
	fn incoming_foreground_cannot_trim_the_blocked_axis() {
		let screen = GlobalRect::new(-200, -100, 300, 200);
		let original = GlobalRect::new(-50, 40, 100, 60);
		let subject = RectPoints::new(50, 108, 20, 10);
		let plan =
			auto_center::CenterPlacement::new(original, (200, 120), subject, screen).unwrap();

		assert_eq!(
			plan.avoid_new_content(original, (200, 120), |x, y| x < 20 && y < 8),
			GlobalRect::new(-60, 40, 80, 60)
		);
	}

	#[test]
	fn tries_the_other_axis_when_the_combined_frame_would_clip_detail() {
		let original = GlobalRect::new(-200, 40, 100, 60);
		let screen = GlobalRect::new(-350, 0, 400, 240);
		let subject = RectPoints::new(40, 30, 40, 40);
		let plan =
			auto_center::CenterPlacement::new(original, (200, 120), subject, screen).unwrap();
		let detail = crate::GlobalPoint::new(-105, 45);

		assert_eq!(
			plan.best_safe_frame(original, |candidate| {
				candidate.frame.contains(detail).then_some(candidate.frame)
			}),
			Some(GlobalRect::new(-200, 35, 100, 60))
		);
	}

	#[test]
	fn a_faint_isolated_mark_survives_a_center_operation() {
		let mut rgba = auto_center_fixture(100, 80, Some(RectPoints::new(30, 20, 24, 18)));

		rgba[4 * (29 * 100 + 99)] -= 1;

		let (content, bg) = auto_center::analyze_content(100, 80, &rgba).unwrap();

		assert_eq!(
			content,
			auto_center::AutoCenterContent::Subject(RectPoints::new(30, 20, 24, 18))
		);

		let source = RectPoints::new(100, 100, 100, 80);
		let bg = bg.unwrap();

		assert!(bg.preserves_detail(source, source));
		assert!(!bg.matches(-1, 0, [179, 180, 180, 255]));
		assert!(!bg.preserves_detail(source, RectPoints::new(90, 100, 100, 80)));
	}

	#[test]
	fn centers_both_axes_with_repeating_variations_in_dark_margins() {
		let screen = GlobalRect::new(0, 0, 300, 240);
		let original = GlobalRect::new(100, 100, 100, 80);
		let subject = RectPoints::new(18, 21, 48, 22);
		let subject_on_screen = RectPoints::new(118, 121, 48, 22);
		let source = RectPoints::new(100, 100, 100, 80);
		let plan = auto_center::CenterPlacement::new(original, (100, 80), subject, screen).unwrap();
		let center = |delta: u8| {
			let pixel = |x, y| {
				if subject_on_screen.contains((x, y)) {
					Rgba([33, 33, 38, 255])
				} else if (146..159).contains(&y) && x % 4 < 2 {
					Rgba([9 + delta, 9, 14, 255])
				} else {
					Rgba([9, 9, 14, 255])
				}
			};
			let image = RgbaImage::from_fn(source.width, source.height, |x, y| {
				pixel(x + source.x, y + source.y)
			});
			let (content, background) =
				auto_center::analyze_content(100, 80, image.as_raw()).unwrap();
			let bg = background.unwrap();

			assert_eq!(content, auto_center::AutoCenterContent::Subject(subject));

			plan.best_safe_frame(original, |candidate| {
				let r = candidate.frame;
				let scan = RgbaImage::from_fn(r.width, r.height, |x, y| {
					pixel(x + r.x as u32, y + r.y as u32)
				});
				let offset = (i64::from(r.x - original.x), i64::from(r.y - original.y));
				let safe = candidate.avoid_new_content(original, (r.width, r.height), |x, y| {
					bg.exterior_foreground(&scan, offset, x, y)
				});
				let target = RectPoints::new(safe.x as u32, safe.y as u32, safe.width, safe.height);

				bg.preserves_detail(source, target).then_some(safe)
			})
		};

		assert_eq!(center(2), Some(GlobalRect::new(92, 92, 100, 80)));
		assert_eq!(center(3), Some(GlobalRect::new(100, 92, 100, 80)));
	}

	#[test]
	fn distinguish_repeating_gradient_dither_from_an_isolated_mark() {
		let source = RectPoints::new(100, 100, 96, 96);

		for horizontal in [true, false] {
			let mut image = RgbaImage::from_fn(96, 96, |x, y| {
				let (along, across) = if horizontal { (x, y) } else { (y, x) };
				let v = 40 + along as u8 + ((along + across) % 4) as u8;

				Rgba([v, v, v, 255])
			});

			for y in 26..37 {
				for x in 30..40 {
					image.put_pixel(x, y, Rgba([196, 86, 45, 255]));
				}
			}

			let background = |img: &RgbaImage| {
				auto_center::analyze_content(96, 96, img.as_raw()).unwrap().1.unwrap()
			};
			let target = RectPoints::new(90, 90, 96, 96);

			assert!(background(&image).preserves_detail(source, target));

			image.get_pixel_mut(87, 87).0[0] += 1;

			assert!(!background(&image).preserves_detail(source, target));
		}
	}

	#[test]
	fn translate_first_and_trim_only_where_new_content_enters() {
		let original = crate::GlobalRect::new(-200, 40, 100, 60);
		let screen = crate::GlobalRect::new(-350, 0, 400, 240);
		let plan = auto_center::CenterPlacement::new(
			original,
			(200, 120),
			RectPoints::new(40, 30, 40, 40),
			screen,
		)
		.unwrap();

		assert_eq!(plan.frame, crate::GlobalRect::new(-220, 35, 100, 60));
		assert_eq!(plan.avoid_new_content(original, (200, 120), |_, _| false), plan.frame);

		// A neighbor ten points from the new left edge blocks only the horizontal move.
		let trimmed =
			plan.avoid_new_content(original, (200, 120), |x, y| x < 20 && (44..70).contains(&y));

		assert_eq!(trimmed, crate::GlobalRect::new(-210, 35, 80, 60));
		// A corner obstacle can be excluded by keeping the full height.
		assert_eq!(
			plan.avoid_new_content(original, (200, 120), |x, y| x < 4 && y < 8),
			crate::GlobalRect::new(-218, 35, 96, 60)
		);
	}

	#[test]
	fn a_neighbor_flush_with_an_odd_width_subject_only_trims_the_width() {
		let screen = GlobalRect::new(0, 0, 300, 240);
		let original = GlobalRect::new(100, 100, 100, 80);
		let subject = RectPoints::new(0, 30, 41, 20);
		let plan = auto_center::CenterPlacement::new(original, (100, 80), subject, screen).unwrap();

		assert_eq!(
			plan.avoid_new_content(original, (100, 80), |_, _| true),
			GlobalRect::new(100, 100, 41, 80)
		);
	}

	fn auto_center_fixture(width: u32, height: u32, content: Option<RectPoints>) -> Vec<u8> {
		let mut rgba = vec![180_u8; (width * height * 4) as usize];

		for pixel in rgba.as_chunks_mut::<4>().0 {
			pixel[3] = 255;
		}

		if let Some(content) = content {
			for y in content.y..content.y + content.height {
				for x in content.x..content.x + content.width {
					let offset = ((y * width + x) * 4) as usize;

					rgba[offset] = 24;
					rgba[offset + 1] = 32;
					rgba[offset + 2] = 40;
				}
			}
		}

		rgba
	}
}
