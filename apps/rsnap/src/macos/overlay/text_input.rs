//! Bridge GPUI's UTF-16 input contract to the annotation editor's UTF-8 string.
use std::ops::Range;

use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};

use crate::macos::overlay::Overlay;

#[derive(Default)]
pub(super) struct Composition {
	pub selected: Range<usize>,
	pub marked: Option<Range<usize>>,
	pub anchor: Point<Pixels>,
}

impl Overlay {
	fn active_text(&self) -> Option<&str> {
		self.editor.as_ref()?.active_text()
	}

	fn replace_input(
		&mut self,
		range: Option<Range<usize>>,
		new: &str,
		marked: bool,
		selection: Option<Range<usize>>,
		w: &Window,
		cx: &mut Context<Self>,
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

		self.refresh_edit(w, cx);
	}
}

impl EntityInputHandler for Overlay {
	fn text_for_range(
		&mut self,
		r: Range<usize>,
		actual: &mut Option<Range<usize>>,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<String> {
		let text = self.active_text()?;
		let b = offsets(text, r);
		let start = text[..b.start].encode_utf16().count();
		let selected = &text[b];

		*actual = Some(start..start + selected.encode_utf16().count());

		Some(selected.to_owned())
	}

	fn selected_text_range(
		&mut self,
		_: bool,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<UTF16Selection> {
		self.active_text()?;

		Some(UTF16Selection { range: self.ime.selected.clone(), reversed: false })
	}

	fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
		self.ime.marked.clone()
	}

	fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
		self.ime.marked = None;
	}

	fn replace_text_in_range(
		&mut self,
		r: Option<Range<usize>>,
		s: &str,
		w: &mut Window,
		cx: &mut Context<Self>,
	) {
		self.replace_input(r, s, false, None, w, cx);
	}

	fn replace_and_mark_text_in_range(
		&mut self,
		r: Option<Range<usize>>,
		s: &str,
		selected: Option<Range<usize>>,
		w: &mut Window,
		cx: &mut Context<Self>,
	) {
		self.replace_input(r, s, true, selected, w, cx);
	}

	fn bounds_for_range(
		&mut self,
		_: Range<usize>,
		bounds: Bounds<Pixels>,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<Bounds<Pixels>> {
		Some(bounds)
	}

	fn character_index_for_point(
		&mut self,
		_: Point<Pixels>,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<usize> {
		Some(self.ime.selected.end)
	}
}

fn offsets(text: &str, utf16: Range<usize>) -> Range<usize> {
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
