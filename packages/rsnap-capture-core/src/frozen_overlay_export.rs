//! Portable frozen-overlay export compositing used by native hosts.

mod model;
mod stroke_raster;

pub use model::{
	FrozenOverlayExportArrow, FrozenOverlayExportElement, FrozenOverlayExportMosaic,
	FrozenOverlayExportPen, FrozenOverlayExportPoint, FrozenOverlayExportSpotlight,
	FrozenOverlayExportSpotlightStyle, FrozenOverlayExportStrokeStyle, FrozenOverlayExportText,
	FrozenOverlayExportTextStyle,
};

use std::f32::consts::PI;

use color_eyre::eyre::{self, Result};
use image::{Rgba, RgbaImage};

use crate::{
	DisplayPointRect, MosaicStyle, RectPoints, mosaic,
	point::PixelPoint,
	text_rendering::{self, RasterTextAnnotation},
};

const SPOTLIGHT_VISIBLE_NUMERATOR: u16 = 173;
const STROKE_EXPORT_ALPHA: f32 = 0.96;
const DARK_TEXT_SHADOW_RGBA: [u8; 4] = [0, 0, 0, 115];
const LIGHT_TEXT_SHADOW_RGBA: [u8; 4] = [255, 255, 255, 122];

#[derive(Clone, Copy, Debug)]
struct ArrowGeometry {
	shaft_end: PixelPoint,
	head_left: PixelPoint,
	head_right: PixelPoint,
}

#[derive(Clone, Copy, Debug)]
struct FloatRect {
	x: f32,
	y: f32,
	width: f32,
	height: f32,
}

#[derive(Clone, Copy, Debug)]
struct ExportTransform {
	selection: DisplayPointRect,
	image_width: u32,
	image_height: u32,
	scale_x: f64,
	scale_y: f64,
}
impl ExportTransform {
	fn new(selection: DisplayPointRect, image_width: u32, image_height: u32) -> Result<Self> {
		eyre::ensure!(
			image_width > 0 && image_height > 0,
			"frozen-overlay export image dimensions must be non-empty"
		);
		eyre::ensure!(
			valid_rect(selection),
			"frozen-overlay export selection must be finite and non-empty"
		);

		Ok(Self {
			selection,
			image_width,
			image_height,
			scale_x: f64::from(image_width) / selection.width,
			scale_y: f64::from(image_height) / selection.height,
		})
	}

	fn scalar_scale(self) -> f32 {
		((self.scale_x + self.scale_y) * 0.5) as f32
	}

	fn point_to_pixels(self, point: FrozenOverlayExportPoint) -> Option<PixelPoint> {
		if !point.x.is_finite() || !point.y.is_finite() {
			return None;
		}

		let x = (point.x - self.selection.x) * self.scale_x;
		let y = (self.selection.y + self.selection.height - point.y) * self.scale_y;

		f64_pair_to_pixel_point(x, y)
	}

	fn float_rect(self, rect: DisplayPointRect) -> Option<FloatRect> {
		if !valid_rect(rect) {
			return None;
		}

		let x = (rect.x - self.selection.x) * self.scale_x;
		let y = (self.selection.y + self.selection.height - (rect.y + rect.height)) * self.scale_y;
		let width = rect.width * self.scale_x;
		let height = rect.height * self.scale_y;
		let origin = f64_pair_to_pixel_point(x, y)?;
		let size = f64_pair_to_pixel_point(width, height)?;

		Some(FloatRect { x: origin.x, y: origin.y, width: size.x, height: size.y })
	}

	fn integral_image_rect(self, rect: DisplayPointRect) -> Option<RectPoints> {
		let rect = self.float_rect(rect)?;
		let left = rect.x.floor().max(0.0);
		let top = rect.y.floor().max(0.0);
		let right = (rect.x + rect.width).ceil().min(self.image_width as f32);
		let bottom = (rect.y + rect.height).ceil().min(self.image_height as f32);

		if left >= right || top >= bottom {
			return None;
		}

		Some(RectPoints {
			x: left as u32,
			y: top as u32,
			width: (right - left) as u32,
			height: (bottom - top) as u32,
		})
	}
}

/// First row below the annotations at the native export scale. Only the spotlight
/// window contributes to this boundary. Its scrim covers the full page.
pub fn annotation_end(
	selection: DisplayPointRect,
	dimensions: (u32, u32),
	elements: &[FrozenOverlayExportElement],
) -> Result<u32> {
	let transform = ExportTransform::new(selection, dimensions.0, dimensions.1)?;
	let scale = transform.scalar_scale();
	let bottom = |element: &FrozenOverlayExportElement| -> Option<f32> {
		Some(match element {
			FrozenOverlayExportElement::Mosaic(m) => {
				let rect = transform.integral_image_rect(m.rect)?;

				(rect.y + rect.height) as f32
			},
			FrozenOverlayExportElement::Spotlight(s) => {
				let rect = transform.float_rect(s.rect)?;

				rect.y + rect.height.max(s.style.border_width_points * scale)
			},
			FrozenOverlayExportElement::Pen(p) => {
				let y = p
					.points
					.iter()
					.filter_map(|point| transform.point_to_pixels(*point))
					.map(|point| point.y)
					.reduce(f32::max)?;

				y + (p.style.stroke_width_points * scale * 0.5).max(0.5)
			},
			FrozenOverlayExportElement::Arrow(a) => {
				let start = transform.point_to_pixels(a.start)?;
				let end = transform.point_to_pixels(a.end)?;
				let geometry = arrow_geometry(start, end, a.style.stroke_width_points, transform)?;

				start.y.max(end.y).max(geometry.head_left.y).max(geometry.head_right.y)
					+ (a.style.stroke_width_points * scale * 0.7).max(0.5)
			},
			FrozenOverlayExportElement::Text(t) => {
				let anchor = transform.point_to_pixels(t.anchor)?;
				let bounds = text_rendering::measure_frozen_overlay_text_bounds(
					&t.text,
					(t.style.font_size_points * scale).max(1.),
				)?;

				anchor.y + bounds.height + scale.max(1.)
			},
		})
	};

	Ok((elements.iter().filter_map(bottom).fold(0., f32::max).ceil() as u32).min(dimensions.1))
}

/// Composites committed frozen-overlay annotations into a row-major RGBA export image.
///
/// The compositor intentionally mirrors the native host's previous export order:
/// mosaics first, spotlight scrim/restores second, then pen, arrow, and text annotations.
pub fn render_frozen_overlay_export_rgba(
	width: u32,
	height: u32,
	rgba: &[u8],
	selection: DisplayPointRect,
	elements: &[FrozenOverlayExportElement],
) -> Result<RgbaImage> {
	let image = rgba_image_from_bytes(width, height, rgba)?;

	render_frozen_overlay_image(image, selection, elements)
}

/// Apply annotations to an owned RGBA image without copying its pixels.
pub fn render_frozen_overlay_image(
	image: RgbaImage,
	selection: DisplayPointRect,
	elements: &[FrozenOverlayExportElement],
) -> Result<RgbaImage> {
	render_annotations(image, selection, elements, None)
}

/// Render annotations onto a transparent layer for compositing over native HDR pixels.
pub fn render_frozen_annotation_layer(
	source: &RgbaImage,
	selection: DisplayPointRect,
	elements: &[FrozenOverlayExportElement],
) -> Result<RgbaImage> {
	render_annotations(
		RgbaImage::new(source.width(), source.height()),
		selection,
		elements,
		Some(source),
	)
}

fn render_annotations(
	mut image: RgbaImage,
	selection: DisplayPointRect,
	elements: &[FrozenOverlayExportElement],
	layer_source: Option<&RgbaImage>,
) -> Result<RgbaImage> {
	let transform = ExportTransform::new(selection, image.width(), image.height())?;

	apply_mosaics(&mut image, layer_source, transform, elements);
	apply_spotlights(&mut image, transform, elements, layer_source.is_some());
	render_pen_annotations(&mut image, transform, elements);
	render_arrow_annotations(&mut image, transform, elements);
	render_text_annotations(&mut image, transform, elements);

	Ok(image)
}

fn rgba_image_from_bytes(width: u32, height: u32, rgba: &[u8]) -> Result<RgbaImage> {
	let expected_len = usize::try_from(width)
		.ok()
		.zip(usize::try_from(height).ok())
		.and_then(|(width, height)| width.checked_mul(height))
		.and_then(|pixels| pixels.checked_mul(4))
		.ok_or_else(|| eyre::eyre!("frozen-overlay export dimensions overflow"))?;

	eyre::ensure!(
		rgba.len() == expected_len,
		"frozen-overlay export byte length mismatch: expected {} got {}",
		expected_len,
		rgba.len()
	);

	RgbaImage::from_raw(width, height, rgba.to_vec())
		.ok_or_else(|| eyre::eyre!("frozen-overlay export RGBA payload is invalid"))
}

fn apply_mosaics(
	image: &mut RgbaImage,
	layer_source: Option<&RgbaImage>,
	transform: ExportTransform,
	elements: &[FrozenOverlayExportElement],
) {
	let mut masks = Vec::new();

	for element in elements {
		let FrozenOverlayExportElement::Mosaic(annotation) = element else {
			continue;
		};
		let Some(rect) = transform.integral_image_rect(annotation.rect) else {
			continue;
		};

		// Seed the HDR layer once, before any overlapping masks modify the pixels.
		if let Some(source) = layer_source
			&& annotation.style != MosaicStyle::Solid
		{
			copy_rect(image, source, rect);
		}

		masks.push((rect, annotation.style));
	}

	mosaic::render(image, &masks, transform.scalar_scale());
}

fn apply_spotlights(
	image: &mut RgbaImage,
	transform: ExportTransform,
	elements: &[FrozenOverlayExportElement],
	layer: bool,
) {
	let spotlights = elements
		.iter()
		.filter_map(|element| match element {
			FrozenOverlayExportElement::Spotlight(annotation) => Some(annotation),
			_ => None,
		})
		.collect::<Vec<_>>();

	if spotlights.is_empty() {
		return;
	}

	let original = image.clone();

	dim_image_for_spotlight(image, layer);

	for spotlight in &spotlights {
		if let Some(rect) = transform.integral_image_rect(spotlight.rect) {
			copy_rect(image, &original, rect);
		}
	}
	for spotlight in spotlights {
		render_spotlight_border(image, transform, spotlight.rect, spotlight.style);
	}
}

fn dim_image_for_spotlight(image: &mut RgbaImage, layer: bool) {
	for pixel in image.pixels_mut() {
		if layer && pixel[3] == 0 {
			*pixel = Rgba([0, 0, 0, (255 - SPOTLIGHT_VISIBLE_NUMERATOR) as u8]);

			continue;
		}

		for channel in 0..3 {
			pixel[channel] =
				((u16::from(pixel[channel]) * SPOTLIGHT_VISIBLE_NUMERATOR) / 255) as u8;
		}
	}
}

fn copy_rect(image: &mut RgbaImage, original: &RgbaImage, destination: RectPoints) {
	let row_stride = image.width() as usize * 4;
	let left_byte = destination.x as usize * 4;
	let copy_len = destination.width as usize * 4;
	let original_bytes = original.as_raw();
	let image_bytes = image.as_mut();

	for row in destination.y..destination.y + destination.height {
		let start = row as usize * row_stride + left_byte;
		let end = start + copy_len;

		image_bytes[start..end].copy_from_slice(&original_bytes[start..end]);
	}
}

fn render_spotlight_border(
	image: &mut RgbaImage,
	transform: ExportTransform,
	rect: DisplayPointRect,
	style: FrozenOverlayExportSpotlightStyle,
) {
	let line_width = style.border_width_points * transform.scalar_scale();

	if line_width <= f32::EPSILON {
		return;
	}

	let Some(rect) = transform.float_rect(rect) else {
		return;
	};
	let inset = line_width * 0.5;
	let left = rect.x + inset;
	let right = rect.x + rect.width - inset;
	let top = rect.y + inset;
	let bottom = rect.y + rect.height - inset;
	let color = with_scaled_alpha(style.border_rgba, STROKE_EXPORT_ALPHA);

	stroke_raster::draw_segments(
		image,
		&[
			(PixelPoint::new(left, top), PixelPoint::new(right, top)),
			(PixelPoint::new(right, top), PixelPoint::new(right, bottom)),
			(PixelPoint::new(right, bottom), PixelPoint::new(left, bottom)),
			(PixelPoint::new(left, bottom), PixelPoint::new(left, top)),
		],
		line_width,
		Rgba(color),
	);
}

fn render_pen_annotations(
	image: &mut RgbaImage,
	transform: ExportTransform,
	elements: &[FrozenOverlayExportElement],
) {
	for element in elements {
		let FrozenOverlayExportElement::Pen(annotation) = element else {
			continue;
		};
		let points = annotation
			.points
			.iter()
			.filter_map(|point| transform.point_to_pixels(*point))
			.collect::<Vec<_>>();
		let color = Rgba(with_scaled_alpha(annotation.style.rgba, STROKE_EXPORT_ALPHA));

		stroke_raster::draw_polyline(
			image,
			&points,
			annotation.style.stroke_width_points * transform.scalar_scale(),
			color,
		);
	}
}

fn render_arrow_annotations(
	image: &mut RgbaImage,
	transform: ExportTransform,
	elements: &[FrozenOverlayExportElement],
) {
	for element in elements {
		let FrozenOverlayExportElement::Arrow(annotation) = element else {
			continue;
		};

		render_arrow_annotation(image, transform, *annotation);
	}
}

fn render_arrow_annotation(
	image: &mut RgbaImage,
	transform: ExportTransform,
	annotation: FrozenOverlayExportArrow,
) {
	let Some(start) = transform.point_to_pixels(annotation.start) else {
		return;
	};
	let Some(end) = transform.point_to_pixels(annotation.end) else {
		return;
	};
	let Some(geometry) =
		arrow_geometry(start, end, annotation.style.stroke_width_points, transform)
	else {
		return;
	};
	let stroke_width = annotation.style.stroke_width_points * 1.4 * transform.scalar_scale();
	let color = Rgba(with_scaled_alpha(annotation.style.rgba, STROKE_EXPORT_ALPHA));

	stroke_raster::draw_segments(
		image,
		&[(start, geometry.shaft_end), (end, geometry.head_left), (end, geometry.head_right)],
		stroke_width,
		color,
	);
}

fn render_text_annotations(
	image: &mut RgbaImage,
	transform: ExportTransform,
	elements: &[FrozenOverlayExportElement],
) {
	for element in elements {
		let FrozenOverlayExportElement::Text(annotation) = element else {
			continue;
		};

		render_text_annotation(image, transform, annotation);
	}
}

fn render_text_annotation(
	image: &mut RgbaImage,
	transform: ExportTransform,
	annotation: &FrozenOverlayExportText,
) {
	if annotation.text.trim().is_empty() {
		return;
	}

	let Some(anchor) = transform.point_to_pixels(annotation.anchor) else {
		return;
	};
	let font_size_px = (annotation.style.font_size_points * transform.scalar_scale()).max(1.0);
	let shadow_anchor = PixelPoint::new(anchor.x, anchor.y + transform.scalar_scale().max(1.0));
	let shadow = RasterTextAnnotation {
		anchor_px: shadow_anchor,
		font_size_px,
		fill_rgba: text_shadow_rgba(annotation.style.rgba),
		text: annotation.text.as_str(),
	};
	let fill = RasterTextAnnotation {
		anchor_px: anchor,
		font_size_px,
		fill_rgba: annotation.style.rgba,
		text: annotation.text.as_str(),
	};

	text_rendering::render_text_annotations(image, &[shadow, fill]);
}

fn text_shadow_rgba(fill: [u8; 4]) -> [u8; 4] {
	if fill[0] <= 40 && fill[1] <= 40 && fill[2] <= 40 {
		LIGHT_TEXT_SHADOW_RGBA
	} else {
		DARK_TEXT_SHADOW_RGBA
	}
}

fn with_scaled_alpha(mut rgba: [u8; 4], scale: f32) -> [u8; 4] {
	rgba[3] = (f32::from(rgba[3]) * scale).round().clamp(0.0, 255.0) as u8;

	rgba
}

fn arrow_geometry(
	start: PixelPoint,
	end: PixelPoint,
	stroke_width_points: f32,
	transform: ExportTransform,
) -> Option<ArrowGeometry> {
	let distance = start.distance(end);

	if distance <= f32::EPSILON {
		return None;
	}

	let stroke_width = stroke_width_points * 1.4 * transform.scalar_scale();
	let head_length = (stroke_width * 4.2).max(16.0 * transform.scalar_scale()).min(distance * 0.9);
	let head_spread = PI / 7.0;
	let angle = (end.y - start.y).atan2(end.x - start.x);
	let direction = PixelPoint::new(angle.cos(), angle.sin());
	let shaft_end = PixelPoint::new(
		end.x - direction.x * head_length * 0.72,
		end.y - direction.y * head_length * 0.72,
	);

	Some(ArrowGeometry {
		shaft_end,
		head_left: PixelPoint::new(
			end.x - (angle - head_spread).cos() * head_length,
			end.y - (angle - head_spread).sin() * head_length,
		),
		head_right: PixelPoint::new(
			end.x - (angle + head_spread).cos() * head_length,
			end.y - (angle + head_spread).sin() * head_length,
		),
	})
}

fn valid_rect(rect: DisplayPointRect) -> bool {
	rect.x.is_finite()
		&& rect.y.is_finite()
		&& rect.width.is_finite()
		&& rect.height.is_finite()
		&& rect.width > 0.0
		&& rect.height > 0.0
}

fn f64_pair_to_pixel_point(x: f64, y: f64) -> Option<PixelPoint> {
	if x.is_finite()
		&& y.is_finite()
		&& x >= f64::from(f32::MIN)
		&& y >= f64::from(f32::MIN)
		&& x <= f64::from(f32::MAX)
		&& y <= f64::from(f32::MAX)
	{
		Some(PixelPoint::new(x as f32, y as f32))
	} else {
		None
	}
}

#[cfg(test)]
mod tests {
	use image::{Rgba, RgbaImage};

	use crate::{
		DisplayPointRect, MosaicStyle,
		frozen_overlay_export::{
			FrozenOverlayExportArrow, FrozenOverlayExportElement, FrozenOverlayExportMosaic,
			FrozenOverlayExportPen, FrozenOverlayExportPoint, FrozenOverlayExportSpotlight,
			FrozenOverlayExportSpotlightStyle, FrozenOverlayExportStrokeStyle,
			FrozenOverlayExportText, FrozenOverlayExportTextStyle,
		},
	};

	#[test]
	fn rewind_keeps_text_shadows_stroke_edges_and_arrowheads() {
		let selection = DisplayPointRect::new(0., -220.5, 150., 320.5);
		let point = FrozenOverlayExportPoint::new;
		let style = FrozenOverlayExportStrokeStyle { stroke_width_points: 5., rgba: [255; 4] };
		let annotations = [
			FrozenOverlayExportElement::Pen(FrozenOverlayExportPen {
				points: vec![point(20., 16.), point(48., -104.25), point(60., -24.)],
				style,
			}),
			FrozenOverlayExportElement::Arrow(FrozenOverlayExportArrow {
				start: point(15., -80.),
				end: point(102., -80.),
				style,
			}),
			FrozenOverlayExportElement::Text(FrozenOverlayExportText {
				anchor: point(16., -90.),
				text: "Row 1\nRow 2".into(),
				style: FrozenOverlayExportTextStyle { font_size_points: 18., rgba: [255; 4] },
			}),
		];
		let image = RgbaImage::new(300, 641);

		for element in annotations {
			let elements = [element];
			let end = super::annotation_end(selection, image.dimensions(), &elements).unwrap();
			let layer =
				super::render_frozen_annotation_layer(&image, selection, &elements).unwrap();
			let last = layer
				.enumerate_pixels()
				.filter(|(_, _, pixel)| pixel[3] > 0)
				.map(|(_, y, _)| y)
				.max()
				.unwrap();

			assert!(end > last && end < 510, "{elements:?} ends at {last}, boundary {end}");
		}

		let spotlight = FrozenOverlayExportElement::Spotlight(FrozenOverlayExportSpotlight {
			rect: DisplayPointRect::new(8., -71.5, 120., 35.),
			style: FrozenOverlayExportSpotlightStyle {
				border_width_points: 3.,
				border_rgba: [255; 4],
			},
		});

		assert_eq!(
			super::annotation_end(selection, image.dimensions(), &[spotlight]).unwrap(),
			343
		);
	}

	#[test]
	fn overlapping_filters_cannot_sample_solid_redactions_in_sdr_or_hdr() {
		let selection = DisplayPointRect::new(10., 20., 64., 32.);
		let mask = |rect, style| {
			FrozenOverlayExportElement::Mosaic(FrozenOverlayExportMosaic { rect, style })
		};
		let solid = mask(DisplayPointRect::new(33.3, 28., 9.2, 12.), MosaicStyle::Solid);
		let filtered = DisplayPointRect::new(5., 24., 60., 24.);
		let mut elements =
			[solid, mask(filtered, MosaicStyle::Pixelate), mask(filtered, MosaicStyle::Blur)];
		let clear = RgbaImage::from_pixel(64, 32, Rgba([80, 150, 200, 255]));
		let mut sensitive = clear.clone();

		for y in 12..24 {
			for x in 23..33 {
				sensitive.put_pixel(x, y, Rgba([255, 0, 0, 255]));
			}
		}
		for _ in 0..2 {
			let render = |image: &RgbaImage| {
				let sdr = super::render_frozen_overlay_export_rgba(
					image.width(),
					image.height(),
					image.as_raw(),
					selection,
					&elements,
				)
				.unwrap();
				let hdr =
					super::render_frozen_annotation_layer(image, selection, &elements).unwrap();

				(sdr, hdr)
			};
			let result = render(&sensitive);

			assert!(render(&clear) == result);

			let (sdr, hdr) = result;

			for (x, y, pixel) in sdr.enumerate_pixels() {
				if (23..33).contains(&x) && (12..24).contains(&y) {
					assert_eq!(pixel.0, [0, 0, 0, 255]);
				}
				if x < 55 && (4..28).contains(&y) {
					assert_eq!(pixel, hdr.get_pixel(x, y));
					assert_eq!(pixel[3], 255);
				} else {
					assert_eq!(pixel, sensitive.get_pixel(x, y));
					assert_eq!(hdr.get_pixel(x, y)[3], 0);
				}
			}

			elements.reverse();
		}
	}

	#[test]
	fn export_compositor_applies_mosaic_spotlight_and_stroke() {
		let image = RgbaImage::from_fn(20, 12, |x, y| Rgba([x as u8, y as u8, 120, 255]));
		let elements = vec![
			FrozenOverlayExportElement::Mosaic(FrozenOverlayExportMosaic {
				rect: DisplayPointRect::new(2.0, 2.0, 8.0, 4.0),
				style: MosaicStyle::Solid,
			}),
			FrozenOverlayExportElement::Spotlight(FrozenOverlayExportSpotlight {
				rect: DisplayPointRect::new(10.0, 2.0, 5.0, 4.0),
				style: FrozenOverlayExportSpotlightStyle {
					border_width_points: 1.0,
					border_rgba: [255, 255, 255, 255],
				},
			}),
			FrozenOverlayExportElement::Pen(FrozenOverlayExportPen {
				points: vec![
					FrozenOverlayExportPoint::new(0.0, 0.0),
					FrozenOverlayExportPoint::new(19.0, 11.0),
				],
				style: FrozenOverlayExportStrokeStyle {
					stroke_width_points: 2.0,
					rgba: [102, 178, 255, 255],
				},
			}),
		];
		let rendered = super::render_frozen_overlay_export_rgba(
			image.width(),
			image.height(),
			image.as_raw(),
			DisplayPointRect::new(0.0, 0.0, 20.0, 12.0),
			&elements,
		)
		.expect("valid export");

		assert_eq!(rendered.dimensions(), image.dimensions());
		assert_ne!(rendered.as_raw(), image.as_raw());
		assert_eq!(rendered.get_pixel(12, 8), image.get_pixel(12, 8));
		assert!(rendered.get_pixel(1, 5)[1] < image.get_pixel(1, 5)[1]);
	}

	#[test]
	fn export_compositor_maps_display_y_to_image_top_left_pixels() {
		let image = RgbaImage::from_pixel(20, 20, Rgba([24, 24, 24, 255]));
		let bottom_point = FrozenOverlayExportElement::Pen(FrozenOverlayExportPen {
			points: vec![FrozenOverlayExportPoint::new(10.0, 0.0)],
			style: FrozenOverlayExportStrokeStyle {
				stroke_width_points: 2.0,
				rgba: [255, 107, 107, 255],
			},
		});
		let top_point = FrozenOverlayExportElement::Pen(FrozenOverlayExportPen {
			points: vec![FrozenOverlayExportPoint::new(10.0, 20.0)],
			style: FrozenOverlayExportStrokeStyle {
				stroke_width_points: 2.0,
				rgba: [255, 107, 107, 255],
			},
		});
		let bottom_rendered = super::render_frozen_overlay_export_rgba(
			image.width(),
			image.height(),
			image.as_raw(),
			DisplayPointRect::new(0.0, 0.0, 20.0, 20.0),
			&[bottom_point],
		)
		.expect("valid bottom-point export");
		let top_rendered = super::render_frozen_overlay_export_rgba(
			image.width(),
			image.height(),
			image.as_raw(),
			DisplayPointRect::new(0.0, 0.0, 20.0, 20.0),
			&[top_point],
		)
		.expect("valid top-point export");

		assert_ne!(bottom_rendered.get_pixel(10, 19), image.get_pixel(10, 19));
		assert_eq!(bottom_rendered.get_pixel(10, 0), image.get_pixel(10, 0));
		assert_ne!(top_rendered.get_pixel(10, 0), image.get_pixel(10, 0));
		assert_eq!(top_rendered.get_pixel(10, 19), image.get_pixel(10, 19));
	}

	#[test]
	fn export_compositor_skips_offscreen_segments_without_dropping_visible_stroke() {
		let image = RgbaImage::from_pixel(20, 20, Rgba([24, 24, 24, 255]));
		let elements = vec![FrozenOverlayExportElement::Pen(FrozenOverlayExportPen {
			points: vec![
				FrozenOverlayExportPoint::new(-20.0, 10.0),
				FrozenOverlayExportPoint::new(-10.0, 10.0),
				FrozenOverlayExportPoint::new(10.0, 10.0),
				FrozenOverlayExportPoint::new(12.0, 10.0),
			],
			style: FrozenOverlayExportStrokeStyle {
				stroke_width_points: 2.0,
				rgba: [255, 107, 107, 255],
			},
		})];
		let rendered = super::render_frozen_overlay_export_rgba(
			image.width(),
			image.height(),
			image.as_raw(),
			DisplayPointRect::new(0.0, 0.0, 20.0, 20.0),
			&elements,
		)
		.expect("valid export");

		assert_ne!(rendered.get_pixel(10, 10), image.get_pixel(10, 10));
	}

	#[test]
	fn export_compositor_renders_arrow_and_text() {
		let image = RgbaImage::from_pixel(64, 40, Rgba([24, 24, 24, 255]));
		let elements = vec![
			FrozenOverlayExportElement::Arrow(FrozenOverlayExportArrow {
				start: FrozenOverlayExportPoint::new(4.0, 8.0),
				end: FrozenOverlayExportPoint::new(50.0, 20.0),
				style: FrozenOverlayExportStrokeStyle {
					stroke_width_points: 3.0,
					rgba: [255, 107, 107, 255],
				},
			}),
			FrozenOverlayExportElement::Text(FrozenOverlayExportText {
				anchor: FrozenOverlayExportPoint::new(6.0, 24.0),
				text: "Hi".to_owned(),
				style: FrozenOverlayExportTextStyle {
					font_size_points: 12.0,
					rgba: [255, 255, 255, 255],
				},
			}),
		];
		let rendered = super::render_frozen_overlay_export_rgba(
			image.width(),
			image.height(),
			image.as_raw(),
			DisplayPointRect::new(0.0, 0.0, 64.0, 40.0),
			&elements,
		)
		.expect("valid export");

		assert_ne!(rendered.as_raw(), image.as_raw());
		assert!(rendered.pixels().any(|pixel| pixel[0] > 200 || pixel[1] > 100 || pixel[2] > 100));
	}
}
