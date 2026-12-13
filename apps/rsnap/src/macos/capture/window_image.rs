//! Keep frozen display pixels inside the system's native window shape.
use std::ptr::NonNull;

use image::RgbaImage;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGAffineTransformMakeTranslation, CGImage};
use objc2_core_image::{CIImage, kCIFormatA8, kCIFormatL8, kCIFormatRGBA8, kCIFormatRGBAh};
use objc2_foundation::{NSData, NSDictionary};

use crate::macos::capture;
use crate::macos::hdr::CI_CONTEXT;

pub(super) fn align_shape(
	image: &CGImage,
	x: i64,
	y: i64,
	width: u32,
	height: u32,
) -> Option<CFRetained<CGImage>> {
	let image_width = CGImage::width(Some(image)) as i64;
	let image_height = CGImage::height(Some(image)) as i64;
	let size = CGSize::new(f64::from(width), f64::from(height));

	if x <= 0
		&& y <= 0
		&& x + image_width >= i64::from(width)
		&& y + image_height >= i64::from(height)
	{
		let rect = CGRect::new(CGPoint::new(-(x as f64), -(y as f64)), size);

		return CGImage::with_image_in_rect(Some(image), rect);
	}

	let bounds = CGRect::new(CGPoint::ZERO, size);
	// Core Image starts at the bottom-left. The selection and Quartz crop start at the top-left.
	let bottom = f64::from(height) - y as f64 - image_height as f64;

	unsafe {
		let clear = CIImage::imageWithBitmapData_bytesPerRow_size_format_colorSpace(
			&NSData::with_bytes(&[0; 4]),
			4,
			CGSize::new(1., 1.),
			kCIFormatRGBA8,
			None,
		)
		.imageByClampingToExtent()
		.imageByCroppingToRect(bounds);
		let aligned = CIImage::imageWithCGImage(image)
			.imageByApplyingTransform(CGAffineTransformMakeTranslation(x as f64, bottom))
			.imageByCompositingOverImage(&clear);

		render_image(&aligned, bounds, image)
	}
}

pub(in crate::macos) fn apply_rgba_shape(
	source: &RgbaImage,
	window: &CGImage,
	has_mosaic: bool,
) -> Option<RgbaImage> {
	if (source.width() as usize, source.height() as usize)
		!= (CGImage::width(Some(window)), CGImage::height(Some(window)))
	{
		return None;
	}

	let shape = capture::draw_rgba(window).ok()?;
	let width = source.width() as usize;
	let height = source.height() as usize;
	let mut image = source.clone();

	for (index, (pixel, native)) in image.pixels_mut().zip(shape.pixels()).enumerate() {
		let opacity = (u16::from(pixel[3]) * u16::from(native[3]) + 127) / 255;

		if opacity == 0 {
			pixel.0 = [0; 4];
		} else {
			// Native contour colors remove the desktop fringe but can undo a redaction.
			if !has_mosaic
				&& native[3] < 255
				&& touches_transparent(index, width, height, |i| shape.as_raw()[i * 4 + 3])
			{
				for channel in 0..3 {
					pixel[channel] = straight_channel(native[channel], native[3]);
				}
			}

			pixel[3] = opacity as u8;
		}
	}

	Some(image)
}

pub(in crate::macos) fn apply_shape(
	source: &CGImage,
	window: &CGImage,
	has_mosaic: bool,
) -> Option<CFRetained<CGImage>> {
	let width = CGImage::width(Some(source));
	let height = CGImage::height(Some(source));

	if (width, height) != (CGImage::width(Some(window)), CGImage::height(Some(window))) {
		return None;
	}

	unsafe {
		let frozen = CIImage::imageWithCGImage(source);
		let window = CIImage::imageWithCGImage(window);
		// Source-in keeps frozen color everywhere, including translucent window interiors.
		let inputs = NSDictionary::from_slices(
			&[objc2_foundation::ns_string!("inputBackgroundImage")],
			&[&*window as &AnyObject],
		);
		let shaped = frozen.imageByApplyingFilter_withInputParameters(
			objc2_foundation::ns_string!("CISourceInCompositing"),
			&inputs,
		);

		if has_mosaic {
			return render_image(&shaped, frozen.extent(), source);
		}

		let contour = contour_stencil(&window, width, height)?;
		let inputs = NSDictionary::from_slices(
			&[
				objc2_foundation::ns_string!("inputBackgroundImage"),
				objc2_foundation::ns_string!("inputMaskImage"),
			],
			&[&*shaped as &AnyObject, &*contour],
		);
		let image = window.imageByApplyingFilter_withInputParameters(
			objc2_foundation::ns_string!("CIBlendWithMask"),
			&inputs,
		);

		render_image(&image, frozen.extent(), source)
	}
}

pub(in crate::macos) fn straight_rgba(image: &CGImage) -> Result<RgbaImage, String> {
	let mut rgba = capture::draw_rgba(image)?;

	for pixel in rgba.pixels_mut() {
		let [r, g, b, alpha] = &mut pixel.0;

		if (1..=254).contains(alpha) {
			for channel in [r, g, b] {
				*channel = straight_channel(*channel, *alpha);
			}
		}
	}

	Ok(rgba)
}

fn render_image(
	image: &CIImage,
	bounds: CGRect,
	format_source: &CGImage,
) -> Option<CFRetained<CGImage>> {
	let space = CGImage::color_space(Some(format_source))?;

	unsafe {
		let format = if CGImage::bits_per_component(Some(format_source)) > 8 {
			kCIFormatRGBAh
		} else {
			kCIFormatRGBA8
		};
		let image = CI_CONTEXT.createCGImage_fromRect_format_colorSpace(
			image,
			bounds,
			format,
			Some(&space),
		)?;

		// Transfer the retained CGImage to the capture code's Core Foundation handle.
		Some(CFRetained::from_raw(NonNull::new_unchecked(Retained::into_raw(image))))
	}
}

fn contour_stencil(window: &CIImage, width: usize, height: usize) -> Option<Retained<CIImage>> {
	let mut alpha = vec![0; width.checked_mul(height)?];
	let stride = isize::try_from(width).ok()?;
	let bounds = unsafe { window.extent() };

	unsafe {
		CI_CONTEXT.render_toBitmap_rowBytes_bounds_format_colorSpace(
			window,
			NonNull::from(alpha.as_mut_slice()).cast(),
			stride,
			bounds,
			kCIFormatA8,
			None,
		);
	}

	let stencil = alpha
		.iter()
		.enumerate()
		.map(|(i, &a)| {
			if (1..=254).contains(&a) && touches_transparent(i, width, height, |i| alpha[i]) {
				255
			} else {
				0
			}
		})
		.collect::<Vec<u8>>();

	Some(unsafe {
		CIImage::imageWithBitmapData_bytesPerRow_size_format_colorSpace(
			&NSData::with_bytes(&stencil),
			width,
			bounds.size,
			kCIFormatL8,
			None,
		)
	})
}

fn touches_transparent(
	index: usize,
	width: usize,
	height: usize,
	alpha: impl Fn(usize) -> u8,
) -> bool {
	let x = index % width;

	index < width
		|| index >= (height - 1) * width
		|| x == 0
		|| x + 1 == width
		|| [index - width, index, index + width]
			.into_iter()
			.any(|i| (i - 1..=i + 1).any(|n| alpha(n) == 0))
}

fn straight_channel(channel: u8, alpha: u8) -> u8 {
	let alpha = u16::from(alpha);
	let straight = (u16::from(channel) * 255 + alpha / 2) / alpha;

	straight.min(255) as u8
}

#[cfg(test)]
mod tests {
	use std::mem;
	use std::ptr;

	use objc2_core_foundation::{CFData, CGRect, CGSize};
	use objc2_core_graphics::{
		CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
		CGImageAlphaInfo, CGImageByteOrderInfo, CGImageComponentInfo,
		kCGColorSpaceExtendedLinearITUR_2020, kCGColorSpaceSRGB,
	};
	use objc2_core_image::{CIImage, kCIFormatRGBAf};
	use objc2_foundation::NSData;

	use crate::macos::capture::window_image::{self, CFRetained};
	use crate::macos::export::ScreenshotFormat;
	use crate::macos::hdr;

	fn fixture(pixels: &[u8], width: usize, height: usize, hdr: bool) -> CFRetained<CGImage> {
		let data = CFData::from_bytes(pixels);
		let provider = CGDataProvider::with_cf_data(Some(&data)).expect("image data");
		let (depth, flags, space) = unsafe {
			if hdr {
				(
					16,
					CGImageComponentInfo::Float.0 | CGImageByteOrderInfo::Order16Little.0,
					kCGColorSpaceExtendedLinearITUR_2020,
				)
			} else {
				(8, CGImageByteOrderInfo::Order32Big.0, kCGColorSpaceSRGB)
			}
		};
		let space = CGColorSpace::with_name(Some(space)).expect("image color space");

		unsafe {
			CGImage::new(
				width,
				height,
				depth,
				depth * 4,
				width * depth / 2,
				Some(&space),
				CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0 | flags),
				Some(&provider),
				ptr::null(),
				false,
				CGColorRenderingIntent::RenderingIntentDefault,
			)
		}
		.expect("image fixture")
	}

	#[test]
	fn native_shape_translation_crops_and_pads_without_resampling() {
		let shape = fixture(
			&[64, 0, 0, 64, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255],
			2,
			2,
			false,
		);
		let padded = window_image::align_shape(&shape, 1, 1, 4, 4).expect("positive placement");
		let rgba = window_image::straight_rgba(&padded).expect("aligned RGBA");

		assert_eq!(rgba.dimensions(), (4, 4));
		assert_eq!(rgba.get_pixel(0, 0).0, [0; 4]);
		assert_eq!(rgba.get_pixel(1, 1).0, [255, 0, 0, 64]);
		assert_eq!(rgba.get_pixel(2, 1).0, [0, 255, 0, 255]);
		assert_eq!(rgba.get_pixel(1, 2).0, [0, 0, 255, 255]);
		assert_eq!(rgba.get_pixel(3, 3).0, [0; 4]);

		let cropped =
			window_image::align_shape(&shape, -1, -1, 1, 1).expect("fully contained crop");
		let rgba = window_image::straight_rgba(&cropped).expect("aligned RGBA");

		assert_eq!(rgba.get_pixel(0, 0).0, [255; 4]);

		let mixed = window_image::align_shape(&shape, -1, 1, 2, 2).expect("mixed placement");
		let rgba = window_image::straight_rgba(&mixed).expect("aligned RGBA");

		assert_eq!(rgba.get_pixel(0, 0).0, [0; 4]);
		assert_eq!(rgba.get_pixel(0, 1).0, [0, 255, 0, 255]);
		assert_eq!(rgba.get_pixel(1, 1).0, [0; 4]);
	}

	#[test]
	fn native_shape_replaces_only_the_antialias_contour_colors() {
		let frozen = fixture(&[0, 255, 0, 255].repeat(15), 5, 3, false);
		let native: Vec<u8> =
			[0, 128, 255, 255, 255, 255, 128, 128, 255, 64, 255, 255, 255, 255, 255]
				.into_iter()
				.flat_map(|alpha| [alpha, 0, 0, alpha])
				.collect();
		let native = fixture(&native, 5, 3, false);
		let wrong_size = fixture(&[0, 0, 0, 0], 1, 1, false);

		assert!(window_image::apply_shape(&frozen, &wrong_size, false).is_none());

		let shaped = window_image::apply_shape(&frozen, &native, false).expect("native alpha");
		let rgba = window_image::straight_rgba(&shaped).expect("straight RGBA");
		let original = window_image::straight_rgba(&frozen).expect("frozen RGBA");

		assert_eq!(rgba.get_pixel(0, 0).0, [0, 0, 0, 0]);
		assert_eq!(rgba.get_pixel(1, 0).0, [255, 0, 0, 128]);
		assert_eq!(rgba.get_pixel(1, 1).0, [255, 0, 0, 128]);
		assert_eq!(rgba.get_pixel(2, 1).0, [0, 255, 0, 128]);
		assert_eq!(rgba.get_pixel(3, 1).0, [0, 255, 0, 255]);
		assert_eq!(rgba.get_pixel(4, 1).0, [255, 0, 0, 64]);
		assert_eq!(rgba.get_pixel(1, 2).0, [0, 255, 0, 255]);
		assert_eq!(window_image::apply_rgba_shape(&original, &native, false), Some(rgba));
	}

	#[test]
	fn mosaic_keeps_edited_colors_on_the_native_window_contour() {
		let edited = fixture(&[0, 0, 0, 255].repeat(3), 3, 1, false);
		let native = fixture(&[0, 0, 0, 0, 128, 0, 0, 128, 255, 0, 0, 255], 3, 1, false);
		let shaped = window_image::apply_shape(&edited, &native, true).expect("native alpha");
		let rgba = window_image::straight_rgba(&shaped).expect("shaped RGBA");
		let source = window_image::straight_rgba(&edited).expect("edited RGBA");

		assert_eq!(rgba.as_raw(), &[0, 0, 0, 0, 0, 0, 0, 128, 0, 0, 0, 255]);
		assert_eq!(window_image::apply_rgba_shape(&source, &native, true), Some(rgba));
	}

	#[test]
	fn native_shape_keeps_hdr_highlights_and_transparency_in_heic() {
		if !ScreenshotFormat::hdr_available() {
			return;
		}

		let width = 64;
		let height = 32;
		let pixels = [0x4000_u16, 0x3e00, 0x3c00, 0x3c00].repeat(width * height);
		let rgba: Vec<u8> = pixels.into_iter().flat_map(u16::to_le_bytes).collect();
		let mut mask = [0, 0, 0, 0].repeat(16);

		mask.extend([0, 0, 0, 128].repeat(16));
		mask.extend([0, 0, 0, 255].repeat(32));

		let frozen = fixture(&rgba, width, height, true);
		let native = fixture(&mask.repeat(height), width, height, false);
		let shaped = window_image::apply_shape(&frozen, &native, false).expect("native alpha");
		let encoded = hdr::encode(&shaped).expect("encode HDR HEIC");
		let region = CGRect::new(Default::default(), CGSize::new(width as f64, 1.));
		let space = CGImage::color_space(Some(&frozen)).expect("HDR color space");
		let mut rgba = [0_f32; 64 * 4];

		unsafe {
			let image = CIImage::imageWithData(&NSData::with_bytes(&encoded)).expect("decode HEIC");

			hdr::CI_CONTEXT.render_toBitmap_rowBytes_bounds_format_colorSpace(
				&image,
				ptr::NonNull::from(&mut rgba).cast(),
				mem::size_of_val(&rgba) as isize,
				region,
				kCIFormatRGBAf,
				Some(&space),
			);
		}

		for (x, alpha) in [(8, 0.), (24, 0.5), (48, 1.)] {
			assert!((rgba[x * 4 + 3] - alpha).abs() < 0.02);
		}

		assert!((rgba[48 * 4] - 2.).abs() < 0.03);
	}
}
