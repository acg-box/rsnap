//! The GPUI preview and the saved image use the same edit model and compositor.
mod document;

use std::{
	mem,
	ops::Range,
	sync::{Arc, Mutex},
};

use color_eyre::eyre::{OptionExt as _, Result};
use gpui::RenderImage;
use image::{Frame, RgbaImage, imageops};
use objc2_core_graphics::CGImage;

use crate::macos::{capture::window_image, scroll::ScrollImages};
use document::Document;
use rsnap_capture_core::{
	DisplayPointRect, FrozenOverlayEditElement, FrozenOverlayEditPoint, FrozenOverlayEditRect,
	FrozenOverlayEditSession, FrozenOverlayEditStyle, FrozenOverlayEditText,
	FrozenOverlayEditTextStyle, FrozenOverlayExportElement, GlobalRect, MosaicStyle, RectPoints,
	RgbaExportImage, ToolbarItemKind, frozen_overlay_export, mosaic,
};

pub(super) const TILE: u32 = 1_536;

pub(super) enum Preview {
	Native,
	Scrolling {
		region: RectPoints,
		annotated_end: u32,
		layer: Arc<RenderImage>,
		thumbnail: Arc<RenderImage>,
	},
	Tiles(Vec<(u32, Arc<RenderImage>)>),
}

// Never retain a snapshot of the growing page. A shared snapshot would force the
// stitcher to copy all previous rows on each append.
#[derive(Clone)]
enum Source {
	Frozen(Arc<RgbaExportImage>),
	Scrolling((u32, u32)),
	Stitched(Arc<RgbaExportImage>),
}
impl Source {
	fn dimensions(&self) -> (u32, u32) {
		match self {
			Self::Frozen(image) | Self::Stitched(image) => image.as_image().dimensions(),
			Self::Scrolling(size) => *size,
		}
	}

	fn image(&self) -> Result<&Arc<RgbaExportImage>> {
		match self {
			Self::Frozen(image) | Self::Stitched(image) => Ok(image),
			Self::Scrolling(_) => color_eyre::eyre::bail!("Finish scroll capture before export."),
		}
	}
}

pub(super) struct Editor {
	document: Document,
	undo: Vec<(usize, Document)>,
	redo: Vec<(usize, Document)>,
	pub offset: f32,
	edits: FrozenOverlayEditSession,
	source: Source,
	pub preview: Preview,
	pub rendering: bool,
	pub preview_failed: bool,
	pub revision: u64,
	drag_start_revision: u64,
}
impl Editor {
	pub fn new(image: RgbaExportImage) -> Self {
		Self::from_source(Source::Frozen(Arc::new(image)))
	}

	pub fn scrolling(dimensions: (u32, u32), frozen: Option<Self>) -> Self {
		let mut editor = Self::from_source(Source::Scrolling(dimensions));

		// The first frame uses the selection's point coordinates. Leave row cuts,
		// cached bitmaps and pending renders behind when starting the live page.
		if let Some(frozen) = frozen.filter(|editor| !editor.is_empty()) {
			editor.edits = frozen.edits;
		}

		editor
	}

	pub fn can_start_scroll(&self) -> bool {
		matches!(self.source, Source::Frozen(_)) && !self.document.has_cuts() && !self.dragging()
	}

	pub fn marked_source(&self) -> Option<Arc<RgbaExportImage>> {
		match &self.source {
			Source::Frozen(image) if !self.is_empty() => Some(image.clone()),
			_ => None,
		}
	}

	fn from_source(source: Source) -> Self {
		Self {
			source,
			document: Default::default(),
			undo: Vec::new(),
			redo: Vec::new(),
			edits: Default::default(),
			offset: 0.,
			preview: Preview::Native,
			rendering: false,
			preview_failed: false,
			revision: 0,
			drag_start_revision: 0,
		}
	}

	pub fn stitched(&self) -> bool {
		matches!(self.source, Source::Stitched(_))
	}

	pub fn follow_scroll(&mut self, r: GlobalRect, dimensions: (u32, u32), top: u32) {
		self.source = Source::Scrolling(dimensions);
		self.offset = top as f32 / self.scale(r);
	}

	pub fn finish_scroll(&mut self, r: GlobalRect, image: Arc<RgbaExportImage>, top: u32) {
		self.source = Source::Stitched(image);
		self.offset = top as f32 / self.scale(r);
		self.rendering = false;
	}

	pub fn invalidate_preview(&mut self) {
		self.revision = self.revision.wrapping_add(1);
	}

	pub fn is_drag_preview(&self, revision: u64) -> bool {
		self.dragging() && revision > self.drag_start_revision
	}

	pub fn can_undo(&self) -> bool {
		!self.undo.is_empty() || self.edits.can_undo()
	}

	pub fn can_redo(&self) -> bool {
		!self.redo.is_empty() || self.edits.can_redo()
	}

	pub fn is_empty(&self) -> bool {
		matches!(self.source, Source::Frozen(_))
			&& !self.document.has_cuts()
			&& !self.edits.keeps_frozen_selection_fixed()
	}

	pub fn begin(
		&mut self,
		tool: ToolbarItemKind,
		x: f64,
		y: f64,
		r: GlobalRect,
		style: FrozenOverlayEditStyle,
	) -> bool {
		// Even a press that draws nothing starts a new gesture.
		self.drag_start_revision = self.revision;

		let count = self.edits.history_depth();
		let changed =
			self.edits.begin(tool, FrozenOverlayEditPoint::new(x, y), self.rect(r), style);

		if self.edits.history_depth() != count {
			self.redo.clear();
		}

		changed
	}

	pub fn drag(&mut self, x: f64, y: f64, r: GlobalRect) -> bool {
		self.edits.update(FrozenOverlayEditPoint::new(x, y), self.rect(r))
	}

	pub fn end(&mut self, r: GlobalRect) -> bool {
		let depth = self.edits.history_depth();
		let changed = self.edits.finish(self.rect(r));

		if self.edits.history_depth() != depth {
			self.redo.clear();
		}

		changed
	}

	pub fn undo(&mut self) -> bool {
		if self.undo.last().is_some_and(|(n, _)| *n == self.edits.history_depth()) {
			let (n, previous) = self.undo.pop().expect("matched checkpoint");

			self.redo.push((n, mem::replace(&mut self.document, previous)));

			true
		} else {
			self.edits.undo()
		}
	}

	pub fn redo(&mut self) -> bool {
		if self.redo.last().is_some_and(|(n, _)| *n == self.edits.history_depth()) {
			let (n, next) = self.redo.pop().expect("matched checkpoint");

			self.undo.push((n, mem::replace(&mut self.document, next)));

			true
		} else {
			self.edits.redo()
		}
	}

	pub fn dragging(&self) -> bool {
		self.edits.is_dragging()
	}

	pub fn interacting(&self) -> bool {
		self.dragging() || self.editing_text()
	}

	pub fn cancel_drag(&mut self) -> bool {
		self.edits.cancel_interaction()
	}

	pub fn clear_redo(&mut self) {
		self.edits.discard_redo();
		self.redo.clear();
	}

	pub fn editing_text(&self) -> bool {
		self.edits.active_text().is_some()
	}

	pub fn active_text(&self) -> Option<&str> {
		self.edits.active_text()
	}

	pub fn replace_text(&mut self, r: Range<usize>, s: &str) {
		self.edits.replace_text_range(r, s);
	}

	pub fn finish_text(&mut self, style: FrozenOverlayEditTextStyle) -> bool {
		let changed = self.edits.commit_text_edit(style);

		if changed {
			self.redo.clear();
		}

		changed
	}

	pub fn dimensions(&self) -> (u32, u32) {
		let (width, height) = self.source.dimensions();

		(width, self.document.height(height))
	}

	pub fn scale(&self, r: GlobalRect) -> f32 {
		self.source.dimensions().0 as f32 / r.width as f32
	}

	// AppKit points grow upward. Fix the top at the initial viewport height and
	// extend the bottom downward so existing points and undo entries never move.
	fn rect(&self, r: GlobalRect) -> FrozenOverlayEditRect {
		let top = f64::from(r.height);
		let height = match self.source {
			Source::Frozen(_) => top,
			_ => f64::from(self.source.dimensions().1) / f64::from(self.scale(r)),
		};

		FrozenOverlayEditRect::new(0., top - height, r.width.into(), height)
	}

	pub fn scroll(&mut self, r: GlobalRect, delta: f32) {
		let limit = (self.dimensions().1 as f32 / self.scale(r) - r.height as f32).max(0.);

		self.offset = (self.offset + delta).clamp(0., limit);
	}

	pub fn source_y(&self, r: GlobalRect, y: f64) -> f64 {
		let scale = f64::from(self.scale(r));
		let pixel = (y + f64::from(self.offset)) * scale;

		f64::from(self.document.source_y(pixel as u32)) / scale + pixel.fract() / scale
	}

	pub fn cut(&mut self, rows: Range<u32>, marker: u32) -> bool {
		let height = self.dimensions().1;

		if rows.is_empty() || rows.end > height || rows == (0..height) {
			return false;
		}

		// Record the annotation depth so undo and redo can replay cuts in order.
		self.clear_redo();
		self.undo.push((self.edits.history_depth(), self.document.clone()));
		self.document.cut(rows, self.source.dimensions().1, marker);

		true
	}

	pub fn job(&self, selection: GlobalRect, text_style: FrozenOverlayEditTextStyle) -> RenderJob {
		let state = self.edits.snapshot();
		let mut elements = state.elements;

		elements.extend(state.preview_pen.map(FrozenOverlayEditElement::Pen));
		elements.extend(state.preview_arrow.map(FrozenOverlayEditElement::Arrow));
		elements.extend(state.preview_mosaic.map(FrozenOverlayEditElement::Mosaic));
		elements.extend(state.preview_spotlight.map(FrozenOverlayEditElement::Spotlight));
		elements.extend(state.preview_text.map(FrozenOverlayEditElement::Text));

		if let Some(text) = state.active_text_edit
			&& !text.text.is_empty()
		{
			elements.push(FrozenOverlayEditElement::Text(FrozenOverlayEditText {
				anchor: text.anchor,
				text: text.text,
				style: text_style,
			}));
		}

		RenderJob {
			document: self.document.clone(),
			source: self.source.clone(),
			selection: self.rect(selection).display_rect(),
			elements: elements.iter().map(FrozenOverlayEditElement::export_element).collect(),
		}
	}
}

pub(super) struct RenderJob {
	document: Document,
	source: Source,
	selection: DisplayPointRect,
	elements: Vec<FrozenOverlayExportElement>,
}
impl RenderJob {
	pub fn height(&self) -> u32 {
		self.source.dimensions().1
	}

	pub fn annotated_end(&self) -> u32 {
		let dimensions = self.source.dimensions();

		frozen_overlay_export::annotation_end(self.selection, dimensions, &self.elements)
			.unwrap_or(dimensions.1)
	}

	pub fn has_annotations(&self) -> bool {
		!self.elements.is_empty()
	}

	// Only the current viewport and the small minimap need fresh pixels. The
	// source can grow while this job waits, so keep this revision's row range.
	pub fn scroll_preview(
		&self,
		images: &Mutex<ScrollImages>,
		top: u32,
		height: u32,
	) -> Result<Preview> {
		let (width, rows) = self.source.dimensions();
		let points_per_row = self.selection.height / f64::from(rows);
		let visible = top..top + height;
		let region = if self.has_filters() {
			mosaic::preview_rows(visible, rows, points_per_row.recip() as f32)
		} else {
			visible
		};
		let top = region.start;
		let height = region.end - top;
		let (viewport, thumbnail) = {
			let images = images.lock().ok().ok_or_eyre("Scroll capture stopped.")?;
			let page = &images.sdr;
			let viewport = imageops::crop_imm(page.export(), 0, top, width, height).to_image();
			let thumb = page.preview();
			let end =
				(u64::from(rows) * u64::from(thumb.width())).div_ceil(u64::from(width)) as u32;

			(viewport, imageops::crop_imm(thumb, 0, 0, thumb.width(), end).to_image())
		};
		let rect = DisplayPointRect::new(
			0.,
			self.selection.y + f64::from(rows - top - height) * points_per_row,
			self.selection.width,
			f64::from(height) * points_per_row,
		);
		let layer =
			frozen_overlay_export::render_frozen_annotation_layer(&viewport, rect, &self.elements)?;
		let thumbnail = frozen_overlay_export::render_frozen_overlay_image(
			thumbnail,
			self.selection,
			&self.elements,
		)?;

		Ok(Preview::Scrolling {
			region: RectPoints::new(0, top, width, height),
			annotated_end: self.annotated_end(),
			layer: render_image(layer),
			thumbnail: render_image(thumbnail),
		})
	}

	pub fn has_mosaic(&self) -> bool {
		self.document.has_cuts()
			|| self.elements.iter().any(|e| matches!(e, FrozenOverlayExportElement::Mosaic(_)))
	}

	pub fn has_redactions(&self) -> bool {
		self.elements.iter().any(
			|e| matches!(e, FrozenOverlayExportElement::Mosaic(m) if m.style == MosaicStyle::Solid),
		)
	}

	fn has_filters(&self) -> bool {
		self.elements.iter().any(|element| {
			matches!(element, FrozenOverlayExportElement::Mosaic(m) if m.style != MosaicStyle::Solid)
		})
	}

	pub fn layer(&self) -> Result<Option<RgbaImage>> {
		if self.elements.is_empty() {
			return Ok(None);
		}

		rsnap_capture_core::render_frozen_annotation_layer(
			self.source.image()?.as_image(),
			self.selection,
			&self.elements,
		)
		.map(Some)
	}

	pub fn flattened(&self) -> bool {
		!matches!(self.source, Source::Frozen(_)) || self.document.has_cuts()
	}

	fn render(self) -> Result<Arc<RgbaExportImage>> {
		self.render_for_export(None)
	}

	pub fn render_for_export(self, window: Option<&CGImage>) -> Result<Arc<RgbaExportImage>> {
		let source = self.source.image()?;

		if self.elements.is_empty() && !self.document.has_cuts() && window.is_none() {
			return Ok(source.clone());
		}

		let render = |mut image: RgbaImage| {
			if self.document.has_cuts() && self.has_filters() {
				self.document.clear_omitted_rows(&mut image);
			}

			frozen_overlay_export::render_frozen_overlay_image(
				image,
				self.selection,
				&self.elements,
			)
		};
		// Native transparency can contain text outlines. Draw solid masks above
		// the window shape so all covered pixels stay fully opaque.
		let img = if let Some(window) = window {
			let shape = |image: &RgbaImage| {
				window_image::apply_rgba_shape(image, window, self.has_mosaic())
					.ok_or_eyre("Could not apply the original window shape.")
			};

			if self.has_redactions() {
				render(shape(source.as_image())?)?
			} else {
				shape(&render(source.as_image().clone())?)?
			}
		} else {
			render(source.as_image().clone())?
		};

		Ok(Arc::new(RgbaExportImage::from_image(self.document.compact(img))))
	}

	pub fn preview(self, hdr: bool) -> Result<Preview> {
		// Keep the native snapshot and its color space until an edit needs a new bitmap.
		if !self.flattened() && self.elements.is_empty() {
			return Ok(Preview::Native);
		}

		let rendered;
		let layer;
		let image = if hdr && !self.flattened() {
			layer = self.layer()?.expect("annotation layer");

			&layer
		} else {
			rendered = self.render()?;

			rendered.as_image()
		};
		// Each visible tile fits in a Metal texture, even on very tall captures.
		let mut tiles = Vec::new();

		for y in (0..image.height()).step_by(TILE as usize) {
			let h = (image.height() - y).min(TILE);
			let tile = imageops::crop_imm(image, 0, y, image.width(), h).to_image();

			tiles.push((h, render_image(tile)));
		}

		Ok(Preview::Tiles(tiles))
	}
}

pub(super) fn render_image(mut image: RgbaImage) -> Arc<RenderImage> {
	for pixel in image.pixels_mut() {
		pixel.0.swap(0, 2);
	}

	Arc::new(RenderImage::new([Frame::new(image)]))
}

#[cfg(test)]
mod tests {
	use std::sync::Mutex;

	use image::{Rgba, RgbaImage, imageops};

	use crate::macos::{
		capture::window_image,
		editor::{Editor, Preview},
		hdr,
		scroll::ScrollImages,
	};
	use rsnap_capture_core::{
		FrozenOverlayEditStyle, GlobalRect, MosaicStyle, PngCompression, RgbaExportImage,
		ScrollStitchSession, ToolbarItemKind,
	};

	#[test]
	fn intermediate_previews_belong_only_to_the_current_drag() {
		let bounds = GlobalRect::new(0, 0, 120, 90);
		let mut editor = Editor::new(RgbaExportImage::from_image(RgbaImage::new(120, 90)));
		let tool = ToolbarItemKind::Mosaic;

		assert!(editor.begin(tool, 10., 10., bounds, Default::default()));
		assert!(editor.drag(40., 45., bounds));

		editor.invalidate_preview();

		let first = editor.revision;

		assert!(editor.drag(60., 55., bounds));

		editor.invalidate_preview();

		assert!(editor.is_drag_preview(first));
		assert!(editor.cancel_drag());
		assert!(!editor.is_drag_preview(first));
		assert!(editor.begin(tool, 10., 10., bounds, Default::default()));
		assert!(editor.drag(70., 60., bounds));

		editor.invalidate_preview();

		assert!(!editor.is_drag_preview(first));

		let second = editor.revision;

		assert!(editor.end(bounds));
		assert!(!editor.is_drag_preview(second));
		assert!(editor.undo());
		assert!(!editor.is_drag_preview(second));
	}

	#[test]
	fn scroll_start_keeps_the_first_mask_and_history_but_never_inherits_cuts() {
		let r = GlobalRect::new(30, 40, 128, 120);
		let mut frozen = Editor::new(RgbaExportImage::from_image(RgbaImage::new(256, 240)));
		let style = FrozenOverlayEditStyle { mosaic: MosaicStyle::Solid, ..Default::default() };

		assert!(frozen.marked_source().is_none());
		assert!(frozen.begin(ToolbarItemKind::Mosaic, 16., 90., r, style));
		assert!(!frozen.can_start_scroll());
		assert!(frozen.drag(48., 60., r));
		assert!(frozen.end(r));
		assert!(frozen.can_start_scroll());
		assert!(frozen.marked_source().is_some());
		assert!(frozen.cut(160..200, 0));
		assert!(!frozen.can_start_scroll());
		assert!(frozen.undo());

		let mut live = Editor::scrolling((256, 240), Some(frozen));

		live.follow_scroll(r, (256, 384), 144);

		assert!(!live.can_start_scroll());
		assert!(!live.can_redo());
		assert_eq!(live.job(r, Default::default()).annotated_end(), 120);
		assert!(live.undo());
		assert!(!live.job(r, Default::default()).has_annotations());
		assert!(live.redo());
		assert_eq!(live.job(r, Default::default()).annotated_end(), 120);
	}

	#[test]
	fn live_masks_follow_odd_pixel_offsets_and_survive_finish_and_history() {
		let page = RgbaImage::from_fn(256, 620, |x, y| {
			let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519);

			Rgba([(v >> 17) as u8, (v >> 11) as u8, (v >> 21) as u8, 255])
		});
		let viewport = |y| imageops::crop_imm(&page, 0, y, 256, 240).to_image();
		let images = Mutex::new(ScrollImages {
			sdr: ScrollStitchSession::new(viewport(0), 128).unwrap(),
			hdr: None,
		});
		let r = GlobalRect::new(30, 40, 128, 120);
		let mut editor = Editor::scrolling((256, 240), None);
		let job = |editor: &Editor| editor.job(r, Default::default());
		let follow = |editor: &mut Editor, y| {
			let mut images = images.lock().unwrap();

			images.sdr.observe(viewport(y)).unwrap();

			assert_eq!(images.sdr.current_viewport_top_y(), y as i32);

			editor.follow_scroll(r, images.sdr.export().dimensions(), y);
		};
		let style = FrozenOverlayEditStyle { mosaic: MosaicStyle::Solid, ..Default::default() };

		follow(&mut editor, 83);

		assert!(editor.begin(
			ToolbarItemKind::Mosaic,
			16.,
			120. - editor.source_y(r, 76.),
			r,
			style
		));

		follow(&mut editor, 143);

		assert!(editor.drag(48., 120. - editor.source_y(r, 96.), r));
		assert!(editor.end(r));

		follow(&mut editor, 221);

		assert_eq!(job(&editor).annotated_end(), 335);

		let Preview::Scrolling { region, annotated_end, layer, thumbnail } =
			job(&editor).scroll_preview(&images, 221, 240).unwrap()
		else {
			panic!("missing live annotations")
		};
		let pixel = |data: &[u8], width: usize, x, y| -> [u8; 4] {
			let i = 4 * (width * y + x);

			data[i..i + 4].try_into().unwrap()
		};

		assert_eq!(region.y, 221);
		assert_eq!(annotated_end, 335);
		assert_eq!(pixel(layer.as_bytes(0).unwrap(), 256, 40, 13)[3], 0);
		assert_eq!(pixel(layer.as_bytes(0).unwrap(), 256, 40, 14), [0, 0, 0, 255]);
		assert_eq!(pixel(layer.as_bytes(0).unwrap(), 256, 40, 113), [0, 0, 0, 255]);
		assert_eq!(pixel(layer.as_bytes(0).unwrap(), 256, 40, 114)[3], 0);
		assert_eq!(pixel(thumbnail.as_bytes(0).unwrap(), 128, 20, 145), [0, 0, 0, 255]);

		follow(&mut editor, 111);
		follow(&mut editor, 13);

		let selected = |editor: &Editor| {
			images.lock().unwrap().sdr.selected_snapshot(job(editor).annotated_end())
		};

		assert_eq!(selected(&editor).height(), 335);
		assert!(editor.undo());
		assert_eq!(selected(&editor).height(), 253);
		assert!(editor.redo());

		editor.finish_scroll(r, selected(&editor), 13);

		assert_eq!(editor.offset, 6.5);
		assert_eq!(editor.dimensions(), (256, 335));

		let output = job(&editor).render().unwrap();

		for (x, y, pixel) in output.as_image().enumerate_pixels() {
			if (32..96).contains(&x) && (235..335).contains(&y) {
				assert_eq!(pixel.0, [0, 0, 0, 255]);
			} else {
				assert_eq!(pixel, page.get_pixel(x, y));
			}
		}

		assert!(editor.undo());
		assert_eq!(
			job(&editor).render().unwrap().as_image(),
			&imageops::crop_imm(&page, 0, 0, 256, 335).to_image()
		);
		assert!(editor.redo());
		assert_eq!(job(&editor).render().unwrap().as_image(), output.as_image());
	}

	#[test]
	fn filtered_masks_match_the_export_across_both_viewport_edges() {
		let page = RgbaImage::from_fn(256, 544, |x, y| {
			Rgba([(x ^ y) as u8, (y * 3) as u8, (x + y) as u8, 255])
		});
		let images = Mutex::new(ScrollImages {
			sdr: ScrollStitchSession::new(page, 128).unwrap(),
			hdr: None,
		});
		let r = GlobalRect::new(30, 40, 128, 120);

		for mosaic in [MosaicStyle::Pixelate, MosaicStyle::Blur] {
			let style = FrozenOverlayEditStyle { mosaic, ..Default::default() };
			let mut editor = Editor::scrolling((256, 544), None);

			editor.follow_scroll(r, (256, 544), 99);

			assert!(editor.begin(ToolbarItemKind::Mosaic, 16., 60., r, style));

			editor.follow_scroll(r, (256, 544), 201);

			assert!(editor.drag(64., -80., r));
			assert!(editor.end(r));

			editor.follow_scroll(r, (256, 544), 143);

			let job = editor.job(r, Default::default());
			let Preview::Scrolling { region, layer, .. } =
				job.scroll_preview(&images, 143, 240).unwrap()
			else {
				panic!("missing filtered preview")
			};

			editor.finish_scroll(r, images.lock().unwrap().sdr.export_snapshot(), 143);

			let full = editor.job(r, Default::default()).layer().unwrap().unwrap();
			let expected = imageops::crop_imm(&full, 0, region.y, 256, region.height).to_image();

			assert!(layer.as_bytes(0) == super::render_image(expected).as_bytes(0));
		}
	}

	#[test]
	fn stitched_edits_follow_the_viewport_through_cuts_and_history() {
		let source = RgbaImage::from_fn(256, 360, |x, y| {
			let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519);

			Rgba([(v >> 17) as u8, (v >> 11) as u8, (v >> 21) as u8, 255])
		});
		let viewport = |y| imageops::crop_imm(&source, 0, y, 256, 240).to_image();
		let mut session = ScrollStitchSession::new(viewport(0), 64).unwrap();

		session.observe(viewport(60)).unwrap();
		session.observe(viewport(120)).unwrap();

		let original = session.export_snapshot();

		assert!(original.as_image() == &source);

		let r = GlobalRect::new(30, 40, 128, 120);
		let mut editor = Editor::scrolling((256, 240), None);

		editor.finish_scroll(r, original.clone(), 0);

		let render = |editor: &Editor| editor.job(r, Default::default()).render().unwrap();

		assert!(editor.cut(60..140, 0));
		assert_eq!(editor.dimensions(), (256, 280));

		editor.scroll(r, 200.);

		assert_eq!(editor.offset, 20.);
		assert_eq!(editor.source_y(r, 20.), 80.);

		let style = FrozenOverlayEditStyle { mosaic: MosaicStyle::Solid, ..Default::default() };

		assert!(editor.begin(ToolbarItemKind::Mosaic, 10., 40., r, style));
		assert!(editor.drag(40., 20., r));
		assert!(editor.interacting());
		assert!(editor.end(r));
		assert!(!editor.interacting());
		assert!(editor.begin(ToolbarItemKind::Mosaic, 40., -35., r, style));
		assert!(editor.drag(56., -45., r));
		assert!(editor.end(r));
		assert!(editor.cut(20..30, 0));

		let output = render(&editor);

		assert_eq!(output.height(), 270);

		let png = PngCompression::Fast.encode_with_screen_scale(output.as_image(), 2_000).unwrap();
		let image = image::load_from_memory(&png).unwrap().into_rgba8();

		for (x, y, pixel) in image.enumerate_pixels() {
			match y {
				70..110 if (20..80).contains(&x) => assert_eq!(pixel.0, [0, 0, 0, 255]),
				220..240 if (80..112).contains(&x) => assert_eq!(pixel.0, [0, 0, 0, 255]),
				_ => {
					let source_y = if y < 20 {
						y
					} else if y < 50 {
						y + 10
					} else {
						y + 90
					};

					assert_eq!(pixel, source.get_pixel(x, source_y));
				},
			}
		}
		for _ in 0..4 {
			assert!(editor.undo());
		}

		assert!(render(&editor).as_image() == &source);

		for _ in 0..4 {
			assert!(editor.redo());
		}

		assert!(render(&editor).as_image() == &image);

		editor.scroll(r, 0.);

		assert_eq!(editor.offset, 15.);

		let y = f64::from(r.height) - editor.source_y(r, 97.5);

		assert!(editor.begin(ToolbarItemKind::Mosaic, 40.5, y, r, style));
		assert!(!editor.end(r));
		assert!(render(&editor).as_image() == &image);
		assert!(original.as_image() == &source);
	}

	#[test]
	fn middle_cuts_share_one_marker_until_an_edge_is_trimmed() {
		let source = RgbaImage::from_fn(80, 100, |x, y| Rgba([x as u8, y as u8, 0, 255]));
		let mut editor = Editor::new(RgbaExportImage::from_image(source.clone()));
		let bounds = GlobalRect::new(0, 0, 40, 50);
		let render = |e: &Editor| e.job(bounds, Default::default()).render().unwrap();

		assert!(editor.cut(20..60, 12));
		assert!(editor.cut(32..42, 12));
		assert_eq!(editor.dimensions(), (80, 62));
		assert_eq!(editor.source_y(bounds, 16.), 35.);

		let marked = render(&editor);
		let image = marked.as_image();

		assert!(image.rows().take(20).flatten().eq(source.rows().take(20).flatten()));
		assert!(image.rows().skip(32).flatten().eq(source.rows().skip(70).flatten()));
		assert!(image.rows().skip(20).take(12).flatten().all(|p| p[3] == 255));
		assert_ne!(image.get_pixel(40, 26), image.get_pixel(40, 20));
		assert!(editor.cut(0..20, 12));
		assert_eq!(
			render(&editor).as_image(),
			&imageops::crop_imm(&source, 0, 70, 80, 30).to_image()
		);
		assert!(editor.undo());
		assert_eq!(render(&editor).as_image(), image);
		assert!(editor.cut(32..62, 12));
		assert_eq!(
			render(&editor).as_image(),
			&imageops::crop_imm(&source, 0, 0, 80, 20).to_image()
		);
		assert!(editor.undo());
		assert!(editor.redo());
		assert_eq!(editor.dimensions(), (80, 20));
	}

	#[test]
	fn trimming_both_edges_keeps_exact_rows_and_rejects_invalid_cuts() {
		let source = RgbaImage::from_fn(32, 40, |x, y| Rgba([x as u8, y as u8, 0, 255]));
		let mut editor = Editor::new(RgbaExportImage::from_image(source.clone()));
		let bounds = GlobalRect::new(0, 0, 16, 20);
		let render = |e: &Editor| e.job(bounds, Default::default()).render().unwrap();
		let expected = imageops::crop_imm(&source, 0, 8, 32, 20).to_image();

		assert!(editor.cut(0..8, 6));
		assert!(editor.cut(20..32, 6));
		assert_eq!(editor.dimensions(), (32, 20));
		assert_eq!(editor.source_y(bounds, 0.), 4.);
		assert_eq!(render(&editor).as_image(), &expected);
		assert!(editor.undo());
		assert!(!editor.cut(0..32, 0));
		assert!(!editor.cut(4..33, 0));
		assert!(!editor.cut(1..1, 0));
		assert!(editor.redo());
		assert_eq!(render(&editor).as_image(), &expected);
		assert!(editor.undo());
		assert!(editor.undo());
		assert_eq!(render(&editor).as_image(), &source);
	}

	#[test]
	fn mosaic_moves_share_history_with_cuts_and_clicks_leave_it_intact() {
		let bounds = GlobalRect::new(0, 0, 120, 90);
		let source = RgbaImage::from_fn(120, 90, |x, y| {
			Rgba([if x % 2 == y % 2 { 255 } else { 0 }, 80, 128, 255])
		});
		let tool = ToolbarItemKind::Mosaic;
		let render = |e: &Editor| e.job(bounds, Default::default()).render().unwrap();

		for mosaic in [MosaicStyle::Solid, MosaicStyle::Pixelate, MosaicStyle::Blur] {
			let mut editor = Editor::new(RgbaExportImage::from_image(source.clone()));
			let style = FrozenOverlayEditStyle { mosaic, ..Default::default() };

			assert!(editor.begin(tool, 10., 10., bounds, style));
			assert!(editor.drag(40., 45., bounds));
			assert!(editor.end(bounds));
			assert!(editor.cut(10..25, 0));

			let before = render(&editor);

			assert_ne!(before.as_image().get_pixel(20, 55), source.get_pixel(20, 70));
			assert!(editor.begin(tool, 20., 20., bounds, style));
			assert!(editor.drag(80., 20., bounds));
			assert!(editor.end(bounds));

			let moved = render(&editor);

			assert_eq!(moved.as_image().get_pixel(20, 55), source.get_pixel(20, 70));
			assert_ne!(moved.as_image().get_pixel(80, 55), source.get_pixel(80, 70));
			assert!(editor.begin(tool, 80., 20., bounds, style));
			assert!(!editor.end(bounds));
			assert_eq!(render(&editor).as_image(), moved.as_image());
			assert!(editor.undo());
			assert_eq!(render(&editor).as_image(), before.as_image());
			assert!(editor.undo());
			assert_eq!(editor.dimensions(), source.dimensions());
			assert!(editor.undo());
			assert_eq!(render(&editor).as_image(), &source);
			assert!(matches!(
				editor.job(bounds, Default::default()).preview(true).unwrap(),
				Preview::Native
			));
			assert!(editor.redo());
			assert!(editor.redo());
			assert_eq!(render(&editor).as_image(), before.as_image());
			assert!(editor.begin(ToolbarItemKind::Pointer, 20., 20., bounds, style));
			assert!(editor.drag(50., 20., bounds));
			assert!(editor.cancel_drag());
			assert_eq!(render(&editor).as_image(), before.as_image());
			assert!(editor.can_redo());
			assert!(editor.begin(tool, 20., 20., bounds, style));
			assert!(!editor.end(bounds));
			assert!(editor.redo());
			assert_eq!(render(&editor).as_image(), moved.as_image());
		}
	}

	#[test]
	fn window_shape_follows_cuts_without_restoring_masked_colors() {
		let shape = RgbaImage::from_fn(24, 32, |x, y| {
			if x == 0 && (y == 0 || y == 31) { Rgba([0; 4]) } else { Rgba([255, 0, 0, 255]) }
		});
		let window = hdr::sdr_layer(&shape).unwrap();
		let source = RgbaImage::from_pixel(24, 32, Rgba([0, 255, 0, 255]));
		let mut editor = Editor::new(RgbaExportImage::from_image(source));
		let bounds = GlobalRect::new(0, 0, 24, 32);
		let style = FrozenOverlayEditStyle { mosaic: MosaicStyle::Solid, ..Default::default() };

		assert!(editor.begin(ToolbarItemKind::Mosaic, 1., 8., bounds, style));
		assert!(editor.drag(9., 0., bounds));
		assert!(editor.end(bounds));
		assert!(editor.cut(8..24, 0));

		let job = editor.job(bounds, Default::default());
		let rendered = job.render_for_export(Some(&window)).unwrap();
		let image = rendered.as_image();

		assert_eq!(image.dimensions(), (24, 16));
		assert_eq!(image.get_pixel(0, 0).0, [0; 4]);
		assert_eq!(image.get_pixel(0, 15).0, [0; 4]);
		assert_eq!(image.get_pixel(1, 15).0, [0, 0, 0, 255]);
		assert_eq!(image.get_pixel(9, 15).0, [0, 255, 0, 255]);
	}

	#[test]
	fn window_export_keeps_clear_corners_and_opaque_redactions() {
		let bounds = GlobalRect::new(0, 0, 64, 48);
		let shape = RgbaImage::from_fn(64, 48, |x, y| {
			let alpha = match (x.min(63 - x), y.min(47 - y)) {
				(0, 0) => 0,
				(0, 1) | (1, 0) => 128,
				(14..=24, 14..=20) =>
					if x % 2 == 0 {
						0
					} else {
						90
					},
				_ => 255,
			};

			Rgba([255, 0, 0, alpha])
		});
		let window = hdr::sdr_layer(&shape).unwrap();
		let pixels = RgbaImage::from_pixel(64, 48, Rgba([0, 255, 0, 255]));
		let mut editor = Editor::new(RgbaExportImage::from_image(pixels.clone()));
		let style = FrozenOverlayEditStyle { mosaic: MosaicStyle::Solid, ..Default::default() };

		assert!(editor.begin(ToolbarItemKind::Mosaic, 10., 10., bounds, style));
		assert!(editor.drag(30., 38., bounds));
		assert!(editor.end(bounds));

		let job = editor.job(bounds, Default::default());
		let native = hdr::sdr_layer(&pixels).unwrap();
		let composed = hdr::compose(native, Some(&job), None, Some(&window), 1_000).unwrap();
		let rgba = window_image::straight_rgba(&composed).unwrap();

		assert_eq!(rgba.get_pixel(0, 0).0, [0; 4]);
		assert_eq!(rgba.get_pixel(14, 16).0, [0, 0, 0, 255]);

		let image = job.render_for_export(Some(&window)).unwrap();
		let bytes = PngCompression::Fast.encode_with_screen_scale(image.as_image(), 1_000).unwrap();
		let png = image::load_from_memory(&bytes).unwrap().into_rgba8();

		for (x, y) in [(0, 0), (63, 0), (0, 47), (63, 47)] {
			assert_eq!(png.get_pixel(x, y).0, [0; 4]);
		}

		assert_eq!(png.get_pixel(1, 0)[3], 128);
		assert_eq!(png.get_pixel(31, 22).0, [0, 255, 0, 255]);

		for x in 14..=24 {
			assert_eq!(png.get_pixel(x, 16).0, [0, 0, 0, 255]);
		}
	}

	#[test]
	fn annotations_and_filters_cannot_recover_hidden_pixels() {
		let r = GlobalRect::new(0, 0, 96, 100);
		let render = |secret| {
			let image = RgbaImage::from_fn(96, 100, |x, y| {
				if (35..55).contains(&y) || (60..80).contains(&x) && (70..90).contains(&y) {
					Rgba(secret)
				} else {
					Rgba([88, 108, 128, 255])
				}
			});
			let mut editor = Editor::new(RgbaExportImage::from_image(image));
			// Add an overlapping blur before the mask, then draw across the mask.
			let blur = FrozenOverlayEditStyle { mosaic: MosaicStyle::Blur, ..Default::default() };
			let solid = FrozenOverlayEditStyle { mosaic: MosaicStyle::Solid, ..Default::default() };

			assert!(editor.begin(ToolbarItemKind::Mosaic, 1., 1., r, blur));
			assert!(editor.drag(75., 99., r));
			assert!(editor.end(r));
			assert!(editor.cut(35..55, 0));
			assert!(editor.begin(ToolbarItemKind::Mosaic, 80., 10., r, solid));
			assert!(editor.drag(60., 30., r));
			assert!(editor.end(r));
			assert!(editor.begin(ToolbarItemKind::Pen, 40., 20., r, Default::default()));
			assert!(editor.drag(90., 20., r));
			assert!(editor.end(r));

			let job = editor.job(r, Default::default());

			assert!(job.flattened());

			job.render().unwrap()
		};
		let first = render([255, 0, 0, 255]);
		let second = render([0, 255, 255, 0]);

		assert_eq!(first.as_image(), second.as_image());
		assert_eq!(first.as_image().get_pixel(67, 55).0, [0, 0, 0, 255]);
	}
}
