//! The GPUI preview and the saved image use the same edit model and compositor.
use std::ops::Range;
use std::sync::Arc;

use color_eyre::eyre::Result;
use gpui::RenderImage;
use image::Frame;
use image::RgbaImage;

use rsnap_capture_core::FrozenOverlayEditElement;
use rsnap_capture_core::FrozenOverlayEditPoint;
use rsnap_capture_core::{
	DisplayPointRect, FrozenOverlayEditSession, FrozenOverlayEditStyle, FrozenOverlayEditText,
	FrozenOverlayEditTextStyle, FrozenOverlayExportElement, GlobalRect, RgbaExportImage,
	ToolbarItemKind,
};

pub(super) struct Editor {
	edits: FrozenOverlayEditSession,
	base: Arc<RgbaExportImage>,
	pub preview: Option<Arc<RenderImage>>,
	pub rendering: bool,
	pub revision: u64,
}
impl Editor {
	pub fn new(image: RgbaExportImage) -> Self {
		Self {
			edits: Default::default(),
			base: Arc::new(image),
			preview: None,
			rendering: false,
			revision: 0,
		}
	}
	pub fn can_undo(&self) -> bool {
		self.edits.can_undo()
	}
	pub fn can_redo(&self) -> bool {
		self.edits.can_redo()
	}
	pub fn is_empty(&self) -> bool {
		!self.edits.keeps_frozen_selection_fixed()
	}
	pub fn begin(
		&mut self,
		tool: ToolbarItemKind,
		x: f64,
		y: f64,
		r: GlobalRect,
		style: FrozenOverlayEditStyle,
	) -> bool {
		self.edits.begin(tool, FrozenOverlayEditPoint::new(x, y), rect(r), style)
	}
	pub fn drag(&mut self, x: f64, y: f64, r: GlobalRect) -> bool {
		self.edits.update(FrozenOverlayEditPoint::new(x, y), rect(r))
	}
	pub fn end(&mut self, r: GlobalRect) -> bool {
		self.edits.finish(rect(r))
	}
	pub fn undo(&mut self) -> bool {
		self.edits.undo()
	}
	pub fn redo(&mut self) -> bool {
		self.edits.redo()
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
		self.edits.commit_text_edit(style)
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
			source: self.base.clone(),
			selection: DisplayPointRect::new(
				0.,
				0.,
				selection.width.into(),
				selection.height.into(),
			),
			elements: elements.iter().map(FrozenOverlayEditElement::export_element).collect(),
		}
	}
}

pub(super) struct RenderJob {
	source: Arc<RgbaExportImage>,
	selection: DisplayPointRect,
	elements: Vec<FrozenOverlayExportElement>,
}
impl RenderJob {
	pub fn has_mosaic(&self) -> bool {
		self.elements.iter().any(|e| matches!(e, FrozenOverlayExportElement::Mosaic(_)))
	}

	pub fn layer(&self) -> Result<Option<RgbaImage>> {
		if self.elements.is_empty() {
			return Ok(None);
		}

		rsnap_capture_core::render_frozen_annotation_layer(
			self.source.as_image(),
			self.selection,
			&self.elements,
		)
		.map(Some)
	}
	pub fn render(self) -> Result<Arc<RgbaExportImage>> {
		if self.elements.is_empty() {
			return Ok(self.source);
		}

		let img = rsnap_capture_core::render_frozen_overlay_export_rgba(
			self.source.width(),
			self.source.height(),
			self.source.as_raw(),
			self.selection,
			&self.elements,
		)?;

		Ok(Arc::new(RgbaExportImage::from_image(img)))
	}
	pub fn preview(self, hdr: bool) -> Result<Option<Arc<RenderImage>>> {
		if self.elements.is_empty() {
			return Ok(None);
		}

		let mut image = if hdr {
			let Some(layer) = self.layer()? else { return Ok(None) };

			layer
		} else {
			self.render()?.as_image().clone()
		};

		for pixel in image.pixels_mut() {
			pixel.0.swap(0, 2);
		}

		Ok(Some(Arc::new(RenderImage::new([Frame::new(image)]))))
	}
}

fn rect(r: GlobalRect) -> rsnap_capture_core::FrozenOverlayEditRect {
	rsnap_capture_core::FrozenOverlayEditRect::new(0., 0., r.width.into(), r.height.into())
}
