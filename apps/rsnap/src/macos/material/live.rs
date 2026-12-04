//! Retained live decorations move with the pointer without submitting a full-screen Metal frame.
use std::{
	cell::{Cell, RefCell},
	ptr,
};

use gpui::Rgba;
use image::RgbaImage;
use objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{NSColor, NSView, NSWindowOrderingMode};
use objc2_core_foundation::{CFData, CFRetained, CFType, CGSize};
use objc2_core_graphics::{
	CGBitmapInfo, CGColor, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
	CGImageAlphaInfo, CGPath, kCGColorSpaceSRGB,
};
use objc2_foundation::NSRect;
use objc2_quartz_core::{CALayer, kCAFilterNearest};

use crate::macos::material::{Frame, Material};
use crate::macos::{
	overlay::chrome::{self, HALO, Loupe},
	selection,
};

pub(in crate::macos) struct LiveChrome {
	pub(super) view: Retained<NSView>,
	halo: Retained<CALayer>,
	hud: Retained<CALayer>,
	loupe: Retained<CALayer>,
	pixels: Retained<CALayer>,
	center: Retained<CALayer>,
	color_space: CFRetained<CGColorSpace>,
	samples: RefCell<SampleCache>,
	dark: Cell<Option<bool>>,
}
impl LiveChrome {
	pub fn new(parent: &NSView, metal: &NSView, mtm: MainThreadMarker) -> Option<Self> {
		let view = NSView::initWithFrame(NSView::alloc(mtm), metal.frame());

		view.setWantsLayer(true);
		view.setHidden(true);
		parent.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, Some(metal));

		let root = view.layer()?;
		let hud = child(&root);
		let loupe = child(&root);
		let pixels = child(&loupe);
		let center = child(&loupe);

		pixels.setMagnificationFilter(unsafe { kCAFilterNearest });
		center.setBorderWidth(2.);
		center.setBorderColor(Some(&color(gpui::rgba(0xffffffe6)).CGColor()));

		for panel in [&hud, &loupe] {
			panel.setCornerRadius(18.);
			panel.setBorderWidth(1.);
		}

		let halo = child(&root);

		for (d, fill, shadow, radius) in HALO {
			let disk = child(&halo);
			let d = f64::from(d);

			disk.setFrame(selection::rect(-d / 2., -d / 2., d, d));
			disk.setCornerRadius(d / 2.);
			disk.setBackgroundColor(Some(&color(gpui::rgba(fill)).CGColor()));

			set_shadow(&disk, shadow, f64::from(radius));

			if radius > 0. {
				let path = unsafe { CGPath::with_ellipse_in_rect(disk.bounds(), ptr::null()) };

				disk.setShadowPath(Some(&path));
			}
		}

		Some(Self {
			view,
			halo,
			hud,
			loupe,
			pixels,
			center,
			color_space: CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?,
			samples: Default::default(),
			dark: Cell::new(None),
		})
	}
	#[cfg(feature = "hud-bench")]
	pub fn tracking_marks(&self) {
		for (parent, x, y, rgb) in [
			(&self.halo, 0., 0., 0xff00ffff),
			(&self.hud, 5., 12., 0x00ff00ff),
			// Track the sampled center even if the window clips the lower glass rim.
			(&self.center, 3., 3., 0xffff00ff),
		] {
			let mark = child(parent);

			mark.setFrame(selection::rect(x, y, 4., 4.));
			mark.setBackgroundColor(Some(&color(gpui::rgba(rgb)).CGColor()));
			mark.setZPosition(10_000.);
		}
	}
	pub fn hide(&self) {
		if !self.view.isHidden() {
			self.view.setHidden(true);
			self.sample(None);
			self.samples.borrow_mut().entries.clear();
		}
	}
	pub fn show(
		&self,
		mat: &Material,
		primary: Option<Frame>,
		loupe: Option<Loupe>,
		pointer: (f32, f32),
		dark: bool,
	) {
		if self.view.isHidden() {
			self.view.setHidden(false);
		}
		if self.dark.replace(Some(dark)) != Some(dark) {
			let (fill, border, shadow) = chrome::surface_style(Some(mat), dark);

			for panel in [&self.hud, &self.loupe] {
				panel.setBackgroundColor(Some(&color(fill.into()).CGColor()));
				panel.setBorderColor(Some(&color(border).CGColor()));

				set_shadow(panel, 0x00000022, f64::from(shadow));
			}
		}

		let halo = selection::rect(
			f64::from(pointer.0),
			self.view.bounds().size.height - f64::from(pointer.1),
			0.,
			0.,
		);

		self.halo.setPosition(mat.live_relative(halo).origin);

		place(&self.hud, primary.map(|f| mat.live_relative(mat.local(f))));
		place(&self.loupe, loupe.as_ref().map(|l| mat.live_relative(mat.local(l.frame))));

		if let Some(l) = loupe {
			let side = f64::from(l.frame.2);
			let inner = side - 20.;

			if self.pixels.bounds().size.width != inner {
				self.pixels.setFrame(selection::rect(9.5, side - 9.5 - inner, inner, inner));
				self.center.setFrame(selection::rect(side * 0.5 - 5., side * 0.5 - 5., 10., 10.));
			}

			self.sample(l.patch);
		}
	}
	pub fn sample(&self, patch: Option<RgbaImage>) {
		let mut samples = self.samples.borrow_mut();

		if samples.select(patch, &self.color_space) {
			let content = samples.current.map(|i| &samples.entries[i].1);
			let (fill, texture) = match content {
				Some(SampleContent::Fill(fill)) => (Some(&**fill), None),
				Some(SampleContent::Image(image)) => {
					let object: &CFType = image.as_ref();

					(None, Some(object.as_ref()))
				},
				None => (None, None),
			};

			self.pixels.setBackgroundColor(fill);
			unsafe { self.pixels.setContents(texture) };
		}
		if self.center.isHidden() != samples.current.is_none() {
			self.center.setHidden(samples.current.is_none());
		}
	}
}

// Own each patch once. Core Animation can keep any previously submitted content.
#[derive(Default)]
struct SampleCache {
	entries: Vec<(RgbaImage, SampleContent)>,
	current: Option<usize>,
}
impl SampleCache {
	fn select(&mut self, patch: Option<RgbaImage>, color_space: &CGColorSpace) -> bool {
		let Some(patch) = patch else {
			return self.current.take().is_some();
		};

		if self.current.is_some_and(|i| self.entries[i].0 == patch) {
			return false;
		}

		self.current = self.entries.iter().rposition(|(image, _)| *image == patch).or_else(|| {
			let content = SampleContent::new(&patch, color_space)?;

			if self.entries.len() == 8 {
				self.entries.remove(0);
			}

			self.entries.push((patch, content));

			Some(self.entries.len() - 1)
		});

		true
	}
}

enum SampleContent {
	Fill(Retained<CGColor>),
	Image(CFRetained<CGImage>),
}
impl SampleContent {
	fn new(patch: &RgbaImage, color_space: &CGColorSpace) -> Option<Self> {
		if let Some([r, g, b]) = uniform_rgb(patch) {
			let color = NSColor::colorWithSRGBRed_green_blue_alpha(
				f64::from(r) / 255.,
				f64::from(g) / 255.,
				f64::from(b) / 255.,
				1.,
			);

			Some(Self::Fill(color.CGColor()))
		} else {
			Self::image(patch, color_space).map(Self::Image)
		}
	}

	fn image(patch: &RgbaImage, color_space: &CGColorSpace) -> Option<CFRetained<CGImage>> {
		let width = patch.width() as usize;
		let height = patch.height() as usize;
		// Core Animation can retain this immutable image after the cache evicts it.
		let data = CFData::from_bytes(patch.as_raw());
		let provider = CGDataProvider::with_cf_data(Some(&data))?;

		unsafe {
			CGImage::new(
				width,
				height,
				8,
				32,
				width * 4,
				Some(color_space),
				CGBitmapInfo(CGImageAlphaInfo::NoneSkipLast.0),
				Some(&provider),
				ptr::null(),
				false,
				CGColorRenderingIntent::RenderingIntentDefault,
			)
		}
	}
}

// An opaque fill gives the same nearest-neighbor result for a uniform patch.
fn uniform_rgb(image: &RgbaImage) -> Option<[u8; 3]> {
	let (first, rest) = image.as_raw().as_chunks::<4>().0.split_first()?;

	rest.iter().all(|p| p == first).then_some([first[0], first[1], first[2]])
}

fn place(layer: &CALayer, frame: Option<NSRect>) {
	if layer.isHidden() != frame.is_none() {
		layer.setHidden(frame.is_none());
	}

	if let Some(frame) = frame
		&& layer.frame() != frame
	{
		layer.setFrame(frame);
	}
}
fn child(parent: &CALayer) -> Retained<CALayer> {
	let layer = CALayer::layer();

	parent.addSublayer(&layer);

	layer
}
fn color(c: Rgba) -> Retained<NSColor> {
	NSColor::colorWithSRGBRed_green_blue_alpha(c.r.into(), c.g.into(), c.b.into(), c.a.into())
}
fn set_shadow(layer: &CALayer, rgba: u32, radius: f64) {
	layer.setShadowOpacity(if radius > 0. { (rgba & 255) as f32 / 255. } else { 0. });
	layer.setShadowColor(Some(&color(gpui::rgba(rgba | 255)).CGColor()));
	layer.setShadowRadius(radius * 0.5);
	layer.setShadowOffset(CGSize::ZERO);
}

#[cfg(test)]
mod tests {
	use image::Rgba;
	use objc2_core_graphics::{
		CGBitmapContextCreate, CGContext, CGImageByteOrderInfo, CGInterpolationQuality,
	};
	use objc2_quartz_core::{CALayer, kCAFilterNearest};

	use crate::macos::material::live::{
		self, CGColorSpace, CGImageAlphaInfo, RgbaImage, SampleCache, SampleContent,
		kCGColorSpaceSRGB, selection,
	};

	#[test]
	fn sample_cache_reuses_only_identical_pixels() {
		let color_space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
		let flat = RgbaImage::from_pixel(9, 9, Rgba([19, 31, 47, 255]));
		let mut edge = flat.clone();

		edge.put_pixel(8, 8, Rgba([19, 31, 48, 255]));

		let mut samples = SampleCache::default();

		assert!(samples.select(Some(flat.clone()), &color_space));
		assert!(!samples.select(Some(flat.clone()), &color_space));
		assert!(samples.select(Some(edge.clone()), &color_space));
		assert!(matches!(samples.entries[0].1, SampleContent::Fill(_)));
		assert!(matches!(samples.entries[1].1, SampleContent::Image(_)));
		assert!(samples.select(Some(flat), &color_space));
		assert!(samples.select(Some(edge.clone()), &color_space));
		assert_eq!((samples.entries.len(), samples.current), (2, Some(1)));

		for n in 0..12 {
			edge.put_pixel(8, 7, Rgba([n, 31, 48, 255]));

			assert!(samples.select(Some(edge.clone()), &color_space));
		}

		assert_eq!(samples.entries[samples.current.unwrap()].0, edge);
		assert_eq!(samples.entries.len(), 8);
		assert!(samples.select(None, &color_space));
		assert!(!samples.select(None, &color_space));
	}

	#[test]
	fn flat_fill_preserves_a_single_different_cell() {
		let mut image = RgbaImage::from_pixel(9, 9, Rgba([19, 31, 47, 255]));

		assert_eq!(live::uniform_rgb(&image), Some([19, 31, 47]));

		image.put_pixel(8, 8, Rgba([19, 31, 48, 255]));

		assert_eq!(live::uniform_rgb(&image), None);
	}

	#[test]
	fn sample_image_draws_opaque_cells_in_screen_order() {
		const SIDE: usize = 9;
		const SCALE: usize = 4;
		const WIDTH: usize = SIDE * SCALE;
		let color_space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
		let patch = RgbaImage::from_fn(SIDE as u32, SIDE as u32, |x, y| {
			Rgba([23 * x as u8, 29 * y as u8, (x + 9 * y) as u8, ((x + y) % 4 * 85) as u8])
		});
		let image = SampleContent::image(&patch, &color_space).unwrap();
		let layer = CALayer::layer();

		layer.setFrame(selection::rect(0., 0., WIDTH as f64, WIDTH as f64));
		layer.setMagnificationFilter(unsafe { kCAFilterNearest });
		unsafe { layer.setContents(Some(image.as_ref())) };

		let mut pixels = [0_u8; WIDTH * WIDTH * 4];
		let context = unsafe {
			CGBitmapContextCreate(
				pixels.as_mut_ptr().cast(),
				WIDTH,
				WIDTH,
				8,
				WIDTH * 4,
				Some(&color_space),
				CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
			)
		}
		.unwrap();

		CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::None);
		layer.renderInContext(&context);
		drop(context);

		for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
			let (x, y) = (index % WIDTH / SCALE, index / WIDTH / SCALE);
			let Rgba([r, g, b, _]) = *patch.get_pixel(x as u32, y as u32);

			assert_eq!(*pixel, [r, g, b, 255], "pixel {index}, cell ({x}, {y})");
		}
	}
}
