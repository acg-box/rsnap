//! Place overlapping strips in the original image before determining reading order.
use serde::{Deserialize, Serialize};

pub(super) const HEIGHT: u32 = 1_536;
pub(super) const OVERLAP: u32 = 256;

#[derive(Deserialize, Serialize)]
pub(super) struct Line {
	text: String,
	x: u32,
	y: u32,
	width: u32,
	height: u32,
}
impl Line {
	pub(super) fn new(text: String, [x, y, width, height]: [u32; 4]) -> Self {
		Self { text, x, y, width, height }
	}

	fn center(&self) -> u32 {
		self.y + self.height / 2
	}

	fn same_row(&self, other: &Self) -> bool {
		self.center().abs_diff(other.center()) <= self.height.min(other.height) / 2
	}
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Page {
	pub(super) lines: Vec<Line>,
}
impl Page {
	pub(super) fn text(&self) -> String {
		let mut output = String::new();

		for (index, line) in self.lines.iter().enumerate() {
			if index > 0 {
				let previous = &self.lines[index - 1];
				let gap = line.x.saturating_sub(previous.x + previous.width);

				output.push(if !line.same_row(previous) {
					'\n'
				} else if gap >= line.height.max(previous.height) {
					'\t'
				} else {
					' '
				});
			}

			output.push_str(&line.text);
		}

		output
	}

	pub(super) fn append(&mut self, mut strip: Self, top: u32) {
		strip
			.lines
			.retain(|line| line.width != 0 && line.height != 0 && !line.text.trim().is_empty());
		strip.lines.sort_by_key(Line::center);

		// Shift the join out of any text row that crosses the overlap midpoint.
		// Rounding can put the same row on opposite sides in the two detections.
		if top > 0 {
			let middle = OVERLAP / 2;
			let seam = strip
				.lines
				.iter()
				.filter(|line| line.y <= middle && line.y + line.height >= middle)
				.map(|line| line.y + line.height)
				.max()
				.unwrap_or(middle)
				.min(OVERLAP);

			while self.lines.last().is_some_and(|line| line.center() >= top + seam) {
				self.lines.pop();
			}

			strip.lines.retain(|line| line.center() >= seam);
		}

		for mut line in strip.lines {
			line.y += top;

			self.lines.push(line);
		}
	}

	pub(super) fn sort(&mut self) {
		let mut rest = self.lines.as_mut_slice();

		// Keep line numbers and side-by-side fragments in left-to-right order.
		// A fixed row anchor avoids a non-transitive tolerance comparator.
		while let Some(first) = rest.first() {
			let end = rest.iter().take_while(|line| line.same_row(first)).count();
			let (row, next) = rest.split_at_mut(end);

			row.sort_by_key(|line| line.x);

			rest = next;
		}
	}
}

#[cfg(test)]
mod tests {
	use crate::macos::ocr::layout::{Line, Page};

	#[test]
	fn seams_keep_repeated_rows_and_pair_columns_despite_rounding() {
		let line = |text: &str, x, y| Line::new(text.to_owned(), [x, y, 40, 20]);
		let mut page = Page::default();
		let first = Page {
			lines: vec![line("log", 80, 1_399), line("01", 8, 1_401), line("clipped", 80, 1_520)],
		};
		let next = Page {
			lines: vec![
				line("01", 8, 119),
				line("log", 80, 117),
				line("log", 80, 239),
				line("message", 125, 241),
				line("02", 8, 242),
			],
		};

		page.append(first, 0);
		page.append(next, 1_280);
		page.sort();

		assert_eq!(page.text(), "01\tlog\n02\tlog message");
		assert_eq!(page.lines[3].y, 1_519);
	}
}
