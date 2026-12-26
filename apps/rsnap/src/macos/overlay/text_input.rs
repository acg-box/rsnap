//! Bridge AppKit's UTF-16 input contract to the annotation editor's UTF-8 string.
use std::ops::Range;

use nsh_core::element::{Point, Points};

use crate::macos::{host::Host, overlay::Overlay};

#[derive(Default)]
pub(super) struct Composition {
	pub selected: Range<usize>,
	pub marked: Option<Range<usize>>,
	pub anchor: Point<Points>,
}

impl Overlay {
	pub(super) fn active_text(&self) -> Option<&str> {
		self.editor.as_ref()?.active_text()
	}

	pub(super) fn replace_input(
		&mut self,
		range: Option<Range<usize>>,
		new: &str,
		marked: bool,
		selection: Option<Range<usize>>,
		host: &Host<Self>,
	) {
		let Some(text) = self.active_text() else { return };
		let range = range.or(self.ime.marked.clone()).unwrap_or_else(|| self.ime.selected.clone());
		let bytes = offsets(text, range);
		let start = text[..bytes.start].encode_utf16().count();
		let new = new.replace('\r', "");
		let len = new.encode_utf16().count();

		if let Some(editor) = &mut self.editor {
			editor.replace_text(bytes, &new);
		}

		self.ime.marked = (marked && len > 0).then_some(start..start + len);
		self.ime.selected = selection
			.map_or(start + len..start + len, |r| start + r.start.min(len)..start + r.end.min(len));

		self.refresh_edit(host);
	}
}

pub(super) fn offsets(text: &str, utf16: Range<usize>) -> Range<usize> {
	let offset = |wanted: usize| {
		let mut units = 0;

		for (i, ch) in text.char_indices() {
			if units + ch.len_utf16() > wanted {
				return i;
			}

			units += ch.len_utf16();
		}

		text.len()
	};

	offset(utf16.start)..offset(utf16.end.max(utf16.start))
}
#[cfg(test)]
mod tests {
	#[test]
	fn utf16_replacement_preserves_multibyte_characters() {
		let text = "图📸文";

		assert_eq!(&text[super::offsets(text, 1..3)], "📸");
		assert_eq!(&text[super::offsets(text, 2..2)], "");
		assert_eq!(&text[super::offsets(text, 3..usize::MAX)], "文");
	}
}
