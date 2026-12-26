//! Native views compose the desktop, selection, and glass under the capture canvas.
#[cfg(any(debug_assertions, feature = "hud-bench"))] pub(super) mod verify;
#[cfg(any(debug_assertions, feature = "hud-bench"))] pub(super) mod window_test;

mod classic;
mod live;
mod viewport;

pub(super) use classic::ClassicStyle;

use std::cell::RefCell;

use image::imageops;
use nsh_core::color::{self, Hsla};
use objc2::{
	AnyThread as _, MainThreadMarker, MainThreadOnly,
	rc::{Allocated, Retained},
	runtime::AnyClass,
};
use objc2_app_kit::{
	NSColor, NSColorSpace, NSGlassEffectContainerView, NSGlassEffectView, NSGlassEffectViewStyle,
	NSImage, NSImageDynamicRange, NSImageScaling, NSImageView, NSView, NSWindow,
	NSWindowOrderingMode,
};
use objc2_core_graphics::{CGImage, CGRectOffset, CGRectUnion};
use objc2_foundation::{NSRect, NSString, NSUserDefaults};

use crate::macos::{
	capture, hdr, platform,
	selection::{self, SelectionView},
	stream::ScreenPixels,
};
use rsnap_capture_core::{RectPoints, RgbaExportImage};

pub(super) type Frame = (f32, f32, f32, f32);

pub(super) enum Backdrop<'a> {
	Live,
	Frozen(&'a CGImage),
	Scrolling(&'a CGImage, Option<(ScreenPixels, RectPoints)>),
}

// Read the same material and tint for the capture surfaces and the settings sample.
pub(super) struct OverlayStyle {
	pub classic: Option<ClassicStyle>,
	pub liquid: bool,
	pub clear: bool,
	pub tint: Hsla,
	pub strength: f64,
}
impl OverlayStyle {
	pub fn read() -> Self {
		let enabled = flag("hudGlassEnabled", true);
		let liquid = enabled && liquid_glass_class().is_some() && prefers_liquid_glass();
		let clear = platform::preference("liquidGlassStyle").as_deref() != Some("regular");
		let (h, s, v, t) = (
			number("hudTintHue", 0.6399985),
			number("hudTintSaturation", 0.991548),
			number("hudTintBrightness", 0.574993),
			tint_strength(),
		);
		let l = v * (1. - s * 0.5);
		let sat = if l <= 0. || l >= 1. { 0. } else { (v - l) / l.min(1. - l) };
		let tint = color::hsla(h as f32, sat as f32, l as f32, 1.);
		let classic = (enabled && !liquid).then(ClassicStyle::read);

		Self { classic, liquid, clear, tint, strength: t }
	}

	pub fn liquid_tint_alpha(&self) -> Option<f64> {
		(self.strength > 0.).then_some(self.strength * if self.clear { 0.38 } else { 0.12 })
	}
}

pub(super) struct Material {
	appearance: Option<PickerAppearance>,
	viewport: Option<viewport::Viewport>,
	backing: Retained<NSImageView>,
	pub(super) live_chrome: live::LiveChrome,
	pub selection: Retained<SelectionView>,
	pub hover: Option<super::hover::Hover>,
	pub foreground: Retained<super::foreground::Foreground>,
	glass: Option<LiquidGlass>,
	classic: Option<classic::ClassicGlass>,
	pub style: OverlayStyle,
}
impl Material {
	pub fn new(canvas: &NSView, sampling_scale: Option<f64>) -> Option<Self> {
		let parent = unsafe { canvas.superview() }?;
		let mtm = MainThreadMarker::new()?;
		let backing = NSImageView::initWithFrame(NSImageView::alloc(mtm), canvas.frame());

		backing.setImageScaling(NSImageScaling::ScaleAxesIndependently);
		parent.addSubview_positioned_relativeTo(
			&backing,
			NSWindowOrderingMode::Below,
			Some(canvas),
		);

		let selection = SelectionView::new(canvas.frame(), mtm);

		parent.addSubview_positioned_relativeTo(
			&selection,
			NSWindowOrderingMode::Below,
			Some(canvas),
		);

		let hover = super::hover::Hover::new(&selection);
		let style = OverlayStyle::read();
		let glass = liquid_glass_class().filter(|_| style.liquid).map(|class| {
			let tint = style.liquid_tint_alpha().map(tint_color);

			LiquidGlass::new(class, canvas, &parent, style.clear, tint.as_deref(), mtm)
		});
		let classic = style.classic.map(|style| classic::ClassicGlass::new(&parent, canvas, style));
		let sampling_halo =
			sampling_scale.map(|scale| (selection.layer().expect("layer-backed selection"), scale));
		let live_chrome = live::LiveChrome::new(
			&parent,
			canvas,
			mtm,
			sampling_halo.as_ref().map(|(layer, scale)| (&**layer, *scale)),
		)?;
		let foreground = super::foreground::Foreground::new(mtm);

		canvas.addSubview(&foreground);

		Some(Self {
			appearance: None,
			viewport: None,
			live_chrome,
			backing,
			selection,
			hover,
			foreground,
			glass,
			classic,
			style,
		})
	}

	pub fn begin_live(&mut self, canvas: &NSView) {
		let Some(glass) = &self.glass else { return };

		if self.style.clear {
			self.appearance = self.backing.window().and_then(PickerAppearance::acquire);
		}

		let Some(view) = viewport::Viewport::new(
			canvas,
			self.backing.bounds(),
			!self.live_chrome.has_sampling_halo(),
		) else {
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
		self.live_chrome.hide();
		self.appearance.take();

		if let Some(v) = self.viewport.take() {
			v.canvas.addSubview(&self.foreground);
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

	pub fn place(&self, primary: Option<Frame>, loupe: Option<Frame>, desktop: Backdrop<'_>) {
		let frozen = !matches!(desktop, Backdrop::Live);
		let scrolling = matches!(desktop, Backdrop::Scrolling(..));
		let primary = primary.map(|frame| self.local(frame));
		let loupe = loupe.map(|frame| self.local(frame));
		let live = primary.filter(|_| !frozen);
		let toolbar = primary.filter(|_| frozen);

		if let Some(classic) = &self.classic {
			classic.place(live, loupe, toolbar, scrolling);
		}
		if let Some(glass) = &self.glass {
			let source = match desktop {
				Backdrop::Live => None,
				Backdrop::Frozen(image) => Some((image, None)),
				Backdrop::Scrolling(image, pixels) => Some((image, pixels)),
			};

			if let (Some((image, pixels)), Some(frame)) = (source, toolbar) {
				glass.update_backdrop(frame, self.backing.bounds(), image, pixels);
			} else if !glass.backdrop.isHidden() {
				glass.backdrop.setHidden(true);
				glass.backdrop.setImage(None);
				glass.source.take();
			}

			glass.place_live(
				live.map(|r| self.live_relative(r)),
				loupe.map(|r| self.live_relative(r)),
			);

			LiquidGlass::place(&glass.toolbar, toolbar);
		}

		if scrolling && self.backing.image().is_some() {
			self.backing.setImage(None);
		}
	}
}

// The picker must leave the source app's menus and keyboard focus intact.
// AppKit subdues Clear in a non-key panel. The appearance selectors are
// undocumented. Keep the system default if either signature is unavailable.
struct PickerAppearance(Retained<NSWindow>);
impl PickerAppearance {
	fn acquire(window: Retained<NSWindow>) -> Option<Self> {
		if window.isKeyWindow() {
			return None;
		}

		let class = window.class();

		class.verify_sel::<(), ()>(objc2::sel!(acquireKeyAppearance)).ok()?;
		class.verify_sel::<(), ()>(objc2::sel!(resignKeyAppearance)).ok()?;

		// SAFETY: Both no-argument, void methods were checked on this panel.
		unsafe {
			let _: () = objc2::msg_send![&*window, acquireKeyAppearance];
		}

		Some(Self(window))
	}
}
impl Drop for PickerAppearance {
	fn drop(&mut self) {
		if !self.0.isKeyWindow() {
			// SAFETY: The guard retains the same panel checked in acquire.
			unsafe {
				let _: () = objc2::msg_send![&*self.0, resignKeyAppearance];
			}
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
	source: RefCell<Option<RgbaExportImage>>,
}
impl LiquidGlass {
	fn new(
		class: &AnyClass,
		canvas: &NSView,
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
			Some(canvas),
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
		parent.addSubview_positioned_relativeTo(&host, NSWindowOrderingMode::Below, Some(canvas));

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
		parent.addSubview_positioned_relativeTo(
			&toolbar,
			NSWindowOrderingMode::Below,
			Some(canvas),
		);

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
		pixels: Option<(ScreenPixels, RectPoints)>,
	) {
		let scale = CGImage::width(Some(frozen)) as f64 / bounds.size.width;
		let crop = RectPoints::new(
			(frame.origin.x * scale).round() as u32,
			((bounds.size.height - frame.max().y) * scale).round() as u32,
			(frame.size.width * scale).round() as u32,
			(frame.size.height * scale).round() as u32,
		);
		// Keep just the toolbar pixels. Holding a display buffer behind the glass
		// takes a slot away from the stream used for stitching.
		let live = pixels.and_then(|(pixels, region)| {
			let area = region.scaled(scale as f32);

			pixels.crop(RectPoints::new(
				crop.x.checked_sub(area.x)?,
				crop.y.checked_sub(area.y)?,
				crop.width,
				crop.height,
			))
		});

		if self.backdrop.frame() == frame
			&& self.backdrop.image().is_some()
			&& self.source.borrow().as_ref() == live.as_ref()
		{
			return;
		}

		let still;
		let image = if let Some(image) = &live {
			image.as_image()
		} else {
			let Some(patch) = CGImage::with_image_in_rect(Some(frozen), hdr::pixel_rect(crop))
			else {
				return;
			};
			let Ok(image) = capture::draw_rgba(&patch) else { return };

			still = image;

			&still
		};
		// Keep page colors under the glass, but remove letter-sized details
		// that compete with icons and style labels in either toolbar state.
		let sample = imageops::thumbnail(
			image,
			(frame.size.width / 6.).ceil() as u32,
			(frame.size.height / 6.).ceil() as u32,
		);

		if let Ok(patch) = hdr::sdr_layer(&sample) {
			let bitmap = NSImage::initWithCGImage_size(NSImage::alloc(), &patch, frame.size);

			self.backdrop.setFrame(frame);
			self.backdrop.setImage(Some(&bitmap));
			self.backdrop.setHidden(false);

			*self.source.borrow_mut() = live;
		}
	}
}

pub(super) fn liquid_glass_class() -> Option<&'static AnyClass> {
	AnyClass::get(c"NSGlassEffectView")
}

pub(super) fn prefers_liquid_glass() -> bool {
	platform::preference("hudGlassMode").as_deref() != Some("classic_glass")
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
		// Preserve the original strength for users who only picked a color.
		0.303452
	} else {
		0.
	}
}

pub(super) fn tint_swatch_color() -> Option<Retained<NSColor>> {
	let prefs = NSUserDefaults::standardUserDefaults();

	(prefs.objectForKey(objc2_foundation::ns_string!("hudTintHue")).is_some()
		|| prefs.doubleForKey(objc2_foundation::ns_string!("hudTint")) > 0.)
		.then(|| tint_color(1.))
}

fn tint_color(alpha: f64) -> Retained<NSColor> {
	NSColor::colorWithColorSpace_hue_saturation_brightness_alpha(
		&NSColorSpace::sRGBColorSpace(),
		number("hudTintHue", 0.6399985),
		number("hudTintSaturation", 0.991548),
		number("hudTintBrightness", 0.574993),
		alpha,
	)
}

fn number(key: &str, default: f64) -> f64 {
	let prefs = NSUserDefaults::standardUserDefaults();
	let key = NSString::from_str(key);

	if prefs.objectForKey(&key).is_some() { prefs.doubleForKey(&key) } else { default }
}
