//! AppKit draws SF Mono and Core Text centers each Phosphor glyph on its optical bounds.
mod hud;

use std::{
	cell::{Cell, RefCell},
	ptr::{self, NonNull},
};

use color_eyre::eyre;
use color_eyre::eyre::Result;
use objc2::ClassType as _;
use objc2::{
	AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained,
	runtime::AnyObject,
};
use objc2_app_kit::{
	NSBezierPath, NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
	NSGraphicsContext, NSStringDrawing as _, NSView,
};
use objc2_core_foundation::CFData;
use objc2_core_foundation::{CFRetained, CFType};
use objc2_core_graphics::{
	CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGDataProvider,
	CGFont, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSAttributedString, NSDictionary, NSPoint, NSRect, NSString};
use objc2_quartz_core::{CALayer, CATransaction};

use crate::macos::selection;
use rsnap_capture_core::Rgb;

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
	fn CTLineCreateWithAttributedString(text: &NSAttributedString) -> *mut CFType;
	fn CTLineGetBoundsWithOptions(line: &CFType, options: u64) -> NSRect;
	fn CTFontManagerRegisterGraphicsFont(font: &CGFont, error: *mut *const CFType) -> bool;
	fn CTLineDraw(line: &CFType, context: &CGContext);
}

objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name="RsnapChromeForeground"]
	#[ivars=ForegroundState]
	pub(super) struct Foreground;
	impl Foreground{
		#[unsafe(method(hitTest:))]
		fn hit(&self,_:NSPoint)->*mut NSView{ptr::null_mut()}
		#[unsafe(method(wantsUpdateLayer))]
		fn wants_updates(&self) -> bool { true }
		#[unsafe(method(updateLayer))]
		fn draw_current(&self) { self.redraw(); }
		#[unsafe(method(viewDidChangeBackingProperties))]
		fn backing_changed(&self){
			let _: () = unsafe { objc2::msg_send![super(self), viewDidChangeBackingProperties] };
			self.setNeedsDisplay(true);
		}
	}
);

#[derive(PartialEq)]
pub(super) enum Content {
	Hud { position: (i32, i32), rgb: Option<Rgb>, hint: bool },
	Toolbar { items: Vec<(&'static str, bool, bool)>, above: bool },
}

#[derive(PartialEq)]
pub(super) struct Chrome {
	pub dark: bool,
	pub content: Content,
}
impl Chrome {
	fn draw(&self, bounds: NSRect) {
		match &self.content {
			Content::Hud { position, rgb, hint } => {
				self.draw_hud(bounds, &format!("x={},y={}", position.0, position.1), *rgb, *hint)
			},
			Content::Toolbar { items, above } => self.draw_toolbar(bounds, items, *above),
		}
	}
	fn ink(&self, a: f64) -> Retained<NSColor> {
		NSColor::colorWithCalibratedWhite_alpha(if self.dark { 1. } else { 0. }, a)
	}
	fn label(&self) -> Retained<NSColor> {
		if self.dark {
			NSColor::colorWithSRGBRed_green_blue_alpha(
				235. / 255.,
				235. / 255.,
				245. / 255.,
				235. / 255.,
			)
		} else {
			NSColor::colorWithSRGBRed_green_blue_alpha(
				28. / 255.,
				28. / 255.,
				32. / 255.,
				235. / 255.,
			)
		}
	}
	fn text_style(&self) -> std::rc::Rc<HudTextStyle> {
		thread_local! {
			static STYLES: [std::cell::OnceCell<std::rc::Rc<HudTextStyle>>; 2] = Default::default();
		}

		STYLES.with(|styles| {
			styles[usize::from(self.dark)]
				.get_or_init(|| {
					let font = mono_font();
					let color = self.label();

					std::rc::Rc::new(HudTextStyle {
						label: attrs(&font, &color),
						tab: attrs(&font, &self.ink(0.59)),
					})
				})
				.clone()
		})
	}
	fn draw_hud(&self, bounds: NSRect, position: &str, rgb: Option<Rgb>, hint: bool) {
		let h = bounds.size.height;
		let style = self.text_style();
		draw_label(position, 12., h, &style.label);
		self.draw_sample(hud_swatch_x(bounds, hint), h, rgb, hint);
	}
	fn draw_sample(&self, x: f64, h: f64, rgb: Option<Rgb>, hint: bool) {
		let style = self.text_style();
		let write = |s: &str, x, attributes: &NSDictionary<NSString, AnyObject>| {
			draw_label(s, x, h, attributes)
		};

		rgb.map(|c| {
			NSColor::colorWithSRGBRed_green_blue_alpha(
				c.r as f64 / 255.,
				c.g as f64 / 255.,
				c.b as f64 / 255.,
				1.,
			)
		})
		.unwrap_or_else(|| self.label().colorWithAlphaComponent(0.16))
		.setFill();

		let swatch = NSBezierPath::bezierPathWithRect(selection::rect(x, h * 0.5 - 5., 10., 10.));

		swatch.fill();
		self.ink(0.14).setStroke();
		swatch.setLineWidth(1.);
		swatch.stroke();

		let hex = rgb.map_or_else(|| "#------".to_owned(), |c| c.hex_upper());
		let x = x + 16.;
		let width = write(&hex, x, &style.label);
		let x = x + width + 12.;

		if hint {
			let size = hud_text_size("Tab".len());
			let cap = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
				selection::rect(
					x,
					(h - size.height - 4.) * 0.5,
					size.width + 12.,
					size.height + 4.,
				),
				5.,
				5.,
			);

			self.ink(0.09).setFill();
			cap.fill();
			self.ink(0.11).setStroke();
			cap.setLineWidth(0.6);
			cap.stroke();

			write("Tab", x + 6., &style.tab);
		}
	}
	fn draw_toolbar(&self, bounds: NSRect, items: &[(&str, bool, bool)], above: bool) {
		let w = bounds.size.width;
		let h = bounds.size.height;
		let Some(g) = NSGraphicsContext::currentContext() else { return };
		let cg = g.CGContext();
		let scale = 30. / 34.;
		let pitch = 28. * scale;
		let start = w * 0.5 - (items.len() - 1) as f64 * pitch * 0.5;
		let center_y = if above { 15. } else { h - 15. };

		for (i, &(glyph, selected, enabled)) in items.iter().enumerate() {
			let font = NSFont::fontWithName_size(
				&NSString::from_str(if selected { "Phosphor-Fill" } else { "Phosphor" }),
				18. * scale,
			);
			let Some(font) = font else { continue };
			let opacity = if !enabled {
				if self.dark { 72. } else { 82. }
			} else if selected {
				255.
			} else if self.dark {
				160.
			} else {
				182.
			};
			let parameters = attrs(&font, &self.ink(opacity / 255.));
			let text = unsafe {
				NSAttributedString::initWithString_attributes(
					NSAttributedString::alloc(),
					&NSString::from_str(glyph),
					Some(&parameters),
				)
			};

			// CTLineCreate returns a retained CF object. Core Text owns the glyph run.
			if let Some(ptr) = NonNull::new(unsafe { CTLineCreateWithAttributedString(&text) }) {
				let line = unsafe { CFRetained::from_raw(ptr) };
				let bounds = unsafe { CTLineGetBoundsWithOptions(&line, 0x11) };

				CGContext::set_text_position(
					Some(&cg),
					start + i as f64 * pitch - bounds.origin.x - bounds.size.width * 0.5,
					center_y - bounds.origin.y - bounds.size.height * 0.5,
				);

				unsafe { CTLineDraw(&line, &cg) };
			}
		}
	}
}

#[derive(Default)]
pub(super) struct ForegroundState {
	chrome: RefCell<Option<Chrome>>,
	hud: RefCell<Option<hud::Hud>>,
	content_width: Cell<f64>,
}

struct HudTextStyle {
	label: Retained<NSDictionary<NSString, AnyObject>>,
	tab: Retained<NSDictionary<NSString, AnyObject>>,
}

impl Foreground {
	pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
		let alloc = Self::alloc(mtm).set_ivars(ForegroundState::default());
		let view: Retained<Self> =
			unsafe { objc2::msg_send![super(alloc),initWithFrame:NSRect::ZERO] };

		view.setWantsLayer(true);
		view.setLayerContentsRedrawPolicy(
			objc2_app_kit::NSViewLayerContentsRedrawPolicy::OnSetNeedsDisplay,
		);

		view
	}
	fn redraw(&self) {
		let Some(layer) = self.layer() else { return };
		let state = self.ivars().chrome.borrow();
		let bounds = self.bounds();
		let scale = self.window().map_or(1., |w| w.backingScaleFactor());

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		let chrome = state.as_ref();
		let mut hud = self.ivars().hud.borrow_mut();

		if let Some(chrome @ Chrome { content: Content::Hud { position, rgb, hint }, .. }) = chrome
		{
			let fields = hud.get_or_insert_with(|| {
				unsafe { layer.setContents(None) };

				hud::Hud::new(&layer)
			});
			let mut ink = bounds;

			ink.size.width = self.ivars().content_width.get();

			fields.update(chrome, ink, scale, *position, *rgb, *hint);
		} else {
			hud.take();

			let image = chrome.and_then(|c| bitmap(bounds, scale, || c.draw(bounds)));

			set_image(&layer, image.as_deref(), scale);
		}

		CATransaction::commit();
	}
	pub fn hide(&self) {
		if !self.isHidden() {
			self.setHidden(true);
		}
		if self.ivars().chrome.take().is_some() {
			self.redraw();
		}
	}

	pub fn update(&self, frame: NSRect, content: Chrome) {
		if self.isHidden() {
			self.setHidden(false);
		}

		let old = self.frame();
		let width_changed =
			self.ivars().content_width.replace(frame.size.width) != frame.size.width;
		let mut host = frame;

		// Keep the backing view wide during pointer motion. The two HUD layers
		// still use the exact content width when the coordinate gains or loses a digit.
		if self.ivars().hud.borrow().is_some() && matches!(content.content, Content::Hud { .. }) {
			host.size.width = old.size.width.max(frame.size.width);
		}
		if old.size != host.size {
			self.setFrame(host);
		} else if old.origin != host.origin {
			self.setFrameOrigin(host.origin);
		}

		let changed = self.ivars().chrome.borrow().as_ref() != Some(&content);

		if changed {
			self.ivars().chrome.replace(Some(content));
		}
		if changed || width_changed || old.size != host.size {
			self.setNeedsDisplay(true);
		}
	}

	pub fn sample(&self, rgb: Option<Rgb>) {
		let mut chrome = self.ivars().chrome.borrow_mut();

		if let Some(Chrome { content: Content::Hud { rgb: current, .. }, .. }) = &mut *chrome
			&& *current != rgb
		{
			*current = rgb;

			drop(chrome);

			self.setNeedsDisplay(true);
		}
	}
	#[cfg(feature = "hud-bench")]
	pub fn rendered_sample(&self) -> Option<Rgb> {
		self.ivars().hud.borrow().as_ref()?.rendered_sample()
	}
	#[cfg(feature = "hud-bench")]
	pub fn displayed_sample(&self) -> Option<Rgb> {
		match self.ivars().chrome.borrow().as_ref()?.content {
			Content::Hud { rgb, .. } => rgb,
			_ => None,
		}
	}
}

pub fn register_fonts() -> Result<()> {
	for bytes in [
		include_bytes!("../../../../assets/toolbar/Phosphor.ttf").as_slice(),
		include_bytes!("../../../../assets/toolbar/Phosphor-Fill.ttf").as_slice(),
	] {
		let data = CFData::from_bytes(bytes);
		let font = CGDataProvider::with_cf_data(Some(&data))
			.and_then(|p| CGFont::with_data_provider(&p))
			.ok_or_else(|| eyre::eyre!("Cannot load toolbar font"))?;

		if !unsafe { CTFontManagerRegisterGraphicsFont(&font, ptr::null_mut()) } {
			return Err(eyre::eyre!("Cannot register toolbar font"));
		}
	}

	Ok(())
}

pub(super) fn mono_font() -> Retained<NSFont> {
	thread_local! {
		static FONT: Retained<NSFont> = {
			let font: Option<Retained<NSFont>> = unsafe {
				objc2::msg_send![NSFont::class(),monospacedSystemFontOfSize:13.0_f64,weight:0.23_f64]
			};

			font.or_else(|| NSFont::fontWithName_size(&NSString::from_str("Menlo-Regular"), 13.))
				.unwrap_or_else(|| NSFont::systemFontOfSize_weight(13., 0.23))
		};
	}

	FONT.with(Clone::clone)
}

pub(super) fn stable_hud_size(band: &Cell<Option<usize>>, length: usize, hint: bool) -> (f32, f32) {
	// Adjacent label lengths share one glass frame. The gap before the swatch
	// absorbs half a glyph in either direction when a coordinate gains a digit.
	let lower = band.get().unwrap_or(length).clamp(length.saturating_sub(1), length);

	band.set(Some(lower));

	let (width, height) = hud_size(lower, hint);

	(width + hud_text_size(1).width as f32 * 0.5, height)
}

fn hud_swatch_x(bounds: NSRect, hint: bool) -> f64 {
	24. + bounds.size.width - f64::from(hud_size(0, hint).0)
}

fn hud_size(position_length: usize, hint: bool) -> (f32, f32) {
	let chars = position_length + "#FFFFFF".len() + if hint { "Tab".len() } else { 0 };
	let text = hud_text_size(chars);
	let width = 24. + 12. + 10. + 6. + text.width + if hint { 24. } else { 0. };
	let height = 16. + if hint { text.height + 4. } else { text.height.ceil() };

	(width as f32, height as f32)
}

fn hud_text_size(ascii_length: usize) -> objc2_foundation::NSSize {
	thread_local! {
		static CELL: objc2_foundation::NSSize = unsafe {
			NSString::from_str("0").sizeWithAttributes(Some(&attrs(&mono_font(), &NSColor::whiteColor())))
		};
	}

	CELL.with(|cell| objc2_foundation::NSSize::new(ascii_length as f64 * cell.width, cell.height))
}

fn bitmap(bounds: NSRect, scale: f64, draw: impl FnOnce()) -> Option<CFRetained<CGImage>> {
	thread_local! {
		static SPACE: Option<CFRetained<CGColorSpace>> = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
	}

	let context = SPACE.with(|space| unsafe {
		CGBitmapContextCreate(
			ptr::null_mut(),
			(bounds.size.width * scale).ceil() as usize,
			(bounds.size.height * scale).ceil() as usize,
			8,
			0,
			space.as_deref(),
			CGImageAlphaInfo::PremultipliedLast.0,
		)
	})?;

	CGContext::scale_ctm(Some(&context), scale, scale);
	NSGraphicsContext::saveGraphicsState_class();
	NSGraphicsContext::setCurrentContext(Some(
		&NSGraphicsContext::graphicsContextWithCGContext_flipped(&context, false),
	));

	draw();

	NSGraphicsContext::restoreGraphicsState_class();

	CGBitmapContextCreateImage(Some(&context))
}

fn set_image(layer: &CALayer, image: Option<&CGImage>, scale: f64) {
	layer.setContentsScale(scale);

	unsafe {
		layer.setContents(image.map(|im| {
			let cf: &CFType = im.as_ref();

			cf.as_ref()
		}))
	};
}

fn draw_label(s: &str, x: f64, h: f64, attrs: &NSDictionary<NSString, AnyObject>) -> f64 {
	let t = NSString::from_str(s);
	let size = hud_text_size(s.len());

	unsafe { t.drawAtPoint_withAttributes(NSPoint::new(x, (h - size.height) * 0.5), Some(attrs)) };

	size.width
}

fn attrs(font: &NSFont, color: &NSColor) -> Retained<NSDictionary<NSString, AnyObject>> {
	unsafe {
		NSDictionary::from_slices(
			&[NSFontAttributeName, NSForegroundColorAttributeName],
			&[font as &AnyObject, color as &AnyObject],
		)
	}
}
