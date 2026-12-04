//! Coordinates and sample details change independently on the live HUD.
use std::mem;

use objc2::rc::Retained;
use objc2_foundation::NSRect;
use objc2_quartz_core::CALayer;

use crate::macos::foreground::{self, Chrome};
use crate::macos::selection;
use rsnap_capture_core::Rgb;

pub(super) struct Hud {
	position: Retained<CALayer>,
	sample: Retained<CALayer>,
	layout: Option<(NSRect, f64, bool, bool)>,
	last_point: Option<(i32, i32)>,
	last_color: Option<Rgb>,
	// Logical source widths before the parent stretches the native bitmap to fit.
	split: f64,
	swatch_x: f64,
}
impl Hud {
	#[cfg(feature = "hud-bench")]
	pub(super) fn rendered_sample(&self) -> Option<Rgb> {
		self.last_color
	}

	pub fn new(parent: &CALayer) -> Self {
		let position = CALayer::layer();
		let sample = CALayer::layer();

		parent.addSublayer(&position);
		parent.addSublayer(&sample);

		Self {
			position,
			sample,
			layout: None,
			last_point: None,
			last_color: None,
			split: 0.,
			swatch_x: 0.,
		}
	}
	pub fn update(
		&mut self,
		chrome: &Chrome,
		bounds: NSRect,
		scale: f64,
		point: (i32, i32),
		rgb: Option<Rgb>,
		hint: bool,
	) {
		let text = format!("x={},y={}", point.0, point.1);
		let key = (bounds, scale, chrome.dark, hint);
		let layout = self.layout != Some(key);
		let h = bounds.size.height;
		let w = bounds.size.width;

		if w <= 0. || h <= 0. {
			return;
		}
		if layout {
			let swatch = foreground::hud_swatch_x(bounds, hint);

			// Split the bitmap in the blank space at a device-pixel boundary.
			self.split = ((swatch - 6.) * scale).round() / scale;
			self.swatch_x = swatch - self.split;

			let seam = w * (self.split * scale) / (w * scale).ceil();

			self.position.setFrame(selection::rect(0., 0., seam, h));
			self.sample.setFrame(selection::rect(seam, 0., w - seam, h));

			self.layout = Some(key);
		}

		let moved = self.last_point.replace(point) != Some(point);
		let sampled = mem::replace(&mut self.last_color, rgb) != rgb;

		if layout || (moved && sampled) {
			// Both fields need new pixels. Draw once and share the texture.
			let image =
				foreground::bitmap(bounds, scale, || chrome.draw_hud(bounds, &text, rgb, hint));
			let fraction = self.split * scale / (w * scale).ceil();

			self.position.setContentsRect(selection::rect(0., 0., fraction, 1.));
			self.sample.setContentsRect(selection::rect(fraction, 0., 1. - fraction, 1.));

			for layer in [&self.position, &self.sample] {
				foreground::set_image(layer, image.as_deref(), scale);
			}
		} else if moved {
			let image = foreground::bitmap(selection::rect(0., 0., self.split, h), scale, || {
				foreground::draw_label(&text, 12., h, &chrome.text_style().label);
			});

			self.position.setContentsRect(selection::rect(0., 0., 1., 1.));

			foreground::set_image(&self.position, image.as_deref(), scale);
		} else if sampled {
			let image =
				foreground::bitmap(selection::rect(0., 0., w - self.split, h), scale, || {
					chrome.draw_sample(self.swatch_x, h, rgb, hint);
				});

			self.sample.setContentsRect(selection::rect(0., 0., 1., 1.));

			foreground::set_image(&self.sample, image.as_deref(), scale);
		}
	}
}
impl Drop for Hud {
	fn drop(&mut self) {
		self.position.removeFromSuperlayer();
		self.sample.removeFromSuperlayer();
	}
}

#[cfg(test)]
mod tests {
	use std::{
		cell::Cell,
		ptr::{self, NonNull},
	};

	use objc2_app_kit::{NSColor, NSStringDrawing as _};
	use objc2_core_foundation::{CFRetained, CFType};
	use objc2_core_graphics::{CGDataProvider, CGImage};
	use objc2_foundation::NSString;
	use objc2_quartz_core::CALayer;

	use crate::macos::foreground::{self, Chrome, Content, hud::Hud};
	use crate::macos::selection;
	use rsnap_capture_core::Rgb;

	fn image(layer: &CALayer) -> CFRetained<CGImage> {
		let contents = unsafe { layer.contents() }.unwrap();
		// The tested layers contain the immutable CGImages created by bitmap().
		let cf = unsafe { CFRetained::<CFType>::retain(NonNull::from(&*contents).cast()) };

		cf.downcast().expect("HUD bitmap")
	}

	fn rows(im: &CGImage, rect: objc2_foundation::NSRect) -> Vec<Vec<u8>> {
		let data = CGDataProvider::data(CGImage::data_provider(Some(im)).as_deref()).unwrap();
		let width = CGImage::width(Some(im)) as f64;
		let start = (rect.origin.x * width).round() as usize * 4;
		let end = start + (rect.size.width * width).round() as usize * 4;

		unsafe { data.as_bytes_unchecked() }
			.chunks_exact(CGImage::bytes_per_row(Some(im)))
			.map(|r| r[start..end].to_vec())
			.collect()
	}

	#[test]
	fn hud_width_matches_native_text_across_digit_boundaries() {
		let attributes = foreground::attrs(&foreground::hud_font(), &NSColor::whiteColor());
		let measure =
			|s: &str| unsafe { NSString::from_str(s).sizeWithAttributes(Some(&attributes)) };

		for label in ["x=99,y=0", "x=100,y=0", "x=-1,y=-999", "x=-2147483648,y=2147483647"] {
			for hint in [false, true] {
				let tab = measure("Tab");
				let width = 52.
					+ measure(label).width
					+ measure("#FFFFFF").width
					+ if hint { 24. + tab.width } else { 0. };
				let height = 16. + if hint { tab.height + 4. } else { tab.height.ceil() };

				assert_eq!(foreground::hud_size(label.len(), hint), (width as f32, height as f32));
			}
		}
	}

	#[test]
	fn retained_fields_match_the_full_hud_and_reuse_unchanged_pixels() {
		let rgb = Rgb::new(41, 122, 207);

		for (dark, hint, scale) in [(false, false, 1.), (true, true, 2.)] {
			let root = CALayer::layer();
			let mut hud = Hud::new(&root);
			let band = Cell::new(None);
			let mut previous: Option<CFRetained<CGImage>> = None;

			for (point, rgb) in [
				((19, -842), None),
				((20, -842), None),
				((21, -842), Some(rgb)),
				((22, -842), Some(rgb)),
				((22, -842), Some(Rgb::new(91, 20, 99))),
				((99, -842), Some(rgb)),
				((100, -842), Some(rgb)),
				((99, -842), Some(rgb)),
			] {
				let text = format!("x={},y={}", point.0, point.1);
				let (w, h) = foreground::stable_hud_size(&band, text.len(), hint);
				let bounds = selection::rect(0., 0., w.into(), h.into());
				let chrome = Chrome { dark, content: Content::Hud { position: point, rgb, hint } };

				hud.update(&chrome, bounds, scale, point, rgb, hint);

				let detail = image(&hud.sample);

				if matches!(point.0, 20 | 100) || (point.0 == 22 && rgb.is_some_and(|c| c.r == 41))
				{
					assert!(ptr::eq(&*detail, previous.as_deref().unwrap()));
				}

				previous = Some(detail.clone());

				let full = foreground::bitmap(bounds, scale, || chrome.draw(bounds)).unwrap();
				let pos = rows(&image(&hud.position), hud.position.contentsRect());
				let sample = rows(&detail, hud.sample.contentsRect());

				for ((mut left, right), expected) in
					pos.into_iter().zip(sample).zip(rows(&full, selection::rect(0., 0., 1., 1.)))
				{
					left.extend(right);

					assert_eq!(left.len(), expected.len());
					assert!(
						left.iter().zip(&expected).all(|(a, b)| a.abs_diff(*b) <= 1),
						"HUD raster differs at {point:?}, scale {scale}"
					);
				}
			}
		}
	}
}
