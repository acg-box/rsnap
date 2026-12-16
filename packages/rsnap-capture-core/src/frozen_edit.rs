//! Portable frozen-overlay edit state owned by Rust.

mod elements;

pub use self::elements::{
	FrozenOverlayEditArrow, FrozenOverlayEditColor, FrozenOverlayEditElement,
	FrozenOverlayEditMosaic, FrozenOverlayEditPen, FrozenOverlayEditPoint, FrozenOverlayEditRect,
	FrozenOverlayEditSnapshot, FrozenOverlayEditSpotlight, FrozenOverlayEditSpotlightStyle,
	FrozenOverlayEditStrokeStyle, FrozenOverlayEditStyle, FrozenOverlayEditText,
	FrozenOverlayEditTextStyle, FrozenOverlayTextEdit, MosaicStyle,
};

use std::{mem, ops::Range};

use crate::{FrozenOverlayTextBounds, ToolbarItemKind};

const PEN_SAMPLE_MIN_DISTANCE_POINTS: f64 = 1.5;
const ARROW_MIN_DISTANCE_POINTS: f64 = 6.0;
const RECT_MIN_SIZE_POINTS: f64 = 6.0;
const TEXT_HIT_PADDING_POINTS: f64 = 4.0;
const MOSAIC_DRAG_THRESHOLD_POINTS: f64 = 3.0;

#[derive(Clone, Debug, PartialEq)]
enum ActiveFrozenOverlayEdit {
	Pen {
		points: Vec<FrozenOverlayEditPoint>,
		style: FrozenOverlayEditStrokeStyle,
	},
	Arrow {
		start: FrozenOverlayEditPoint,
		current: FrozenOverlayEditPoint,
		style: FrozenOverlayEditStrokeStyle,
	},
	Mosaic {
		anchor: FrozenOverlayEditPoint,
		current: FrozenOverlayEditPoint,
		style: MosaicStyle,
	},
	MosaicMove {
		index: usize,
		current_annotation: FrozenOverlayEditMosaic,
		drag_offset: FrozenOverlayEditPoint,
		pending_drag: Option<FrozenOverlayEditPoint>,
	},
	TextMove {
		index: usize,
		current_annotation: FrozenOverlayEditText,
		drag_offset: FrozenOverlayEditPoint,
	},
	Spotlight {
		anchor: FrozenOverlayEditPoint,
		current: FrozenOverlayEditPoint,
		style: FrozenOverlayEditSpotlightStyle,
	},
}

#[derive(Clone, Debug, PartialEq)]
enum FrozenOverlayMoveTarget {
	Mosaic { index: usize, annotation: FrozenOverlayEditMosaic },
	Text { index: usize, annotation: FrozenOverlayEditText },
}

// Additions use the end of the stack. Moves keep the original layer index.
#[derive(Debug)]
enum Change {
	Push(FrozenOverlayEditElement),
	Pop,
	Replace(usize, FrozenOverlayEditElement),
}
impl Change {
	fn apply(self, edits: &mut Vec<FrozenOverlayEditElement>) -> Self {
		match self {
			Self::Push(edit) => {
				edits.push(edit);

				Self::Pop
			},
			Self::Pop => Self::Push(edits.pop().expect("an added annotation")),
			Self::Replace(index, edit) => {
				Self::Replace(index, mem::replace(&mut edits[index], edit))
			},
		}
	}
}

/// Rust-owned frozen-overlay edit state.
#[derive(Debug, Default)]
pub struct FrozenOverlayEditSession {
	edits: Vec<FrozenOverlayEditElement>,
	undo: Vec<Change>,
	redo: Vec<Change>,
	active_interaction: Option<ActiveFrozenOverlayEdit>,
	active_text_edit: Option<FrozenOverlayTextEdit>,
}
impl FrozenOverlayEditSession {
	/// Clears all committed, redo, and active edit state.
	pub fn reset(&mut self) {
		self.edits.clear();
		self.undo.clear();
		self.redo.clear();

		self.active_interaction = None;
		self.active_text_edit = None;
	}

	/// Starts a frozen-overlay interaction for the selected toolbar tool.
	pub fn begin(
		&mut self,
		tool: ToolbarItemKind,
		point: FrozenOverlayEditPoint,
		selection: FrozenOverlayEditRect,
		style: FrozenOverlayEditStyle,
	) -> bool {
		if !selection.contains(point) {
			return false;
		}

		match tool {
			ToolbarItemKind::Pen => self.begin_pen(point, style.stroke),
			ToolbarItemKind::Arrow => self.begin_arrow(point, style.stroke),
			ToolbarItemKind::Mosaic => {
				self.begin_move(point, tool) || self.begin_mosaic(point, style.mosaic)
			},
			ToolbarItemKind::Pointer => self.begin_move(point, tool),
			ToolbarItemKind::Spotlight => self.begin_spotlight(point, style.spotlight),
			ToolbarItemKind::Text => {
				let _ = self.commit_text_edit(style.text);

				self.active_text_edit = Some(FrozenOverlayTextEdit {
					anchor: selection.clamp_point(point),
					text: String::new(),
				});

				true
			},
			ToolbarItemKind::Undo
			| ToolbarItemKind::Redo
			| ToolbarItemKind::AutoCenter
			| ToolbarItemKind::Scroll
			| ToolbarItemKind::Ocr
			| ToolbarItemKind::Copy
			| ToolbarItemKind::Save => false,
		}
	}

	/// Updates the active frozen-overlay pointer interaction.
	pub fn update(
		&mut self,
		point: FrozenOverlayEditPoint,
		selection: FrozenOverlayEditRect,
	) -> bool {
		if let Some(ActiveFrozenOverlayEdit::MosaicMove { pending_drag: Some(start), .. }) =
			&self.active_interaction
			&& start.distance_to(point) <= MOSAIC_DRAG_THRESHOLD_POINTS
		{
			return false;
		}

		let Some(active) = self.active_interaction.take() else {
			return false;
		};
		let next = match active {
			ActiveFrozenOverlayEdit::Pen { mut points, style } => {
				let clamped = selection.clamp_point(point);

				if points.last().is_some_and(|last_point| {
					last_point.distance_to(clamped) < PEN_SAMPLE_MIN_DISTANCE_POINTS
				}) {
					self.active_interaction = Some(ActiveFrozenOverlayEdit::Pen { points, style });

					return false;
				}

				points.push(clamped);

				ActiveFrozenOverlayEdit::Pen { points, style }
			},
			ActiveFrozenOverlayEdit::Arrow { start, style, .. } => ActiveFrozenOverlayEdit::Arrow {
				start,
				current: selection.clamp_point(point),
				style,
			},
			ActiveFrozenOverlayEdit::Mosaic { anchor, style, .. } => {
				ActiveFrozenOverlayEdit::Mosaic {
					anchor,
					current: selection.clamp_point(point),
					style,
				}
			},
			ActiveFrozenOverlayEdit::MosaicMove {
				index,
				mut current_annotation,
				drag_offset,
				..
			} => {
				current_annotation.rect =
					moved_rect(current_annotation.rect, drag_offset, point, selection);

				ActiveFrozenOverlayEdit::MosaicMove {
					index,
					current_annotation,
					drag_offset,
					// A drag that returns to the starting point is still a drag.
					pending_drag: None,
				}
			},
			ActiveFrozenOverlayEdit::TextMove { index, current_annotation, drag_offset } => {
				ActiveFrozenOverlayEdit::TextMove {
					index,
					current_annotation: moved_text_annotation(
						current_annotation,
						drag_offset,
						point,
						selection,
					),
					drag_offset,
				}
			},
			ActiveFrozenOverlayEdit::Spotlight { anchor, style, .. } => {
				ActiveFrozenOverlayEdit::Spotlight {
					anchor,
					current: selection.clamp_point(point),
					style,
				}
			},
		};

		self.active_interaction = Some(next);

		true
	}

	/// Discards the pointer preview and leaves the edit history unchanged.
	pub fn cancel_interaction(&mut self) -> bool {
		self.active_interaction.take().is_some()
	}

	/// Finishes the active frozen-overlay pointer interaction.
	pub fn finish(&mut self, selection: FrozenOverlayEditRect) -> bool {
		let Some(active) = self.active_interaction.take() else {
			return false;
		};

		match active {
			ActiveFrozenOverlayEdit::Pen { points, style } => self.finish_pen(points, style),
			ActiveFrozenOverlayEdit::Arrow { start, current, style } => {
				self.finish_arrow(start, current, style)
			},
			ActiveFrozenOverlayEdit::Mosaic { anchor, current, style } => {
				self.finish_mosaic(selection, anchor, current, style)
			},
			ActiveFrozenOverlayEdit::MosaicMove { pending_drag: Some(_), .. } => false,
			ActiveFrozenOverlayEdit::MosaicMove { index, current_annotation, .. } => {
				self.finish_move(index, FrozenOverlayEditElement::Mosaic(current_annotation))
			},
			ActiveFrozenOverlayEdit::TextMove { index, current_annotation, .. } => {
				self.finish_move(index, FrozenOverlayEditElement::Text(current_annotation))
			},
			ActiveFrozenOverlayEdit::Spotlight { anchor, current, style } => {
				self.finish_spotlight(selection, anchor, current, style)
			},
		}
	}

	/// Replaces a valid UTF-8 range of the active annotation during text composition.
	pub fn replace_text_range(&mut self, range: Range<usize>, text: &str) -> bool {
		let Some(edit) = &mut self.active_text_edit else { return false };

		if edit.text.get(range.clone()).is_none() {
			return false;
		}

		edit.text.replace_range(range, text);

		true
	}

	/// Appends text to the active text edit after stripping carriage returns.
	pub fn append_text(&mut self, text: &str) -> bool {
		let Some(active_text_edit) = self.active_text_edit.as_mut() else {
			return false;
		};
		let sanitized = text.replace('\r', "");

		if sanitized.is_empty() {
			return false;
		}

		active_text_edit.text.push_str(&sanitized);

		true
	}

	/// Deletes one Unicode scalar from the active text edit.
	pub fn backspace_text(&mut self) -> bool {
		self.active_text_edit
			.as_mut()
			.is_some_and(|active_text_edit| active_text_edit.text.pop().is_some())
	}

	/// Commits the active text edit using the provided style.
	pub fn commit_text_edit(&mut self, style: FrozenOverlayEditTextStyle) -> bool {
		let Some(active_text_edit) = self.active_text_edit.take() else {
			return false;
		};

		if active_text_edit.text.trim().is_empty() {
			return false;
		}

		self.add(FrozenOverlayEditElement::Text(FrozenOverlayEditText {
			anchor: active_text_edit.anchor,
			text: active_text_edit.text,
			style,
		}));

		true
	}

	/// Cancels the active text edit without committing it.
	pub fn cancel_text_edit(&mut self) {
		self.active_text_edit = None;
	}

	fn add(&mut self, edit: FrozenOverlayEditElement) {
		self.commit(Change::Push(edit));
	}

	fn commit(&mut self, change: Change) {
		self.undo.push(change.apply(&mut self.edits));
		self.redo.clear();
	}

	/// Reverses the last addition or move.
	pub fn undo(&mut self) -> bool {
		self.active_text_edit = None;

		let Some(change) = self.undo.pop() else {
			return false;
		};

		self.cancel_interaction();
		self.redo.push(change.apply(&mut self.edits));

		true
	}

	/// Restores the last redo edit.
	pub fn redo(&mut self) -> bool {
		self.active_text_edit = None;

		let Some(change) = self.redo.pop() else {
			return false;
		};

		self.cancel_interaction();
		self.undo.push(change.apply(&mut self.edits));

		true
	}

	/// Returns true if a movable annotation is under the provided point.
	#[must_use]
	pub fn contains_movable_annotation(&self, point: FrozenOverlayEditPoint) -> bool {
		self.move_target(point, ToolbarItemKind::Pointer).is_some()
	}

	/// Copies the current edit state as host-renderable data.
	#[must_use]
	pub fn snapshot(&self) -> FrozenOverlayEditSnapshot {
		let moving_mosaic = self.moving_mosaic_edit_index();
		let moving_text = self.moving_text_edit_index();

		FrozenOverlayEditSnapshot {
			can_undo: self.can_undo(),
			can_redo: self.can_redo(),
			keeps_frozen_selection_fixed: self.keeps_frozen_selection_fixed(),
			is_moving_movable_annotation: moving_mosaic.is_some() || moving_text.is_some(),
			has_active_interaction: self.active_interaction.is_some(),
			elements: self.visible_elements(moving_mosaic, moving_text),
			preview_pen: self.preview_pen(),
			preview_arrow: self.preview_arrow(),
			preview_mosaic: self.preview_mosaic(),
			preview_spotlight: self.preview_spotlight(),
			preview_text: self.preview_text(),
			active_text_edit: self.active_text_edit.clone(),
		}
	}

	fn begin_pen(
		&mut self,
		point: FrozenOverlayEditPoint,
		style: FrozenOverlayEditStrokeStyle,
	) -> bool {
		self.active_interaction = Some(ActiveFrozenOverlayEdit::Pen { points: vec![point], style });

		true
	}

	fn begin_arrow(
		&mut self,
		point: FrozenOverlayEditPoint,
		style: FrozenOverlayEditStrokeStyle,
	) -> bool {
		self.active_interaction =
			Some(ActiveFrozenOverlayEdit::Arrow { start: point, current: point, style });

		true
	}

	fn begin_mosaic(&mut self, point: FrozenOverlayEditPoint, style: MosaicStyle) -> bool {
		self.active_interaction =
			Some(ActiveFrozenOverlayEdit::Mosaic { anchor: point, current: point, style });

		true
	}

	fn begin_spotlight(
		&mut self,
		point: FrozenOverlayEditPoint,
		style: FrozenOverlayEditSpotlightStyle,
	) -> bool {
		self.active_interaction =
			Some(ActiveFrozenOverlayEdit::Spotlight { anchor: point, current: point, style });

		true
	}

	fn begin_move(&mut self, point: FrozenOverlayEditPoint, tool: ToolbarItemKind) -> bool {
		let Some(target) = self.move_target(point, tool) else {
			return false;
		};

		self.active_interaction = Some(match target {
			FrozenOverlayMoveTarget::Mosaic { index, annotation } => {
				ActiveFrozenOverlayEdit::MosaicMove {
					index,
					current_annotation: annotation,
					pending_drag: Some(point),
					drag_offset: FrozenOverlayEditPoint::new(
						point.x - annotation.rect.x,
						point.y - annotation.rect.y,
					),
				}
			},
			FrozenOverlayMoveTarget::Text { index, annotation } => {
				ActiveFrozenOverlayEdit::TextMove {
					index,
					drag_offset: FrozenOverlayEditPoint::new(
						point.x - annotation.anchor.x,
						point.y - annotation.anchor.y,
					),
					current_annotation: annotation,
				}
			},
		});

		true
	}

	fn finish_pen(
		&mut self,
		points: Vec<FrozenOverlayEditPoint>,
		style: FrozenOverlayEditStrokeStyle,
	) -> bool {
		if points.len() < 2 {
			return false;
		}

		self.add(FrozenOverlayEditElement::Pen(FrozenOverlayEditPen { points, style }));

		true
	}

	fn finish_arrow(
		&mut self,
		start: FrozenOverlayEditPoint,
		current: FrozenOverlayEditPoint,
		style: FrozenOverlayEditStrokeStyle,
	) -> bool {
		if start.distance_to(current) < ARROW_MIN_DISTANCE_POINTS {
			return false;
		}

		self.add(FrozenOverlayEditElement::Arrow(FrozenOverlayEditArrow {
			start,
			end: current,
			style,
		}));

		true
	}

	fn finish_mosaic(
		&mut self,
		selection: FrozenOverlayEditRect,
		anchor: FrozenOverlayEditPoint,
		current: FrozenOverlayEditPoint,
		style: MosaicStyle,
	) -> bool {
		let Some(annotation) = mosaic_annotation(selection.normalized_rect(anchor, current), style)
		else {
			return false;
		};

		self.add(FrozenOverlayEditElement::Mosaic(annotation));

		true
	}

	fn finish_spotlight(
		&mut self,
		selection: FrozenOverlayEditRect,
		anchor: FrozenOverlayEditPoint,
		current: FrozenOverlayEditPoint,
		style: FrozenOverlayEditSpotlightStyle,
	) -> bool {
		let rect = selection.normalized_rect(anchor, current);

		if rect.width < RECT_MIN_SIZE_POINTS || rect.height < RECT_MIN_SIZE_POINTS {
			return false;
		}

		self.add(FrozenOverlayEditElement::Spotlight(FrozenOverlayEditSpotlight { rect, style }));

		true
	}

	fn finish_move(&mut self, index: usize, annotation: FrozenOverlayEditElement) -> bool {
		if self.edits[index] == annotation {
			return false;
		}

		self.commit(Change::Replace(index, annotation));

		true
	}

	fn move_target(
		&self,
		point: FrozenOverlayEditPoint,
		tool: ToolbarItemKind,
	) -> Option<FrozenOverlayMoveTarget> {
		for (index, edit) in self.edits.iter().enumerate().rev() {
			match edit {
				FrozenOverlayEditElement::Mosaic(annotation) if annotation.rect.contains(point) => {
					return Some(FrozenOverlayMoveTarget::Mosaic {
						index,
						annotation: *annotation,
					});
				},
				FrozenOverlayEditElement::Text(annotation)
					if tool == ToolbarItemKind::Pointer
						&& text_hit_bounds(annotation).contains(point) =>
				{
					return Some(FrozenOverlayMoveTarget::Text {
						index,
						annotation: annotation.clone(),
					});
				},
				FrozenOverlayEditElement::Pen(_)
				| FrozenOverlayEditElement::Arrow(_)
				| FrozenOverlayEditElement::Mosaic(_)
				| FrozenOverlayEditElement::Spotlight(_)
				| FrozenOverlayEditElement::Text(_) => {},
			}
		}

		None
	}

	/// Returns whether the last committed edit can be undone.
	pub fn can_undo(&self) -> bool {
		!self.undo.is_empty()
	}

	/// Returns the number of committed annotations in the image.
	#[must_use]
	pub fn committed_count(&self) -> usize {
		self.edits.len()
	}

	/// Returns the number of undoable steps for host history checkpoints.
	#[must_use]
	pub fn history_depth(&self) -> usize {
		self.undo.len()
	}

	/// Discard undone operations when a host edit starts a new history branch.
	pub fn discard_redo(&mut self) {
		self.redo.clear();
	}

	/// Returns whether an undone edit can be restored.
	pub fn can_redo(&self) -> bool {
		!self.redo.is_empty()
	}

	/// Returns the text that the user is currently editing.
	pub fn active_text(&self) -> Option<&str> {
		self.active_text_edit.as_ref().map(|e| e.text.as_str())
	}

	/// Returns whether the user is drawing or moving an annotation.
	#[must_use]
	pub fn is_dragging(&self) -> bool {
		self.active_interaction.is_some()
	}

	/// Returns whether the current selection has a visible or active annotation.
	pub fn keeps_frozen_selection_fixed(&self) -> bool {
		!self.edits.is_empty()
			|| self.active_interaction.is_some()
			|| self.active_text_edit.is_some()
	}

	fn moving_mosaic_edit_index(&self) -> Option<usize> {
		match self.active_interaction {
			Some(ActiveFrozenOverlayEdit::MosaicMove { index, pending_drag: None, .. }) => {
				Some(index)
			},
			Some(
				ActiveFrozenOverlayEdit::Pen { .. }
				| ActiveFrozenOverlayEdit::Arrow { .. }
				| ActiveFrozenOverlayEdit::Mosaic { .. }
				| ActiveFrozenOverlayEdit::MosaicMove { pending_drag: Some(_), .. }
				| ActiveFrozenOverlayEdit::TextMove { .. }
				| ActiveFrozenOverlayEdit::Spotlight { .. },
			)
			| None => None,
		}
	}

	fn moving_text_edit_index(&self) -> Option<usize> {
		match self.active_interaction {
			Some(ActiveFrozenOverlayEdit::TextMove { index, .. }) => Some(index),
			Some(
				ActiveFrozenOverlayEdit::Pen { .. }
				| ActiveFrozenOverlayEdit::Arrow { .. }
				| ActiveFrozenOverlayEdit::Mosaic { .. }
				| ActiveFrozenOverlayEdit::MosaicMove { .. }
				| ActiveFrozenOverlayEdit::Spotlight { .. },
			)
			| None => None,
		}
	}

	fn visible_elements(
		&self,
		moving_mosaic: Option<usize>,
		moving_text: Option<usize>,
	) -> Vec<FrozenOverlayEditElement> {
		self.edits
			.iter()
			.enumerate()
			.filter_map(|(index, edit)| {
				if Some(index) == moving_mosaic || Some(index) == moving_text {
					None
				} else {
					Some(edit.clone())
				}
			})
			.collect()
	}

	fn preview_pen(&self) -> Option<FrozenOverlayEditPen> {
		match self.active_interaction.as_ref()? {
			ActiveFrozenOverlayEdit::Pen { points, style } => {
				Some(FrozenOverlayEditPen { points: points.clone(), style: *style })
			},
			ActiveFrozenOverlayEdit::Arrow { .. }
			| ActiveFrozenOverlayEdit::Mosaic { .. }
			| ActiveFrozenOverlayEdit::MosaicMove { .. }
			| ActiveFrozenOverlayEdit::TextMove { .. }
			| ActiveFrozenOverlayEdit::Spotlight { .. } => None,
		}
	}

	fn preview_arrow(&self) -> Option<FrozenOverlayEditArrow> {
		match self.active_interaction.as_ref()? {
			ActiveFrozenOverlayEdit::Arrow { start, current, style } => {
				Some(FrozenOverlayEditArrow { start: *start, end: *current, style: *style })
			},
			ActiveFrozenOverlayEdit::Pen { .. }
			| ActiveFrozenOverlayEdit::Mosaic { .. }
			| ActiveFrozenOverlayEdit::MosaicMove { .. }
			| ActiveFrozenOverlayEdit::TextMove { .. }
			| ActiveFrozenOverlayEdit::Spotlight { .. } => None,
		}
	}

	fn preview_mosaic(&self) -> Option<FrozenOverlayEditMosaic> {
		match self.active_interaction.as_ref()? {
			ActiveFrozenOverlayEdit::Mosaic { anchor, current, style } => {
				mosaic_annotation(normalized_rect(*anchor, *current), *style)
			},
			ActiveFrozenOverlayEdit::MosaicMove {
				current_annotation, pending_drag: None, ..
			} => Some(*current_annotation),
			ActiveFrozenOverlayEdit::Pen { .. }
			| ActiveFrozenOverlayEdit::Arrow { .. }
			| ActiveFrozenOverlayEdit::MosaicMove { pending_drag: Some(_), .. }
			| ActiveFrozenOverlayEdit::TextMove { .. }
			| ActiveFrozenOverlayEdit::Spotlight { .. } => None,
		}
	}

	fn preview_spotlight(&self) -> Option<FrozenOverlayEditSpotlight> {
		match self.active_interaction.as_ref()? {
			ActiveFrozenOverlayEdit::Spotlight { anchor, current, style } => {
				Some(FrozenOverlayEditSpotlight {
					rect: normalized_rect(*anchor, *current),
					style: *style,
				})
			},
			ActiveFrozenOverlayEdit::Pen { .. }
			| ActiveFrozenOverlayEdit::Arrow { .. }
			| ActiveFrozenOverlayEdit::Mosaic { .. }
			| ActiveFrozenOverlayEdit::MosaicMove { .. }
			| ActiveFrozenOverlayEdit::TextMove { .. } => None,
		}
	}

	fn preview_text(&self) -> Option<FrozenOverlayEditText> {
		match self.active_interaction.as_ref()? {
			ActiveFrozenOverlayEdit::TextMove { current_annotation, .. } => {
				Some(current_annotation.clone())
			},
			ActiveFrozenOverlayEdit::Pen { .. }
			| ActiveFrozenOverlayEdit::Arrow { .. }
			| ActiveFrozenOverlayEdit::Mosaic { .. }
			| ActiveFrozenOverlayEdit::MosaicMove { .. }
			| ActiveFrozenOverlayEdit::Spotlight { .. } => None,
		}
	}
}

// Show the mask only if releasing the pointer will keep it in the export.
fn mosaic_annotation(
	rect: FrozenOverlayEditRect,
	style: MosaicStyle,
) -> Option<FrozenOverlayEditMosaic> {
	(rect.width >= RECT_MIN_SIZE_POINTS && rect.height >= RECT_MIN_SIZE_POINTS)
		.then_some(FrozenOverlayEditMosaic { rect, style })
}

fn normalized_rect(
	anchor: FrozenOverlayEditPoint,
	current: FrozenOverlayEditPoint,
) -> FrozenOverlayEditRect {
	FrozenOverlayEditRect::new(
		anchor.x.min(current.x),
		anchor.y.min(current.y),
		(anchor.x - current.x).abs(),
		(anchor.y - current.y).abs(),
	)
}

fn moved_rect(
	rect: FrozenOverlayEditRect,
	drag_offset: FrozenOverlayEditPoint,
	point: FrozenOverlayEditPoint,
	selection: FrozenOverlayEditRect,
) -> FrozenOverlayEditRect {
	let origin = FrozenOverlayEditPoint::new(point.x - drag_offset.x, point.y - drag_offset.y);
	let min_x = selection.x;
	let min_y = selection.y;
	let max_x = selection.max_x() - rect.width;
	let max_y = selection.max_y() - rect.height;

	FrozenOverlayEditRect::new(
		origin.x.clamp(min_x, max_x.max(min_x)),
		origin.y.clamp(min_y, max_y.max(min_y)),
		rect.width,
		rect.height,
	)
}

fn moved_text_annotation(
	mut annotation: FrozenOverlayEditText,
	drag_offset: FrozenOverlayEditPoint,
	point: FrozenOverlayEditPoint,
	selection: FrozenOverlayEditRect,
) -> FrozenOverlayEditText {
	let bounds = text_bounds(&annotation);
	let moved = moved_rect(bounds, drag_offset, point, selection);

	annotation.anchor = FrozenOverlayEditPoint::new(moved.x, moved.y);

	annotation
}

fn text_hit_bounds(annotation: &FrozenOverlayEditText) -> FrozenOverlayEditRect {
	text_bounds(annotation).inset(-TEXT_HIT_PADDING_POINTS, -TEXT_HIT_PADDING_POINTS)
}

fn text_bounds(annotation: &FrozenOverlayEditText) -> FrozenOverlayEditRect {
	let font_size = annotation.style.font_size_points.max(1.0) as f32;
	let bounds = crate::measure_frozen_overlay_text_bounds(&annotation.text, font_size)
		.unwrap_or_else(|| {
			let width = annotation.text.chars().count().max(1) as f32 * font_size * 0.6;

			FrozenOverlayTextBounds { width, height: font_size * 1.2 }
		});

	FrozenOverlayEditRect::new(
		annotation.anchor.x,
		annotation.anchor.y,
		f64::from(bounds.width.ceil().max(1.0)),
		f64::from(bounds.height.ceil().max(1.0)),
	)
}

#[cfg(test)]
mod tests {
	use crate::frozen_edit::{
		FrozenOverlayEditColor, FrozenOverlayEditElement, FrozenOverlayEditPoint,
		FrozenOverlayEditRect, FrozenOverlayEditSession, FrozenOverlayEditStyle,
		FrozenOverlayEditTextStyle, FrozenOverlayTextEdit,
	};
	use crate::{
		FrozenOverlayExportElement, FrozenOverlayExportMosaic, MosaicStyle, ToolbarItemKind,
	};

	fn selection() -> FrozenOverlayEditRect {
		FrozenOverlayEditRect::new(10.0, 20.0, 400.0, 240.0)
	}

	fn draw_mosaic(session: &mut FrozenOverlayEditSession, style: MosaicStyle) {
		assert!(session.begin(
			ToolbarItemKind::Mosaic,
			FrozenOverlayEditPoint::new(20., 30.),
			selection(),
			FrozenOverlayEditStyle { mosaic: style, ..Default::default() },
		));
		assert!(session.update(FrozenOverlayEditPoint::new(80., 100.), selection()));
		assert!(session.finish(selection()));
	}

	#[test]
	fn pen_lifecycle_exports_visible_stroke() {
		let style = FrozenOverlayEditStyle::default();
		let mut session = FrozenOverlayEditSession::default();

		assert!(session.begin(
			ToolbarItemKind::Pen,
			FrozenOverlayEditPoint::new(20.0, 30.0),
			selection(),
			style,
		));
		assert!(session.update(FrozenOverlayEditPoint::new(40.0, 50.0), selection()));
		assert!(session.finish(selection()));

		let snapshot = session.snapshot();

		assert!(snapshot.can_undo);
		assert_eq!(snapshot.elements.len(), 1);
		assert!(matches!(snapshot.elements[0], FrozenOverlayEditElement::Pen(_)));
	}

	#[test]
	fn mosaic_effects_survive_preview_history_and_export() {
		let mut session = FrozenOverlayEditSession::default();
		let mut style = FrozenOverlayEditStyle::default();
		let mut expected = Vec::new();

		assert_eq!(style.mosaic, MosaicStyle::Solid);

		for (x, effect) in
			[(20., MosaicStyle::Solid), (100., MosaicStyle::Pixelate), (180., MosaicStyle::Blur)]
		{
			style.mosaic = effect;

			assert!(session.begin(
				ToolbarItemKind::Mosaic,
				FrozenOverlayEditPoint::new(x, 30.),
				selection(),
				style,
			));
			assert!(session.update(FrozenOverlayEditPoint::new(x + 60., 100.), selection()));
			assert_eq!(session.snapshot().preview_mosaic.unwrap().style, effect);
			assert!(session.finish(selection()));

			expected.push(FrozenOverlayExportElement::Mosaic(FrozenOverlayExportMosaic {
				rect: FrozenOverlayEditRect::new(x, 30., 60., 70.).display_rect(),
				style: effect,
			}));
		}
		for remaining in (0..expected.len()).rev() {
			assert!(session.undo());
			assert!(session.snapshot().can_redo);
			assert_eq!(session.snapshot().elements.len(), remaining);
		}
		for _ in &expected {
			assert!(session.redo());
		}

		let snapshot = session.snapshot();
		let exported: Vec<_> =
			snapshot.elements.iter().map(FrozenOverlayEditElement::export_element).collect();

		assert_eq!(exported, expected);
	}

	#[test]
	fn mosaic_preview_only_shows_rectangles_that_can_be_committed() {
		for (width, height, accepted) in [(5.5, 20., false), (20., 5.5, false), (6., 6., true)] {
			let mut session = FrozenOverlayEditSession::default();

			assert!(session.begin(
				ToolbarItemKind::Mosaic,
				FrozenOverlayEditPoint::new(20., 30.),
				selection(),
				FrozenOverlayEditStyle::default(),
			));
			assert!(session.update(FrozenOverlayEditPoint::new(50., 70.), selection()));
			assert!(session.snapshot().preview_mosaic.is_some());
			assert!(
				session.update(FrozenOverlayEditPoint::new(20. + width, 30. + height), selection())
			);
			assert_eq!(session.snapshot().preview_mosaic.is_some(), accepted);
			assert_eq!(session.finish(selection()), accepted);
			assert_eq!(session.can_undo(), accepted);
		}
	}

	#[test]
	fn mosaic_move_hides_original_while_preview_is_active() {
		let mut session = FrozenOverlayEditSession::default();

		draw_mosaic(&mut session, MosaicStyle::Blur);

		let original = session.snapshot().elements;

		assert!(session.begin(
			ToolbarItemKind::Pointer,
			FrozenOverlayEditPoint::new(30.0, 40.0),
			selection(),
			FrozenOverlayEditStyle::default(),
		));
		assert!(session.update(FrozenOverlayEditPoint::new(50., 70.), selection()));

		let snapshot = session.snapshot();
		let moved = snapshot.preview_mosaic.unwrap();

		assert!(snapshot.is_moving_movable_annotation);
		assert!(snapshot.elements.is_empty());
		assert_eq!(moved.style, MosaicStyle::Blur);
		assert_eq!(moved.rect, FrozenOverlayEditRect::new(40., 60., 60., 70.));
		assert!(session.finish(selection()));
		assert_eq!(session.snapshot().elements, [FrozenOverlayEditElement::Mosaic(moved)]);
		assert!(session.undo());
		assert_eq!(session.snapshot().elements, original);
		assert!(session.redo());
		assert_eq!(session.snapshot().elements, [FrozenOverlayEditElement::Mosaic(moved)]);
	}

	#[test]
	fn dragging_moves_only_the_topmost_mosaic_and_clicks_preserve_all_layers() {
		let mut session = FrozenOverlayEditSession::default();
		let style = FrozenOverlayEditStyle::default();
		let hit = FrozenOverlayEditPoint::new(55., 75.);
		let moved_hit = FrozenOverlayEditPoint::new(75., 85.);

		draw_mosaic(&mut session, MosaicStyle::Pixelate);

		// Start outside the first mosaic and drag back across it.
		assert!(session.begin(
			ToolbarItemKind::Mosaic,
			FrozenOverlayEditPoint::new(100., 120.),
			selection(),
			style,
		));
		assert!(session.update(FrozenOverlayEditPoint::new(40., 60.), selection()));
		assert!(session.finish(selection()));
		assert!(session.begin(ToolbarItemKind::Text, hit, selection(), style));
		assert!(session.append_text("Label"));
		assert!(session.commit_text_edit(style.text));

		let before = session.snapshot().elements;

		assert!(session.begin(ToolbarItemKind::Mosaic, hit, selection(), style));
		assert!(session.update(moved_hit, selection()));
		assert!(session.finish(selection()));

		let moved = session.snapshot().elements;

		assert_eq!(session.history_depth(), 4);
		assert_eq!(session.committed_count(), 3);
		assert_eq!(moved[0], before[0]);
		assert_eq!(moved[2], before[2]);
		assert_ne!(moved[1], before[1]);
		assert!(session.begin(ToolbarItemKind::Mosaic, moved_hit, selection(), style));
		assert!(!session.update(FrozenOverlayEditPoint::new(78., 85.), selection()));
		assert_eq!(session.snapshot().elements, moved);
		assert!(session.snapshot().preview_mosaic.is_none());
		assert!(!session.finish(selection()));
		assert_eq!(session.history_depth(), 4);
		assert_eq!(session.snapshot().elements, moved);
		assert!(session.undo());
		assert_eq!(session.snapshot().elements, before);
		assert!(session.redo());
		assert_eq!(session.snapshot().elements, moved);
		assert!(!session.can_redo());
	}

	#[test]
	fn mosaic_drag_clamps_and_preserves_style_and_history() {
		let mut session = FrozenOverlayEditSession::default();
		let style = FrozenOverlayEditStyle::default();

		draw_mosaic(&mut session, MosaicStyle::Blur);

		let original = session.snapshot().elements;

		assert!(session.begin(
			ToolbarItemKind::Mosaic,
			FrozenOverlayEditPoint::new(35., 40.),
			selection(),
			style,
		));
		assert!(session.update(FrozenOverlayEditPoint::new(800., -30.), selection()));

		let moved = session.snapshot().preview_mosaic.unwrap();

		assert_eq!(moved.rect, FrozenOverlayEditRect::new(350., 20., 60., 70.));
		assert_eq!(moved.style, MosaicStyle::Blur);
		assert!(session.finish(selection()));
		assert_eq!(session.committed_count(), 1);
		assert_eq!(session.history_depth(), 2);
		assert_eq!(session.snapshot().elements, [FrozenOverlayEditElement::Mosaic(moved)]);
		assert!(session.undo());
		assert_eq!(session.snapshot().elements, original);
		assert!(session.undo());
		assert!(!session.can_undo());
		assert!(session.redo());
		assert_eq!(session.snapshot().elements, original);
		assert!(session.redo());
		assert_eq!(session.snapshot().elements, [FrozenOverlayEditElement::Mosaic(moved)]);
		assert!(!session.can_redo());
	}

	#[test]
	fn pointer_click_cancel_and_drag_back_preserve_mosaic_and_redo() {
		let mut session = FrozenOverlayEditSession::default();
		let style = FrozenOverlayEditStyle::default();
		let hit = FrozenOverlayEditPoint::new(30., 40.);
		let away = FrozenOverlayEditPoint::new(60., 85.);

		draw_mosaic(&mut session, MosaicStyle::Solid);

		assert!(session.begin(ToolbarItemKind::Mosaic, hit, selection(), style));
		assert!(session.update(away, selection()));
		assert!(session.finish(selection()));

		let moved = session.snapshot().elements;

		assert!(session.undo());

		let before = session.snapshot();

		assert!(session.begin(ToolbarItemKind::Pointer, hit, selection(), style));
		assert!(!session.update(FrozenOverlayEditPoint::new(33., 40.), selection()));
		assert_eq!(session.snapshot().elements, before.elements);
		assert!(session.snapshot().preview_mosaic.is_none());
		assert!(!session.finish(selection()));
		assert!(session.begin(ToolbarItemKind::Mosaic, hit, selection(), style));
		assert!(session.cancel_interaction());
		assert!(!session.finish(selection()));
		assert!(session.begin(ToolbarItemKind::Mosaic, hit, selection(), style));
		assert!(session.update(away, selection()));
		assert!(session.update(hit, selection()));
		assert!(!session.finish(selection()));
		assert!(session.begin(ToolbarItemKind::Mosaic, hit, selection(), style));
		assert!(session.update(away, selection()));
		assert!(session.cancel_interaction());
		assert!(!session.finish(selection()));
		assert_eq!(session.history_depth(), 1);
		assert_eq!(session.snapshot(), before);
		assert!(session.redo());
		assert_eq!(session.snapshot().elements, moved);
		assert!(session.undo());
		assert!(session.begin(ToolbarItemKind::Mosaic, hit, selection(), style));
		assert!(!session.finish(selection()));
		assert!(session.can_redo());
		assert_eq!(session.snapshot(), before);
		assert!(session.redo());
		assert_eq!(session.snapshot().elements, moved);
	}

	#[test]
	fn text_lifecycle_commits_and_trims_empty_edits() {
		let style = FrozenOverlayEditStyle::default();
		let mut session = FrozenOverlayEditSession::default();

		assert!(session.begin(
			ToolbarItemKind::Text,
			FrozenOverlayEditPoint::new(20.0, 30.0),
			selection(),
			style,
		));
		assert!(session.append_text("  "));
		assert!(!session.commit_text_edit(FrozenOverlayEditTextStyle::default()));
		assert!(session.begin(
			ToolbarItemKind::Text,
			FrozenOverlayEditPoint::new(30.0, 40.0),
			selection(),
			style,
		));
		assert!(session.append_text("Hello"));
		assert!(session.backspace_text());
		assert!(session.append_text("o"));
		assert!(session.commit_text_edit(FrozenOverlayEditTextStyle {
			color: FrozenOverlayEditColor::White,
			..FrozenOverlayEditTextStyle::default()
		}));
		assert_eq!(session.snapshot().active_text_edit, None);
		assert!(matches!(session.snapshot().elements[0], FrozenOverlayEditElement::Text(_)));
	}

	#[test]
	fn snapshot_reports_active_text_edit() {
		let mut session = FrozenOverlayEditSession::default();

		assert!(session.begin(
			ToolbarItemKind::Text,
			FrozenOverlayEditPoint::new(20.0, 30.0),
			selection(),
			FrozenOverlayEditStyle::default(),
		));
		assert!(session.append_text("Text"));
		assert_eq!(
			session.snapshot().active_text_edit,
			Some(FrozenOverlayTextEdit {
				anchor: FrozenOverlayEditPoint::new(20.0, 30.0),
				text: String::from("Text"),
			})
		);
	}
}
