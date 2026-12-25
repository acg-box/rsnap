//! Retain the visible tiles. Rewinding changes the crop and the viewport
//! marker together, without re-encoding the capture or rescaling its tail.
use objc2::{MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{NSColor, NSFont, NSTextField, NSView};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CALayer;

use crate::macos::{
	editor::{Editor, Preview, TILE},
	foreground,
	material::Frame,
	overlay::Overlay,
	selection,
};
use rsnap_capture_core::{
	DisplayPointRect, GlobalRect, RectPoints, ScrollMinimapInput, scroll_stitching,
};

pub(super) struct Layers {
	viewport: Retained<CALayer>,
	images: Vec<Retained<CALayer>>,
	cut: Retained<CALayer>,
	thumb: Retained<CALayer>,
	shadow: Retained<CALayer>,
	clip: Retained<CALayer>,
	latest: Retained<CALayer>,
	marked: Retained<CALayer>,
	marker: Retained<CALayer>,
	status: Retained<NSView>,
	label: Retained<NSTextField>,
}
impl Layers {
	pub fn new(view: &NSView) -> Self {
		let root = view.layer().expect("Layer-backed capture canvas");
		let viewport = child(&root);

		viewport.setMasksToBounds(true);
		viewport.setHidden(true);

		let cut = child(&viewport);

		cut.setZPosition(1.);

		decorate(&cut, 0x3685f86b, 0x489cffff, 1.);

		let thumb = child(&viewport);

		thumb.setZPosition(2.);
		thumb.setCornerRadius(2.5);

		decorate(&thumb, 0x787878bb, 0xffffff99, 1.);

		let shadow = child(&root);

		shadow.setHidden(true);
		shadow.setShadowColor(Some(&NSColor::blackColor().CGColor()));
		shadow.setShadowRadius(5.);
		shadow.setShadowOpacity(66. / 255.);
		shadow.setShadowOffset(NSSize::new(0., -2.));

		let clip = child(&shadow);

		clip.setMasksToBounds(true);
		clip.setBorderWidth(0.5);

		let latest = child(&clip);
		let marked = child(&clip);
		let marker = child(&clip);
		let status = NSView::initWithFrame(NSView::alloc(view.mtm()), NSRect::ZERO);

		status.setWantsLayer(true);
		status.setHidden(true);

		let background = status.layer().expect("Layer-backed status");

		background.setBackgroundColor(Some(&color(0x202124e8).CGColor()));
		background.setCornerRadius(6.);

		let label = NSTextField::labelWithString(&NSString::new(), view.mtm());

		label.setTextColor(Some(&NSColor::whiteColor()));
		label.setFont(Some(&NSFont::systemFontOfSize(12.)));
		status.addSubview(&label);
		view.addSubview(&status);

		Self {
			viewport,
			images: Vec::new(),
			cut,
			thumb,
			shadow,
			clip,
			latest,
			marked,
			marker,
			status,
			label,
		}
	}

	fn tile(&mut self, index: usize, frame: NSRect, image: &CGImage, scale: f64) {
		if index == self.images.len() {
			self.images.push(child(&self.viewport));
		}

		let layer = &self.images[index];

		layer.setFrame(frame);

		foreground::set_image(layer, Some(image), scale);
	}

	pub fn viewport(
		&mut self,
		frame: NSRect,
		selection: GlobalRect,
		editor: &Editor,
		aligned: bool,
		draft: Option<RectPoints>,
	) {
		let scale = editor.scale(selection);
		let width = frame.size.width;
		let height = frame.size.height;
		let region = |a: RectPoints| {
			selection::rect(
				f64::from(a.x as f32 / scale),
				height - f64::from((a.y + a.height) as f32 / scale - editor.offset),
				f64::from(a.width as f32 / scale),
				f64::from(a.height as f32 / scale),
			)
		};

		self.viewport.setHidden(false);
		self.viewport.setFrame(frame);
		self.viewport.setBackgroundColor(
			if editor.stitched() { Some(color(0x212328ff).CGColor()) } else { None }.as_deref(),
		);

		let mut used = 0;

		match &editor.preview {
			Preview::Scrolling { region: area, layer, .. } if aligned => {
				self.tile(used, region(*area), layer, scale.into());

				used += 1;
			},
			Preview::Tiles(tiles) =>
				for (i, (rows, image)) in tiles.iter().enumerate() {
					let top = f64::from((i as u32 * TILE) as f32 / scale - editor.offset);
					let h = f64::from(*rows as f32 / scale);

					if top < height && top + h > 0. {
						self.tile(
							used,
							selection::rect(0., height - top - h, width, h),
							image,
							scale.into(),
						);

						used += 1;
					}
				},
			_ => {},
		}

		for layer in self.images.drain(used..) {
			layer.removeFromSuperlayer();
		}

		self.cut.setHidden(draft.is_none());

		if let Some(area) = draft {
			self.cut.setFrame(region(area));
		}

		let full = f64::from(editor.dimensions().1 as f32 / scale);
		let show = editor.stitched() && full > height;

		self.thumb.setHidden(!show);

		if show {
			let h = (height * height / full).max(12.).min(height);
			let top = (height - h) * f64::from(editor.offset) / (full - height);

			self.thumb.setFrame(selection::rect(width - 6., height - top - h, 5., h));
		}
	}

	pub fn hide_viewport(&mut self) {
		self.viewport.setHidden(true);

		for layer in self.images.drain(..) {
			layer.removeFromSuperlayer();
		}
	}

	pub fn status(&self, screen: NSSize, toolbar: Frame, above: bool, message: Option<String>) {
		let Some(message) = message else {
			self.status.setHidden(true);

			return;
		};
		let (x, y, w, h) = toolbar;
		let top = y - 26.;
		let bottom = y + h + 4.;
		let fits = f64::from(bottom) + 22. <= screen.height;
		let y = if (above && top >= 0.) || !fits { top.max(6.) } else { bottom };

		if self.label.stringValue().to_string() != message {
			self.label.setStringValue(&NSString::from_str(&message));
			self.label.sizeToFit();
		}

		let text = self.label.frame().size;
		let width = text.width.ceil() + 16.;
		let x =
			(f64::from(x + w * 0.5) - width * 0.5).clamp(6., (screen.width - width - 6.).max(6.));

		self.status.setFrame(selection::rect(x, screen.height - f64::from(y) - 22., width, 22.));
		self.label.setFrameOrigin(NSPoint::new(8., ((22. - text.height) * 0.5).floor()));
		self.status.setHidden(false);
	}
}

impl Overlay {
	pub(super) fn minimap(&self, r: GlobalRect, dark: bool) -> Option<()> {
		let preview = &self.scroll.as_ref()?.preview;
		let (output_width, output_height) = self.scroll_dimensions(preview);
		let image = match self.editor.as_ref().map(|e| &e.preview) {
			Some(Preview::Scrolling { thumbnail, .. }) => thumbnail,
			_ if self.editor.as_ref().is_some_and(|e| e.rendering || e.preview_failed) =>
				return None,
			_ => &preview.image,
		};
		let m = self.frame.monitor;
		let plan = rsnap_capture_core::scroll_minimap_plan(ScrollMinimapInput {
			selection: DisplayPointRect::new(
				(r.x - m.origin.x).into(),
				f64::from(m.height) - f64::from(r.y - m.origin.y) - f64::from(r.height),
				r.width.into(),
				r.height.into(),
			),
			bounds: DisplayPointRect::new(0., 0., m.width.into(), m.height.into()),
			export_width: output_width.into(),
			export_height: output_height.into(),
			preferred_width: 96.,
			minimum_width: 44.,
			gap: 10.,
			margin: 10.,
			image_inset: 0.,
			viewport_top_pixels: preview.top.into(),
			viewport_height_pixels: preview.viewport_height.into(),
		})?;
		let f = plan.image_frame;
		let radius = 8_f64.min(f.width.min(f.height) / 2.);
		let layers = &self.layers;

		layers.shadow.setFrame(selection::rect(f.x, f.y, f.width, f.height));
		layers.clip.setFrame(selection::rect(0., 0., f.width, f.height));
		layers.clip.setCornerRadius(radius);
		layers
			.clip
			.setBorderColor(Some(&color(if dark { 0xffffff59 } else { 0x00000038 }).CGColor()));

		let rows = scroll_stitching::preview_height(
			output_height,
			CGImage::width(Some(image)) as u32,
			output_width,
		);
		let paint = |layer: &CALayer, bitmap: &CGImage| {
			let available = CGImage::height(Some(bitmap));
			let visible = available.min(rows as usize);
			let h = f.height * visible as f64 / f64::from(rows);
			// Keep the raster extent identical when the same endpoint is reached
			// from either direction. A clipped, taller layer changes edge sampling.
			let crop = (available > visible)
				.then(|| {
					CGImage::with_image_in_rect(
						Some(bitmap),
						selection::rect(
							0.,
							0.,
							CGImage::width(Some(bitmap)) as f64,
							visible as f64,
						),
					)
				})
				.flatten();

			layer.setFrame(selection::rect(0., f.height - h, f.width, h));

			foreground::set_image(
				layer,
				Some(crop.as_deref().unwrap_or(bitmap)),
				m.scale_factor().into(),
			);
		};

		// The edited thumbnail can lag the live page. Fill just the new rows
		// beneath it until the corresponding edits have rendered.
		if CGImage::height(Some(image)) < rows as usize {
			paint(&layers.latest, &preview.image);
		} else {
			foreground::set_image(&layers.latest, None, 1.);
		}

		paint(&layers.marked, image);

		let marker = plan.viewport_frame.filter(|a| a.height < f.height - 0.5);

		layers.marker.setHidden(marker.is_none());

		if let Some(a) = marker {
			let accent = if dark { 0x54acff00 } else { 0x007aff00 };

			layers.marker.setFrame(selection::rect(0., a.y - f.y, f.width, a.height));
			layers.marker.setCornerRadius(radius.min(a.height / 2.));

			decorate(&layers.marker, accent | 20, accent | 255, 1.5_f64.min(a.height / 2.));
		}

		Some(())
	}

	pub(super) fn update_minimap(&self, r: Option<GlobalRect>, dark: bool) {
		let visible = r.and_then(|selection| self.minimap(selection, dark)).is_some();

		self.layers.shadow.setHidden(!visible);

		if !visible {
			foreground::set_image(&self.layers.marked, None, 1.);
			foreground::set_image(&self.layers.latest, None, 1.);
		}
	}
}

fn child(parent: &CALayer) -> Retained<CALayer> {
	let layer = CALayer::new();

	parent.addSublayer(&layer);

	layer
}

fn color(value: u32) -> Retained<NSColor> {
	let c = nsh_core::color::rgba(value);

	NSColor::colorWithSRGBRed_green_blue_alpha(c.r.into(), c.g.into(), c.b.into(), c.a.into())
}

fn decorate(layer: &CALayer, fill: u32, stroke: u32, width: f64) {
	layer.setBackgroundColor(Some(&color(fill).CGColor()));
	layer.setBorderWidth(width);
	layer.setBorderColor(Some(&color(stroke).CGColor()));
}
