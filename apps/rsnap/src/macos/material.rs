//! Native views compose the desktop, selection, and glass under GPUI's input surface.
#[cfg(debug_assertions)]
pub(super) mod verify;
#[cfg(any(debug_assertions, feature = "hud-bench"))]
pub(super) mod window_test;

mod live;
mod viewport;

use std::cell::RefCell;
use std::ptr;

use gpui::Hsla;
use gpui::Window;
use objc2::runtime::AnyObject;
use objc2::{
	AnyThread as _, MainThreadMarker, MainThreadOnly,
	rc::{Allocated, Retained},
	runtime::AnyClass,
};
use objc2_app_kit::NSImageDynamicRange;
use objc2_app_kit::{NSColor, NSImage, NSImageScaling, NSImageView, NSView, NSWindowOrderingMode};
use objc2_app_kit::{
	NSColorSpace, NSGlassEffectContainerView, NSGlassEffectView, NSGlassEffectViewStyle,
};
use objc2_core_graphics::{CGImage, CGRectOffset, CGRectUnion};
use objc2_core_image::{CIContext, CIImage};
use objc2_foundation::{NSDictionary, NSNumber};
use objc2_foundation::{NSRect, NSString, NSUserDefaults};

use crate::macos::{
	platform,
	selection::{self, SelectionView},
	stream::ScreenPixels,
};

pub(super) type Frame = (f32, f32, f32, f32);

pub(super) enum Backdrop<'a> {
	Live,
	Frozen(&'a CGImage),
	Scrolling(&'a CGImage, Option<ScreenPixels>),
}

pub(super) struct Material {
	viewport: Option<viewport::Viewport>,
	backing: Retained<NSImageView>,
	pub(super) live_chrome: live::LiveChrome,
	pub selection: Retained<SelectionView>,
	pub hover: Option<super::hover::Hover>,
	pub foreground: Retained<super::foreground::Foreground>,
	glass: Option<LiquidGlass>,
	classic: Option<Retained<NSImageView>>,
	pub blur: f64,
	pub tint: Hsla,
	pub strength: f32,
	pub opacity: f32,
	pub enabled: bool,
	pub clear: bool,
	pub liquid: bool,
}
impl Material {
	pub fn new(window: &Window) -> Option<Self> {
		let metal = platform::native_view(window)?;
		let parent = unsafe { metal.superview() }?;
		let mtm = MainThreadMarker::new()?;
		let backing = NSImageView::initWithFrame(NSImageView::alloc(mtm), metal.frame());

		backing.setImageScaling(NSImageScaling::ScaleAxesIndependently);
		parent.addSubview_positioned_relativeTo(&backing, NSWindowOrderingMode::Below, Some(metal));

		let selection = SelectionView::new(metal.frame(), mtm);

		parent.addSubview_positioned_relativeTo(
			&selection,
			NSWindowOrderingMode::Below,
			Some(metal),
		);

		let hover = super::hover::Hover::new(&selection);
		let enabled = flag("hudGlassEnabled", true);
		let class = liquid_glass_class().filter(|_| prefers_liquid_glass());
		let clear = platform::preference("liquidGlassStyle").as_deref() != Some("regular");
		let (h, s, v, t) = (
			number("hudTintHue", 0.6399985),
			number("hudTintSaturation", 0.991548),
			number("hudTintBrightness", 0.574993),
			tint_strength(),
		);
		let l = v * (1. - s * 0.5);
		let sat = if l <= 0. || l >= 1. { 0. } else { (v - l) / l.min(1. - l) };
		let tint = gpui::hsla(h as f32, sat as f32, l as f32, 1.);
		let glass = class.filter(|_| enabled).map(|class| {
			let tint = (t > 0.).then(|| tint_color(t * if clear { 0.38 } else { 0.12 }));

			LiquidGlass::new(class, metal, &parent, clear, tint.as_deref(), mtm)
		});
		let blur = number("hudBlur", 0.503).clamp(0., 1.);
		let classic = (enabled && class.is_none() && blur > 0.01).then(|| {
			let view = NSImageView::initWithFrame(NSImageView::alloc(mtm), NSRect::ZERO);

			view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
			view.setAlphaValue(0.88 + 0.12 * blur);
			view.setWantsLayer(true);

			if let Some(layer) = view.layer() {
				layer.setCornerRadius(18.);
				layer.setMasksToBounds(true);
			}

			view.setHidden(true);
			parent.addSubview_positioned_relativeTo(
				&view,
				NSWindowOrderingMode::Below,
				Some(metal),
			);

			view
		});
		let live_chrome = live::LiveChrome::new(&parent, metal, mtm)?;
		let foreground = super::foreground::Foreground::new(mtm);

		metal.addSubview(&foreground);

		Some(Self {
			viewport: None,
			live_chrome,
			backing,
			selection,
			hover,
			foreground,
			glass,
			classic,
			blur,
			tint,
			strength: t as f32,
			opacity: number("hudOpacity", 0.5).clamp(0., 1.) as f32,
			enabled,
			clear,
			liquid: enabled && class.is_some(),
		})
	}
	pub fn begin_live(&mut self, window: &Window) {
		let Some(glass) = &self.glass else { return };
		let Some(view) = platform::native_view(window)
			.and_then(|metal| viewport::Viewport::new(metal, self.backing.bounds()))
		else {
			return;
		};

		view.view.addSubview(&glass.host);
		view.view.addSubview(&self.live_chrome.view);
		view.view.addSubview(&self.foreground);

		self.viewport = Some(view);
	}
	pub fn follow(&self, pointer: (f32, f32), primary: Option<Frame>, loupe: Option<Frame>) {
		if let Some(v) = &self.viewport {
			v.follow(
				self.backing.bounds(),
				self.local((pointer.0, pointer.1, 1., 1.)),
				[primary, loupe].map(|f| f.map(|f| self.local(f))),
			);
		}
	}
	pub fn end_live(&mut self) {
		if let Some(v) = self.viewport.take() {
			v.metal.addSubview(&self.foreground);
			// Neither of the other live views is used after the editor freezes.
			v.view.removeFromSuperview();
		}
	}
	pub fn freeze(&self, image: &CGImage) {
		if CGImage::bits_per_component(Some(image)) > 8 {
			self.backing.setPreferredImageDynamicRange(NSImageDynamicRange::High);
		}

		let bitmap =
			NSImage::initWithCGImage_size(NSImage::alloc(), image, self.backing.bounds().size);

		self.backing.setImage(Some(&bitmap));
	}
	pub fn local(&self, (x, y, w, h): Frame) -> NSRect {
		selection::rect(
			x.into(),
			self.backing.bounds().size.height - f64::from(y + h),
			w.into(),
			h.into(),
		)
	}
	fn live_relative(&self, rect: NSRect) -> NSRect {
		self.viewport.as_ref().map_or(rect, |view| view.local(rect))
	}
	pub fn foreground_frame(&self, f: Frame) -> NSRect {
		let r = self.local(f);

		if let Some(viewport) = &self.viewport {
			return viewport.local(r);
		}

		unsafe { self.foreground.superview() }
			.map_or(r, |v| v.convertRect_fromView(r, Some(&self.backing)))
	}
	pub fn place(
		&self,
		primary: Option<Frame>,
		loupe: Option<Frame>,
		desktop: Backdrop<'_>,
		dark: bool,
	) {
		let frozen = match &desktop {
			Backdrop::Live => None,
			Backdrop::Frozen(image) | Backdrop::Scrolling(image, _) => Some(*image),
		};
		let scrolling = matches!(desktop, Backdrop::Scrolling(..));

		if let Some(view) = &self.classic {
			if let Some((frame, image)) = primary.zip(frozen) {
				let rect = self.local(frame);

				if view.frame() != rect || view.image().is_none() {
					let (x, y, w, h) = frame;
					let scale =
						CGImage::width(Some(image)) as f64 / self.backing.bounds().size.width;
					let crop = selection::rect(
						f64::from(x) * scale,
						f64::from(y) * scale,
						f64::from(w) * scale,
						f64::from(h) * scale,
					);
					let patch = CGImage::with_image_in_rect(Some(image), crop)
						.and_then(|source| self.frozen_glass(&source, dark))
						.map(|patch| {
							NSImage::initWithCGImage_size(NSImage::alloc(), &patch, rect.size)
						});

					view.setImage(patch.as_deref());
					view.setFrame(rect);
				}

				view.setHidden(false);
			} else {
				view.setHidden(true);
			}
		}
		if let Some(glass) = &self.glass {
			let frame = primary.map(|p| self.local(p));

			if let (Backdrop::Scrolling(image, pixels), Some(frame)) = (desktop, frame) {
				glass.update_backdrop(frame, self.backing.bounds(), image, pixels);
			} else if !glass.backdrop.isHidden() {
				glass.backdrop.setHidden(true);
				glass.backdrop.setImage(None);
				glass.source.take();
			}

			glass.place_live(
				frame.filter(|_| frozen.is_none()).map(|r| self.live_relative(r)),
				loupe.map(|p| self.live_relative(self.local(p))),
			);

			LiquidGlass::place(&glass.toolbar, frame.filter(|_| frozen.is_some()));
		}

		if scrolling && self.backing.image().is_some() {
			self.backing.setImage(None);
		}
	}

	fn frozen_glass(&self, source: &CGImage, dark: bool) -> Option<Retained<CGImage>> {
		thread_local! { static CONTEXT: Retained<CIContext> = unsafe { CIContext::contextWithOptions(None) }; }
		// Clamp before filtering so the toolbar does not acquire transparent edges.
		unsafe {
			let input = CIImage::imageWithCGImage(source);
			let extent = input.extent();
			let blur = NSDictionary::from_slices(
				&[&*NSString::from_str("inputRadius")],
				&[&*NSNumber::new_f64(14. + self.blur * 32.) as &AnyObject],
			);
			let colors = NSDictionary::from_slices(
				&[
					&*NSString::from_str("inputSaturation"),
					&*NSString::from_str("inputContrast"),
					&*NSString::from_str("inputBrightness"),
				],
				&[
					&*NSNumber::new_f64(1.18 + f64::from(self.strength) * 0.42) as &AnyObject,
					&*NSNumber::new_f64(1.04),
					&*NSNumber::new_f64(if dark { 0.015 } else { -0.01 }),
				],
			);
			let filtered = input
				.imageByClampingToExtent()
				.imageByApplyingFilter_withInputParameters(
					&NSString::from_str("CIGaussianBlur"),
					&blur,
				)
				.imageByCroppingToRect(extent)
				.imageByApplyingFilter_withInputParameters(
					&NSString::from_str("CIColorControls"),
					&colors,
				);

			CONTEXT.with(|context| context.createCGImage_fromRect(&filtered, extent))
		}
	}
}

struct LiquidGlass {
	host: Retained<NSView>,
	live: Retained<NSGlassEffectContainerView>,
	hud: Retained<NSGlassEffectView>,
	loupe: Retained<NSGlassEffectView>,
	toolbar: Retained<NSGlassEffectView>,
	backdrop: Retained<NSImageView>,
	source: RefCell<Option<ScreenPixels>>,
}
impl LiquidGlass {
	fn new(
		class: &AnyClass,
		metal: &NSView,
		parent: &NSView,
		clear: bool,
		tint: Option<&NSColor>,
		mtm: MainThreadMarker,
	) -> Self {
		let backdrop = NSImageView::initWithFrame(NSImageView::alloc(mtm), NSRect::ZERO);

		backdrop.setImageScaling(NSImageScaling::ScaleAxesIndependently);
		backdrop.setWantsLayer(true);

		if let Some(layer) = backdrop.layer() {
			layer.setCornerRadius(18.);
			layer.setMasksToBounds(true);
		}

		backdrop.setHidden(true);
		parent.addSubview_positioned_relativeTo(
			&backdrop,
			NSWindowOrderingMode::Below,
			Some(metal),
		);

		// Batch the two live surfaces in one native backdrop pass. At the default
		// spacing AppKit keeps the two panel shapes separate.
		let container_class = AnyClass::get(c"NSGlassEffectContainerView")
			.expect("Liquid Glass container is available with NSGlassEffectView");
		let alloc: Allocated<NSGlassEffectContainerView> =
			unsafe { objc2::msg_send![container_class, alloc] };
		let group = NSGlassEffectContainerView::initWithFrame(alloc, NSRect::ZERO);
		let content = NSView::initWithFrame(NSView::alloc(mtm), group.bounds());
		let host = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);

		host.setWantsLayer(true);
		group.setContentView(Some(&content));
		host.addSubview(&group);
		parent.addSubview_positioned_relativeTo(&host, NSWindowOrderingMode::Below, Some(metal));

		let make = || {
			// Resolve the class at runtime because older supported systems use Classic Glass.
			let alloc: Allocated<NSGlassEffectView> = unsafe { objc2::msg_send![class, alloc] };
			let view = NSGlassEffectView::initWithFrame(alloc, NSRect::ZERO);

			view.setStyle(if clear {
				NSGlassEffectViewStyle::Clear
			} else {
				NSGlassEffectViewStyle::Regular
			});
			view.setCornerRadius(18.);
			view.setTintColor(tint);
			view.setContentView(Some(&NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO)));
			view.setHidden(true);

			view
		};
		let hud = make();
		let loupe = make();
		let toolbar = make();

		content.addSubview(&hud);
		content.addSubview(&loupe);
		parent.addSubview_positioned_relativeTo(&toolbar, NSWindowOrderingMode::Below, Some(metal));

		Self { host, live: group, hud, loupe, toolbar, backdrop, source: RefCell::default() }
	}
	fn place_live(&self, hud: Option<NSRect>, loupe: Option<NSRect>) {
		let Some(bounds) = hud.or(loupe) else {
			if !self.live.isHidden() {
				self.live.setHidden(true);
			}

			return;
		};
		let bounds = loupe.map_or(bounds, |r| CGRectUnion(bounds, r));
		let local = |r| CGRectOffset(r, -bounds.origin.x, -bounds.origin.y);
		// Keep the transparent host wide enough for previously seen coordinate labels.
		// The native material views retain their visible sizes inside it.
		let previous = self.host.frame();
		let mut host_frame = bounds;

		host_frame.size.width = previous.size.width.max(bounds.size.width);

		if previous.size != host_frame.size {
			self.host.setFrame(host_frame);
			self.live.setFrameSize(host_frame.size);
			self.live.layoutSubtreeIfNeeded();
		} else if previous.origin != host_frame.origin {
			self.host.setFrameOrigin(host_frame.origin);
		}

		Self::place(&self.hud, hud.map(local));
		Self::place(&self.loupe, loupe.map(local));

		if self.live.isHidden() {
			self.live.setHidden(false);
		}
	}
	fn place(view: &NSGlassEffectView, frame: Option<NSRect>) {
		let Some(frame) = frame else {
			if !view.isHidden() {
				view.setHidden(true);
			}

			return;
		};
		let old = view.frame();
		let resized = old.size != frame.size;

		if resized {
			view.setFrame(frame);
		} else if old.origin != frame.origin {
			view.setFrameOrigin(frame.origin);
		}
		if resized || view.isHidden() {
			view.setNeedsLayout(true);
			view.layoutSubtreeIfNeeded();
			view.setHidden(false);
		}
	}
	fn update_backdrop(
		&self,
		frame: NSRect,
		bounds: NSRect,
		frozen: &CGImage,
		pixels: Option<ScreenPixels>,
	) {
		if self.backdrop.frame() == frame
			&& self
				.source
				.borrow()
				.as_ref()
				.zip(pixels.as_ref())
				.is_some_and(|(a, b)| ptr::eq(&*a.0, &*b.0))
		{
			return;
		}

		let live = pixels.as_ref().and_then(ScreenPixels::native_image);

		if live.is_none() && self.backdrop.frame() == frame && self.backdrop.image().is_some() {
			return;
		}

		let image = live.as_deref().unwrap_or(frozen);
		let scale = CGImage::width(Some(image)) as f64 / bounds.size.width;
		let crop = selection::rect(
			frame.origin.x * scale,
			(bounds.size.height - frame.max().y) * scale,
			frame.size.width * scale,
			frame.size.height * scale,
		);

		if let Some(patch) = CGImage::with_image_in_rect(Some(image), crop) {
			let bitmap = NSImage::initWithCGImage_size(NSImage::alloc(), &patch, frame.size);

			self.backdrop.setFrame(frame);
			self.backdrop.setImage(Some(&bitmap));
			self.backdrop.setHidden(false);

			*self.source.borrow_mut() = pixels.filter(|_| live.is_some());
		}
	}
}

pub(super) fn liquid_glass_class() -> Option<&'static AnyClass> {
	AnyClass::get(c"NSGlassEffectView")
}

pub(super) fn prefers_liquid_glass() -> bool {
	platform::preference("hudGlassMode").as_deref() != Some("classic_glass")
}

pub(super) fn number(key: &str, default: f64) -> f64 {
	let prefs = NSUserDefaults::standardUserDefaults();
	let key = NSString::from_str(key);

	if prefs.objectForKey(&key).is_some() { prefs.doubleForKey(&key) } else { default }
}

pub(super) fn flag(key: &str, default: bool) -> bool {
	let prefs = NSUserDefaults::standardUserDefaults();
	let key = NSString::from_str(key);

	if prefs.objectForKey(&key).is_some() { prefs.boolForKey(&key) } else { default }
}

pub(super) fn tint_strength() -> f64 {
	let prefs = NSUserDefaults::standardUserDefaults();
	let key = objc2_foundation::ns_string!("hudTint");

	if prefs.objectForKey(key).is_some() {
		prefs.doubleForKey(key).clamp(0., 1.)
	} else if prefs.objectForKey(objc2_foundation::ns_string!("hudTintHue")).is_some() {
		// The color well saves a hue even if the user has never moved the strength slider.
		0.303452
	} else {
		0.
	}
}

pub(super) fn tint_color(alpha: f64) -> Retained<NSColor> {
	NSColor::colorWithColorSpace_hue_saturation_brightness_alpha(
		&NSColorSpace::sRGBColorSpace(),
		number("hudTintHue", 0.6399985),
		number("hudTintSaturation", 0.991548),
		number("hudTintBrightness", 0.574993),
		alpha,
	)
}
