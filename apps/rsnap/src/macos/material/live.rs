//! Retained live decorations move with the pointer without submitting a full-screen Metal frame.
use std::slice;
use std::{
	cell::{Cell, RefCell},
	ptr,
};

use gpui::Rgba;
use image::RgbaImage;
use objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{NSColor, NSView, NSWindowOrderingMode};
use objc2_core_foundation::{CFDictionary, CFNumber, CFPropertyList, CFRetained, CFType, CGSize};
use objc2_core_graphics::{CGColor, CGColorSpace, CGMutablePath, CGPath, kCGColorSpaceSRGB};
use objc2_foundation::NSRect;
use objc2_io_surface::{
	IOSurfaceLockOptions, IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceColorSpace,
	kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth,
};
use objc2_quartz_core::{CALayer, CAShapeLayer, kCAFillRuleEvenOdd, kCAFilterNearest};

use crate::macos::material::{Frame, Material};
use crate::macos::{
	overlay::chrome::{self, HALO, Loupe},
	selection,
};

pub(in crate::macos) struct LiveChrome {
	pub(super) view: Retained<NSView>,
	halo: Retained<CALayer>,
	sampling_halo: bool,
	hud: Retained<CALayer>,
	loupe: Retained<CALayer>,
	pixels: Retained<CALayer>,
	center: Retained<CALayer>,
	color_profile: CFRetained<CFPropertyList>,
	samples: RefCell<SampleCache>,
	dark: Cell<Option<bool>>,
}
impl LiveChrome {
	pub fn new(
		parent: &NSView,
		metal: &NSView,
		mtm: MainThreadMarker,
		sampling_halo: Option<(&CALayer, f64)>,
	) -> Option<Self> {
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

		let halo = child(sampling_halo.map_or(&*root, |(parent, _)| parent));

		if let Some((_, scale)) = sampling_halo {
			halo.setHidden(true);
			halo.setZPosition(1.);

			paint_sampling_halo(&halo, scale.max(1.));
		} else {
			paint_quick_halo(&halo);
		}

		Some(Self {
			view,
			halo,
			sampling_halo: sampling_halo.is_some(),
			hud,
			loupe,
			pixels,
			center,
			color_profile: CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?
				.property_list()?,
			samples: Default::default(),
			dark: Cell::new(None),
		})
	}
	pub(super) fn has_sampling_halo(&self) -> bool {
		self.sampling_halo
	}
	pub(super) fn clip_sampling_panels(&self) {
		self.hud.setMasksToBounds(true);
		self.loupe.setMasksToBounds(true);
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

			if self.sampling_halo {
				self.halo.setHidden(true);
			}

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

			if self.sampling_halo {
				self.halo.setHidden(false);
			}
		}
		if self.dark.replace(Some(dark)) != Some(dark) {
			let (fill, border, shadow) = chrome::surface_style(Some(mat), dark);

			for panel in [&self.hud, &self.loupe] {
				panel.setBackgroundColor(Some(&color(fill.into()).CGColor()));
				panel.setBorderColor(Some(&color(border).CGColor()));

				set_shadow(panel, 0x00000022, f64::from(shadow));
			}
		}

		let position = if self.sampling_halo {
			mat.local((pointer.0, pointer.1, 0., 0.)).origin
		} else {
			let halo = selection::rect(
				f64::from(pointer.0),
				self.view.bounds().size.height - f64::from(pointer.1),
				0.,
				0.,
			);

			mat.live_relative(halo).origin
		};

		self.halo.setPosition(position);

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

		if samples.select(patch, &self.color_profile) {
			let content = samples.current.map(|i| &samples.entries[i].1);
			let (fill, texture) = match content {
				Some(SampleContent::Fill(fill)) => (Some(&**fill), None),
				Some(SampleContent::Texture(surface)) => {
					let object: &CFType = surface.as_ref();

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
	fn select(&mut self, patch: Option<RgbaImage>, profile: &CFPropertyList) -> bool {
		let Some(patch) = patch else {
			return self.current.take().is_some();
		};

		if self.current.is_some_and(|i| self.entries[i].0 == patch) {
			return false;
		}

		self.current = self.entries.iter().rposition(|(image, _)| *image == patch).or_else(|| {
			let content = SampleContent::new(&patch, profile)?;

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
	Texture(CFRetained<IOSurfaceRef>),
}
impl SampleContent {
	fn new(patch: &RgbaImage, profile: &CFPropertyList) -> Option<Self> {
		if let Some([r, g, b]) = uniform_rgb(patch) {
			let color = NSColor::colorWithSRGBRed_green_blue_alpha(
				f64::from(r) / 255.,
				f64::from(g) / 255.,
				f64::from(b) / 255.,
				1.,
			);

			Some(Self::Fill(color.CGColor()))
		} else {
			Self::sample_surface(patch, profile).map(Self::Texture)
		}
	}

	fn sample_surface(
		patch: &RgbaImage,
		profile: &CFPropertyList,
	) -> Option<CFRetained<IOSurfaceRef>> {
		let width = CFNumber::new_i64(i64::from(patch.width()));
		let height = CFNumber::new_i64(i64::from(patch.height()));
		let bytes = CFNumber::new_i32(4);
		let format = CFNumber::new_i32(i32::from_be_bytes(*b"BGRA"));
		let properties = CFDictionary::from_slices(
			&unsafe {
				[
					kIOSurfaceWidth,
					kIOSurfaceHeight,
					kIOSurfaceBytesPerElement,
					kIOSurfacePixelFormat,
				]
			},
			&[&*width, &*height, &*bytes, &*format],
		);
		let surface = unsafe { IOSurfaceRef::new(properties.as_opaque()) }?;
		let options = IOSurfaceLockOptions::empty();

		unsafe {
			surface.set_value(kIOSurfaceColorSpace, profile);

			if surface.lock(options, ptr::null_mut()) != 0 {
				return None;
			}

			// A fresh surface owns the sample until Core Animation finishes presenting it.
			let address = surface.base_address().cast::<[u8; 4]>().as_ptr();
			let stride = surface.bytes_per_row();
			let cells = patch.width() as usize;

			for (y, row) in patch.as_raw().as_chunks::<4>().0.chunks_exact(cells).enumerate() {
				let start = address.byte_add(y * stride);
				let output = slice::from_raw_parts_mut(start, cells);

				for (pixel, &[r, g, b, _]) in output.iter_mut().zip(row) {
					*pixel = [b, g, r, 255];
				}
			}

			if surface.unlock(options, ptr::null_mut()) != 0 {
				return None;
			}
		}

		Some(surface)
	}
}

/// Inside-out rings described by outer radius, stroke width, and RGBA color.
pub(in crate::macos) fn sampling_halo_rings(scale: f64) -> [(f64, f64, u32); 3] {
	const OUTLINE: f64 = 0.6;
	const BAND: f64 = 1.;
	const DARK: u32 = 0x071f2de8;

	// The radius encloses all 81 pixels even when the pointer lies on a pixel boundary.
	let clear = 8. / scale.max(1.);

	[
		(clear + OUTLINE, OUTLINE, DARK),
		(clear + OUTLINE + BAND, BAND, 0x8cefffff),
		(clear + 2. * OUTLINE + BAND, OUTLINE, DARK),
	]
}

fn paint_sampling_halo(halo: &CALayer, scale: f64) {
	let [(inner, outline, edge), (_, _, fill), (outer, _, _)] = sampling_halo_rings(scale);
	let extent = (outer * scale).ceil() / scale;
	let path = CGMutablePath::new();

	for radius in [inner - outline * 0.5, outer - outline * 0.5] {
		let origin = extent - radius;
		let ellipse = selection::rect(origin, origin, 2. * radius, 2. * radius);

		unsafe { CGMutablePath::add_ellipse_in_rect(Some(&path), ptr::null(), ellipse) };
	}

	let ring = CAShapeLayer::layer();

	ring.setFrame(selection::rect(-extent, -extent, 2. * extent, 2. * extent));
	ring.setContentsScale(scale);
	ring.setPath(Some(&path));
	ring.setFillRule(unsafe { kCAFillRuleEvenOdd });
	ring.setFillColor(Some(&color(gpui::rgba(fill)).CGColor()));
	ring.setStrokeColor(Some(&color(gpui::rgba(edge)).CGColor()));
	ring.setLineWidth(outline);
	halo.addSublayer(&ring);
}

fn paint_quick_halo(halo: &CALayer) {
	for (d, fill, shadow, radius) in HALO {
		let disk = child(halo);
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

	use crate::macos::material::live::{
		self, CGColorSpace, RgbaImage, SampleCache, SampleContent, kCGColorSpaceSRGB,
	};

	#[test]
	fn sample_cache_reuses_only_identical_pixels() {
		let profile = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
			.unwrap()
			.property_list()
			.unwrap();
		let flat = RgbaImage::from_pixel(9, 9, Rgba([19, 31, 47, 255]));
		let mut edge = flat.clone();

		edge.put_pixel(8, 8, Rgba([19, 31, 48, 255]));

		let mut samples = SampleCache::default();

		assert!(samples.select(Some(flat.clone()), &profile));
		assert!(!samples.select(Some(flat.clone()), &profile));
		assert!(samples.select(Some(edge.clone()), &profile));
		assert!(matches!(samples.entries[0].1, SampleContent::Fill(_)));
		assert!(matches!(samples.entries[1].1, SampleContent::Texture(_)));
		assert!(samples.select(Some(flat), &profile));
		assert!(samples.select(Some(edge.clone()), &profile));
		assert_eq!((samples.entries.len(), samples.current), (2, Some(1)));

		for n in 0..12 {
			edge.put_pixel(8, 7, Rgba([n, 31, 48, 255]));

			assert!(samples.select(Some(edge.clone()), &profile));
		}

		assert_eq!(samples.entries[samples.current.unwrap()].0, edge);
		assert_eq!(samples.entries.len(), 8);
		assert!(samples.select(None, &profile));
		assert!(!samples.select(None, &profile));
	}

	#[test]
	fn flat_fill_preserves_a_single_different_cell() {
		let mut image = RgbaImage::from_pixel(9, 9, Rgba([19, 31, 47, 255]));

		assert_eq!(live::uniform_rgb(&image), Some([19, 31, 47]));

		image.put_pixel(8, 8, Rgba([19, 31, 48, 255]));

		assert_eq!(live::uniform_rgb(&image), None);
	}
}
