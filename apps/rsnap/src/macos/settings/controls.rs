//! AppKit supplies SF Symbols and the system text field and color picker.
use std::ptr;
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use async_channel::Sender;
use gpui::ObjectFit;
use gpui::Window;
use gpui::{Div, ParentElement as _, RenderImage, Styled as _, StyledImage as _};
use image::Frame;
use image::ImageFormat;
use image::RgbaImage;
use image::imageops;
use objc2::DefinedClass as _;
use objc2::{
	MainThreadMarker, MainThreadOnly,
	rc::Retained,
	runtime::{NSObject, ProtocolObject},
};
use objc2_app_kit::NSFont;
use objc2_app_kit::NSImageNameFolder;
use objc2_app_kit::{
	NSColor, NSColorSpace, NSColorWell, NSColorWellStyle, NSControlTextEditingDelegate, NSEvent,
	NSImage, NSImageSymbolConfiguration, NSTextField, NSTextFieldDelegate, NSView,
};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSRect, NSString, NSUserDefaults};

use crate::macos::settings::dashboard::{BODY, CONTROL_HEIGHT};
use crate::macos::settings::widgets::{self, Change};
use crate::macos::{capture, platform, selection};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind=MainThreadOnly]
	#[name="RsnapSettingsActions"]
	#[ivars=Sender<widgets::Change>]
	struct Actions;
	unsafe impl NSObjectProtocol for Actions {}
	unsafe impl NSTextFieldDelegate for Actions {}
	unsafe impl NSControlTextEditingDelegate for Actions {
		#[unsafe(method(controlTextDidChange:))]
		fn prefix_changed(&self, notification: &NSNotification) {
			if let Some(field) = notification.object().and_then(|obj| obj.downcast::<NSTextField>().ok()) {
				super::set("outputFilenamePrefix", &field.stringValue().to_string());
				let _ = self.ivars().try_send(widgets::Change::Refresh);
			}
		}
	}
	impl Actions {
		#[unsafe(method(rsnapTint:))]
		fn tint(&self, well: &NSColorWell) {
			let Some(color) = well.color().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()) else {
				return;
			};
			let prefs = NSUserDefaults::standardUserDefaults();
			for (key, value) in [
				("hudTintHue", color.hueComponent()),
				("hudTintSaturation", color.saturationComponent()),
				("hudTintBrightness", color.brightnessComponent()),
			] {
				prefs.setDouble_forKey(value, &NSString::from_str(key));
			}
			let _ = self.ivars().try_send(widgets::Change::Refresh);
		}
	}
);
// Give the native well a 22 pt click target with an inset 18 pt color sample.
objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name="RsnapTintSwatch"]
	#[ivars=Retained<NSColorWell>]
	struct TintSwatch;
	impl TintSwatch {
		#[unsafe(method(acceptsFirstMouse:))]
		fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool { true }
		#[unsafe(method(mouseDown:))]
		fn mouse_down(&self, _: &NSEvent) {}
		#[unsafe(method(mouseUp:))]
		fn mouse_up(&self, event: &NSEvent) {
			let point = self.convertPoint_fromView(event.locationInWindow(), None);
			if self.ivars().isEnabled() && self.mouse_inRect(point, self.bounds()) {
				unsafe { self.ivars().performClick(None) };
			}
		}
	}
);

pub(super) struct Controls {
	tx: Sender<Change>,
	icons: RefCell<HashMap<(&'static str, u32), Arc<RenderImage>>>,
	native: Option<Rc<Native>>,
}
impl Controls {
	pub fn new(tx: Sender<Change>) -> Self {
		Self { tx, icons: Default::default(), native: None }
	}
	pub fn icon(&self, name: &'static str, tint: u32, side: f32) -> Div {
		let mut view =
			gpui::div().size(gpui::px(side)).flex_none().flex().items_center().justify_center();
		let mut cache = self.icons.borrow_mut();

		if let Some(image) = cache.get(&(name, tint)) {
			return view.child(
				gpui::img(image.clone())
					.max_w(gpui::px(side))
					.max_h(gpui::px(side))
					.object_fit(ObjectFit::Contain)
					.size_full(),
			);
		}

		let bitmap = match name {
			"Finder folder" => NSImage::imageNamed(unsafe { NSImageNameFolder })
				.and_then(|image| icon_bitmap(&image)),
			"Rsnap" => app_icon(),
			_ => symbol(name, tint),
		};

		if let Some(mut bitmap) = bitmap {
			for p in bitmap.pixels_mut() {
				p.0.swap(0, 2);
			}

			let image = Arc::new(RenderImage::new([Frame::new(bitmap)]));

			cache.insert((name, tint), image.clone());

			view = view.child(gpui::img(image).object_fit(ObjectFit::Contain).size_full());
		}

		view
	}
	pub fn reset_native(&mut self) {
		self.native = None;
	}
	pub fn attach(&mut self, window: &Window) {
		if self.native.is_some() {
			return;
		}

		let Some(mtm) = MainThreadMarker::new() else { return };
		let Some(view) = platform::native_view(window) else { return };
		let actions: Retained<Actions> = unsafe {
			objc2::msg_send![super(Actions::alloc(mtm).set_ivars(self.tx.clone())), init]
		};
		let text = NSTextField::initWithFrame(NSTextField::alloc(mtm), NSRect::ZERO);

		unsafe {
			let _: () = objc2::msg_send![&*text,setAccessibilityLabel:&*NSString::from_str(t!("Filename prefix"))];
		}

		text.setBezeled(true);
		text.setDrawsBackground(true);
		text.setFont(Some(&NSFont::systemFontOfSize(BODY.into())));
		text.setStringValue(&NSString::from_str(&super::stored("outputFilenamePrefix", "Rsnap")));

		let side = f64::from(CONTROL_HEIGHT);
		let diameter = 18.;
		let inset = (side - diameter) * 0.5;
		let well = NSColorWell::initWithFrame(
			NSColorWell::alloc(mtm),
			selection::rect(inset, inset, diameter, diameter),
		);
		let swatch: Retained<TintSwatch> = unsafe {
			objc2::msg_send![super(TintSwatch::alloc(mtm).set_ivars(well)), initWithFrame: selection::rect(0., 0., side, side)]
		};
		let well = swatch.ivars();

		well.setColorWellStyle(NSColorWellStyle::Minimal);

		unsafe {
			text.setDelegate(Some(ProtocolObject::from_ref(&*actions)));

			let _: () = objc2::msg_send![&**well,setAccessibilityLabel:&*NSString::from_str(t!("Tint color"))];

			well.setTarget(Some(&actions));
			well.setAction(Some(objc2::sel!(rsnapTint:)));
		}

		view.addSubview(&text);
		swatch.addSubview(well);
		view.addSubview(&swatch);
		text.setHidden(true);
		swatch.setHidden(true);

		self.native = Some(Rc::new(Native { text, swatch, _actions: actions }));
	}
	pub fn show(&self, prefix: bool, well: bool) {
		if let Some(n) = &self.native {
			n.text.setHidden(!prefix);
			n.swatch.setHidden(!well);
		}
	}
	pub fn prefix_field(&self, alpha: f32) -> Div {
		let Some(n) = &self.native else { return gpui::div() };

		widgets::place(n.text.clone().into_super().into_super(), 184., CONTROL_HEIGHT, alpha)
	}
	pub fn tint_field(&self, color: Option<Retained<NSColor>>, enabled: bool, alpha: f32) -> Div {
		let Some(n) = &self.native else { return gpui::div() };
		let well = n.swatch.ivars();
		let color = color.unwrap_or_else(NSColor::clearColor);

		well.setEnabled(enabled);

		if well.color() != color {
			well.setColor(&color);
		}

		widgets::place(n.swatch.clone().into_super(), CONTROL_HEIGHT, CONTROL_HEIGHT, alpha)
	}
	pub fn reset_prefix(&self) {
		if let Some(n) = &self.native {
			n.text.setStringValue(&NSString::from_str("Rsnap"));
		}
	}
}

pub(super) struct Native {
	text: Retained<NSTextField>,
	swatch: Retained<TintSwatch>,
	_actions: Retained<Actions>,
}
impl Drop for Native {
	fn drop(&mut self) {
		self.text.removeFromSuperview();
		self.swatch.removeFromSuperview();
	}
}
fn app_icon() -> Option<RgbaImage> {
	const ICON: &[u8] =
		include_bytes!("../../../assets/app-icon/generated/app-icon-default-preview.png");

	image::load_from_memory_with_format(ICON, ImageFormat::Png).ok().map(|image| image.into_rgba8())
}
fn icon_bitmap(icon: &NSImage) -> Option<RgbaImage> {
	let mut bounds = selection::rect(0., 0., 100., 100.);
	let image = unsafe { icon.CGImageForProposedRect_context_hints(&mut bounds, None, None) }?;

	capture::draw_rgba(&image).ok()
}
fn symbol(name: &str, tint: u32) -> Option<RgbaImage> {
	let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
		&NSString::from_str(name),
		None,
	)?;
	let [r, g, b, _] = tint.to_be_bytes();
	let color = NSColor::colorWithSRGBRed_green_blue_alpha(
		r as f64 / 255.,
		g as f64 / 255.,
		b as f64 / 255.,
		1.,
	);
	let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(32., 0.30)
		.configurationByApplyingConfiguration(
			&NSImageSymbolConfiguration::configurationWithHierarchicalColor(&color),
		);
	let image = image.imageWithSymbolConfiguration(&config)?;
	let cg = unsafe { image.CGImageForProposedRect_context_hints(ptr::null_mut(), None, None) }?;
	let bitmap = capture::draw_rgba(&cg).ok()?;
	let (mut left, mut right, mut top, mut bottom) = (bitmap.width(), 0, bitmap.height(), 0);

	for (x, y, pixel) in bitmap.enumerate_pixels() {
		if pixel[3] > 0 {
			left = left.min(x);
			right = right.max(x);
			top = top.min(y);
			bottom = bottom.max(y);
		}
	}

	(right >= left && bottom >= top).then(|| {
		imageops::crop_imm(&bitmap, left, top, right - left + 1, bottom - top + 1).to_image()
	})
}
