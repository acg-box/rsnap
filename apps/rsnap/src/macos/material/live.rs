//! Retained live decorations move with the pointer without submitting a full-screen Metal frame.
use std::{
	cell::{Cell, RefCell},
	ptr,
};

use gpui::Rgba;
use image::RgbaImage;
use objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{NSColor, NSView, NSWindowOrderingMode};
use objc2_core_foundation::{CFData, CFRetained, CFType, CGPoint, CGSize};
use objc2_core_graphics::{
	CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
	CGPath, kCGColorSpaceSRGB,
};
use objc2_foundation::NSRect;
use objc2_quartz_core::{CALayer, kCAFilterNearest};

use crate::macos::material::{Frame, Material};
use crate::macos::{
	overlay::chrome::{self, HALO, Loupe},
	selection,
};

pub(in crate::macos) struct LiveChrome {
	view: Retained<NSView>,
	halo: Retained<CALayer>,
	hud: Retained<CALayer>,
	loupe: Retained<CALayer>,
	pixels: Retained<CALayer>,
	center: Retained<CALayer>,
	color_space: CFRetained<CGColorSpace>,
	last_patch: RefCell<Option<RgbaImage>>,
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
			last_patch: Default::default(),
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
			self.last_patch.take();
			unsafe { self.pixels.setContents(None) };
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

		self.halo.setPosition(CGPoint::new(
			f64::from(pointer.0),
			self.view.bounds().size.height - f64::from(pointer.1),
		));

		place(&self.hud, primary.map(|f| mat.local(f)));
		place(&self.loupe, loupe.as_ref().map(|l| mat.local(l.frame)));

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
		if self.center.isHidden() != patch.is_none() {
			self.center.setHidden(patch.is_none());
		}

		let mut previous = self.last_patch.borrow_mut();

		if *previous == patch {
			return;
		}

		let bitmap = patch.as_ref().and_then(|im| self.bitmap(im));

		unsafe {
			self.pixels.setContents(bitmap.as_deref().map(|im| {
				let cf: &CFType = im.as_ref();

				cf.as_ref()
			}));
		}
		*previous = patch;
	}

	fn bitmap(&self, patch: &RgbaImage) -> Option<CFRetained<CGImage>> {
		let data = CFData::from_bytes(patch.as_raw());
		let provider = CGDataProvider::with_cf_data(Some(&data))?;
		let side = patch.width() as usize;

		unsafe {
			CGImage::new(
				side,
				side,
				8,
				32,
				side * 4,
				Some(&self.color_space),
				// Each magnified cell shows the sampled RGB on an opaque surface.
				CGBitmapInfo(CGImageAlphaInfo::NoneSkipLast.0),
				Some(&provider),
				ptr::null(),
				false,
				CGColorRenderingIntent::RenderingIntentDefault,
			)
		}
	}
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
