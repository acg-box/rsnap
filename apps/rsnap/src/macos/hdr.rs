//! Keep the frozen native image in extended linear light until HEIC encoding.
use std::ptr;

use color_eyre::eyre::{self, OptionExt as _, Result};
use image::RgbaImage;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_core_foundation::{CFData, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
	CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapInfo, CGColorRenderingIntent,
	CGColorSpace, CGContext, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
	CGImageComponentInfo, CGPath, kCGColorSpaceExtendedLinearITUR_2020, kCGColorSpaceITUR_2100_PQ,
	kCGColorSpaceSRGB,
};
use objc2_core_image::{CIContext, CIImage};
use objc2_foundation::{NSDictionary, NSNumber};

use crate::macos::{capture::window_image, editor::RenderJob, frame_effect::FrameEffect};
use rsnap_capture_core::RectPoints;

pub(super) static CI_CONTEXT: std::sync::LazyLock<Retained<CIContext>> =
	std::sync::LazyLock::new(|| unsafe { CIContext::contextWithOptions(None) });

pub(super) fn sdr_image(source: &CGImage, space: &CGColorSpace) -> Option<Retained<CGImage>> {
	unsafe {
		let source = CIImage::imageWithCGImage(source);
		let image = if objc2::available!(macos = 15.0) {
			let target = NSNumber::numberWithFloat(1.);
			let mut headroom = source.contentHeadroom();

			if headroom == 0.
				&& objc2::available!(macos = 26.0)
				&& let Some(measured) = CI_CONTEXT.calculateHDRStatsForImage(&source)
			{
				headroom = measured.contentHeadroom();
			}

			let peak = NSNumber::numberWithFloat(headroom.max(1.));
			let options = NSDictionary::from_slices(
				&[
					objc2_foundation::ns_string!("inputTargetHeadroom"),
					objc2_foundation::ns_string!("inputSourceHeadroom"),
				],
				&[&*target as &AnyObject, &*peak],
			);

			source.imageByApplyingFilter_withInputParameters(
				objc2_foundation::ns_string!("CIToneMapHeadroom"),
				&options,
			)
		} else {
			source
		};

		CI_CONTEXT.createCGImage_fromRect_format_colorSpace(
			&image,
			image.extent(),
			objc2_core_image::kCIFormatRGBA8,
			Some(space),
		)
	}
}

pub(super) fn pixel_rect(rect: RectPoints) -> CGRect {
	CGRect::new(
		CGPoint::new(rect.x.into(), rect.y.into()),
		CGSize::new(rect.width.into(), rect.height.into()),
	)
}

pub(super) fn compose(
	source: CFRetained<CGImage>,
	edits: Option<&RenderJob>,
	frame: Option<&FrameEffect>,
	window: Option<&CGImage>,
	scale: u32,
) -> Result<CFRetained<CGImage>> {
	let Some(window) = window else {
		return paint(source, edits, frame, false, scale);
	};
	// Apply the native alpha before solid masks so they stay opaque.
	let (base, overlay) = if edits.is_some_and(RenderJob::has_redactions) {
		(source, edits)
	} else {
		(paint(source, edits, None, false, scale)?, None)
	};
	let shaped = window_image::apply_shape(&base, window, edits.is_some_and(RenderJob::has_mosaic));
	let window_shape = shaped.is_some();

	paint(shaped.unwrap_or(base), overlay, frame, window_shape, scale)
}

pub(super) fn encode(source: &CGImage) -> Result<Vec<u8>> {
	let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceITUR_2100_PQ }))
		.ok_or_eyre("Missing HDR output color space.")?;
	let data = unsafe {
		let image = CIImage::imageWithCGImage(source);

		CI_CONTEXT.HEIF10RepresentationOfImage_colorSpace_options_error(
			&image,
			&space,
			&NSDictionary::new(),
		)
	}
	.map_err(|e| eyre::eyre!("Could not encode HDR HEIC: {}", e.localizedDescription()))?;

	Ok(data.to_vec())
}

/// Copy only newly registered rows so retained strips cannot pin complete display buffers.
pub(super) fn bottom_strip(viewport: &CGImage, rows: u32) -> Result<CFRetained<CGImage>> {
	let height = CGImage::height(Some(viewport));
	let width = CGImage::width(Some(viewport));
	let top = height.checked_sub(rows as usize).ok_or_eyre("Invalid scroll growth.")?;
	let rect = CGRect::new(CGPoint::new(0., top as f64), CGSize::new(width as f64, rows.into()));
	let crop =
		CGImage::with_image_in_rect(Some(viewport), rect).ok_or_eyre("Invalid HDR strip.")?;
	let ctx = canvas(width, rows as usize)?;

	CGContext::draw_image(Some(&ctx), bounds(width, rows as usize), Some(&crop));

	image(&ctx)
}

/// Apply the SDR registration seam to the HDR strips. Prepare both pieces before
/// changing the strip list so a failed allocation leaves the previous export intact.
pub(super) fn append_scroll(
	strips: &mut Vec<CFRetained<CGImage>>,
	viewport: &CGImage,
	growth: u32,
	replace: u32,
) -> Result<()> {
	let suffix = bottom_strip(viewport, growth + replace)?;
	let mut remove = replace as usize;
	let mut keep = strips.len();
	let mut prefix = None;

	while remove > 0 {
		keep = keep.checked_sub(1).ok_or_eyre("Invalid HDR scroll seam.")?;

		let strip = &strips[keep];
		let height = CGImage::height(Some(strip));

		if remove < height {
			prefix = Some(
				CGImage::with_image_in_rect(
					Some(strip),
					bounds(CGImage::width(Some(strip)), height - remove),
				)
				.ok_or_eyre("Cannot crop HDR scroll seam.")?,
			);

			break;
		}

		remove -= height;
	}

	strips.truncate(keep);
	strips.extend(prefix);
	strips.push(suffix);

	Ok(())
}

pub(super) fn stitch(strips: &[CFRetained<CGImage>], rows: u32) -> Result<CFRetained<CGImage>> {
	let first = strips.first().ok_or_eyre("Missing HDR viewport.")?;
	let height = rows as usize;

	if height == CGImage::height(Some(first)) {
		return Ok(first.clone());
	}

	let width = CGImage::width(Some(first));
	let ctx = canvas(width, height)?;
	let mut y = height;

	for strip in strips {
		let rows = CGImage::height(Some(strip));
		// The canvas clips a partially selected final strip at the bottom.
		let rect = CGRect::new(
			CGPoint::new(0., y as f64 - rows as f64),
			CGSize::new(width as f64, rows as f64),
		);

		CGContext::draw_image(Some(&ctx), rect, Some(strip));

		if rows >= y {
			return image(&ctx);
		}

		y -= rows;
	}

	eyre::bail!("Missing HDR scroll rows.")
}

pub(super) fn sdr_layer(bitmap: &RgbaImage) -> Result<CFRetained<CGImage>> {
	let data = CFData::from_bytes(bitmap.as_raw());
	let provider =
		CGDataProvider::with_cf_data(Some(&data)).ok_or_eyre("Invalid annotation pixels.")?;
	let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
		.ok_or_eyre("Missing sRGB color space.")?;

	unsafe {
		CGImage::new(
			bitmap.width() as usize,
			bitmap.height() as usize,
			8,
			32,
			bitmap.width() as usize * 4,
			Some(&space),
			CGBitmapInfo(CGImageAlphaInfo::Last.0),
			Some(&provider),
			ptr::null(),
			false,
			CGColorRenderingIntent::RenderingIntentDefault,
		)
	}
	.ok_or_eyre("Invalid annotation image.")
}

fn paint(
	source: CFRetained<CGImage>,
	edits: Option<&RenderJob>,
	frame: Option<&FrameEffect>,
	window_shape: bool,
	scale: u32,
) -> Result<CFRetained<CGImage>> {
	let layer = edits.map(RenderJob::layer).transpose()?.flatten();

	if frame.is_none() && layer.is_none() {
		return Ok(source);
	}

	let width = CGImage::width(Some(&source));
	let height = CGImage::height(Some(&source));
	let (context, rect) = if let Some(frame) = frame {
		let (plan, background) =
			frame.background_for_hdr(width as u32, height as u32, scale, window_shape)?;
		let context = canvas(background.width() as usize, background.height() as usize)?;
		let background = sdr_layer(background.as_image())?;

		CGContext::draw_image(
			Some(&context),
			bounds(CGImage::width(Some(&background)), CGImage::height(Some(&background))),
			Some(&background),
		);

		let rect = CGRect::new(
			CGPoint::new(
				plan.image_rect.x.round(),
				plan.canvas_height - plan.image_rect.y.round() - height as f64,
			),
			CGSize::new(width as f64, height as f64),
		);

		if !window_shape {
			let path = unsafe {
				CGPath::with_rounded_rect(rect, plan.corner_radius, plan.corner_radius, ptr::null())
			};

			CGContext::add_path(Some(&context), Some(&path));
			CGContext::clip(Some(&context));
		}

		(context, rect)
	} else {
		(canvas(width, height)?, bounds(width, height))
	};

	CGContext::draw_image(Some(&context), rect, Some(&source));

	if let Some(layer) = layer {
		let layer = sdr_layer(&layer)?;

		CGContext::draw_image(Some(&context), rect, Some(&layer));
	}

	image(&context)
}

fn bounds(width: usize, height: usize) -> CGRect {
	CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64))
}

fn canvas(width: usize, height: usize) -> Result<CFRetained<CGContext>> {
	let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceExtendedLinearITUR_2020 }))
		.ok_or_eyre("Missing extended linear color space.")?;
	let flags = CGImageAlphaInfo::PremultipliedLast.0
		| CGImageComponentInfo::Float.0
		| CGImageByteOrderInfo::Order16Little.0;

	unsafe { CGBitmapContextCreate(ptr::null_mut(), width, height, 16, 0, Some(&space), flags) }
		.ok_or_eyre("Cannot allocate the HDR image.")
}

fn image(context: &CGContext) -> Result<CFRetained<CGImage>> {
	CGBitmapContextCreateImage(Some(context)).ok_or_eyre("Cannot render the HDR image.")
}

#[cfg(test)]
mod tests {
	use std::ptr::NonNull;

	use image::imageops;
	use objc2_core_image::kCIFormatRGBAf;
	use objc2_foundation::NSData;

	use crate::macos::{
		capture,
		hdr::{
			self, CFData, CFRetained, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace,
			CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGImageComponentInfo,
			CGPoint, CGRect, CGSize, CIContext, CIImage, RectPoints,
			kCGColorSpaceExtendedLinearITUR_2020, ptr,
		},
	};
	use rsnap_capture_core::{GlobalRect, ToolbarItemKind};

	fn bands() -> CFRetained<CGImage> {
		let width = 192;
		let height = 64;
		let levels = [0x3c00_u16, 0x4000, 0x4400];
		let mut bytes = Vec::new();

		for _ in 0..height {
			for x in 0..width {
				let value = levels[x / 64];

				for c in [value, value, value, 0x3c00] {
					bytes.extend_from_slice(&c.to_le_bytes());
				}
			}
		}

		let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&bytes))).unwrap();
		let space =
			CGColorSpace::with_name(Some(unsafe { kCGColorSpaceExtendedLinearITUR_2020 })).unwrap();
		let info = CGBitmapInfo(
			CGImageAlphaInfo::PremultipliedLast.0
				| CGImageComponentInfo::Float.0
				| CGImageByteOrderInfo::Order16Little.0,
		);

		unsafe {
			CGImage::new(
				width,
				height,
				16,
				64,
				width * 8,
				Some(&space),
				info,
				Some(&provider),
				ptr::null(),
				false,
				CGColorRenderingIntent::RenderingIntentDefault,
			)
		}
		.unwrap()
	}

	fn samples(bytes: &[u8], points: &[(f64, f64)]) -> Vec<f32> {
		unsafe {
			let image = CIImage::imageWithData(&NSData::with_bytes(bytes)).expect("decode HEIC");
			let context = CIContext::contextWithOptions(None);
			let space =
				CGColorSpace::with_name(Some(kCGColorSpaceExtendedLinearITUR_2020)).unwrap();

			points
				.iter()
				.map(|&(x, y)| {
					let mut pixel = [0_f32; 4];

					context.render_toBitmap_rowBytes_bounds_format_colorSpace(
						&image,
						NonNull::from(&mut pixel).cast(),
						16,
						CGRect::new(CGPoint::new(x, y), CGSize::new(1., 1.)),
						kCIFormatRGBAf,
						Some(&space),
					);

					pixel[0]
				})
				.collect()
		}
	}

	#[test]
	fn heic_retains_highlights_through_crop_edits_and_stitching() {
		if !super::super::export::ScreenshotFormat::hdr_available() {
			return;
		}

		let source = bands();
		let selection = GlobalRect::new(0, 0, 192, 64);
		let mut editor = super::super::editor::Editor::new(
			rsnap_capture_core::RgbaExportImage::from_image(capture::draw_rgba(&source).unwrap()),
		);

		editor.begin(ToolbarItemKind::Mosaic, 130., 8., selection, Default::default());
		editor.drag(178., 55., selection);
		editor.end(selection);

		let edit = editor.job(selection, Default::default());
		let edited = hdr::compose(source.clone(), Some(&edit), None, None, 1_000).unwrap();
		let strip = hdr::bottom_strip(&edited, 32).unwrap();
		let result = hdr::stitch(&[source, strip], 96).unwrap();
		let cropped = CGImage::with_image_in_rect(
			Some(&result),
			hdr::pixel_rect(RectPoints::new(16, 0, 160, 96)),
		)
		.unwrap();
		let bytes = hdr::encode(&cropped).unwrap();
		let values =
			samples(&bytes, &[(8., 68.), (80., 68.), (144., 68.), (144., 18.), (80., 18.)]);

		eprintln!("Decoded HDR samples {values:?}");
		assert!(
			(values[1] / values[0] - 2.).abs() < 0.18 && (values[2] / values[0] - 4.).abs() < 0.3,
			"{values:?}"
		);
		assert!(
			values[3] < values[0] * 1.2 && (values[4] / values[1] - 1.).abs() < 0.1,
			"{values:?}"
		);
	}

	#[test]
	fn scroll_seam_can_replace_rows_across_two_hdr_strips() {
		let rows = |start: u8, height: u32| {
			image::RgbaImage::from_fn(8, height, |_, y| {
				image::Rgba([start + y as u8, 64, 128, 255])
			})
		};
		let next = hdr::sdr_layer(&rows(100, 32)).unwrap();
		let mut strips =
			vec![hdr::sdr_layer(&rows(12, 32)).unwrap(), hdr::sdr_layer(&rows(88, 4)).unwrap()];

		hdr::append_scroll(&mut strips, &next, 8, 12).unwrap();

		let actual = capture::draw_rgba(&hdr::stitch(&strips, 44).unwrap()).unwrap();
		let rewound = capture::draw_rgba(&hdr::stitch(&strips, 35).unwrap()).unwrap();

		assert_eq!(actual.dimensions(), (8, 44));
		assert_eq!(rewound, imageops::crop_imm(&actual, 0, 0, 8, 35).to_image());

		for y in 0..44 {
			let expected = if y < 24 { 12 + y } else { 112 + y - 24 };

			assert!(
				actual.get_pixel(4, y)[0].abs_diff(expected as u8) <= 1,
				"wrong HDR seam at row {y}"
			);
		}
	}

	#[test]
	fn small_heic_preserves_exact_dimensions() {
		if !super::super::export::ScreenshotFormat::hdr_available() {
			return;
		}

		let source = bands();

		for (w, h) in [(1, 1), (1, 17), (39, 23)] {
			let crop = CGImage::with_image_in_rect(
				Some(&source),
				hdr::pixel_rect(RectPoints::new(64, 0, w, h)),
			)
			.unwrap();
			let bytes = hdr::encode(&crop).unwrap();
			let extent =
				unsafe { CIImage::imageWithData(&NSData::with_bytes(&bytes)).unwrap().extent() };

			assert_eq!((extent.size.width, extent.size.height), (w.into(), h.into()));
		}
	}
}
