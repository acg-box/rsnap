//! AppKit supplies SF Symbols and the system text field and color picker.
use std::{cell::RefCell, collections::HashMap, ptr, rc::Rc};

use async_channel::Sender;
use image::{ImageFormat, RgbaImage, imageops};
use nsh_core::{
	ResizeMode,
	element::{self, ImageSrc},
	prelude::{self, Interactive as _, ParentElement as _, Styled as _, View, view},
};
use nsh_platform_macos::{AppView, FocusDirection, NativeComponent};
use objc2::{
	DefinedClass as _, MainThreadOnly,
	rc::Retained,
	runtime::{NSObject, ProtocolObject},
};
use objc2_app_kit::{
	NSColor, NSColorSpace, NSColorWell, NSColorWellStyle, NSControlTextEditingDelegate, NSEvent,
	NSFont, NSImage, NSImageNameFolder, NSImageSymbolConfiguration, NSTextField,
	NSTextFieldDelegate, NSView,
};
use objc2_foundation::{NSNotification, NSObjectProtocol, NSRect, NSString, NSUserDefaults};
use serde_json::Value;

use crate::macos::{
	capture, host, material, selection,
	settings::{
		Change,
		dashboard::{BODY, CONTROL_HEIGHT},
	},
};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind=MainThreadOnly]
	#[name = "RsnapSettingsActions"]
	#[ivars = Sender<Change>]
	struct Actions;
	unsafe impl NSObjectProtocol for Actions {}
	unsafe impl NSTextFieldDelegate for Actions {}
	unsafe impl NSControlTextEditingDelegate for Actions {
		#[unsafe(method(controlTextDidChange:))]
		fn prefix_changed(&self, notification: &NSNotification) {
			if let Some(field) =
				notification.object().and_then(|obj| obj.downcast::<NSTextField>().ok())
			{
				super::set("outputFilenamePrefix", &field.stringValue().to_string());
				let _ = self.ivars().try_send(Change::Refresh);
			}
		}
	}
	impl Actions {
		#[unsafe(method(rsnapTint:))]
		fn tint(&self, well: &NSColorWell) {
			let Some(color) = well.color().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
			else {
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
			let _ = self.ivars().try_send(Change::Refresh);
		}
	}
);

// Give the native well a 22 pt click target with an inset 18 pt color sample.
objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name = "RsnapTintSwatch"]
	#[ivars = Retained<NSColorWell>]
	struct TintSwatch;
	impl TintSwatch {
		#[unsafe(method(acceptsFirstMouse:))]
		fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool {
			true
		}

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

#[derive(Default)]
pub(super) struct Icons(RefCell<HashMap<(&'static str, u32), ImageSrc>>);
impl Icons {
	pub fn icon(&self, name: &'static str, tint: u32, side: f32) -> View {
		let mut cache = self.0.borrow_mut();
		let slot = view()
			.w(prelude::px(side))
			.h(prelude::px(side))
			.flex_none()
			.items_center()
			.justify_center();

		if let Some(source) = cache.get(&(name, tint)) {
			return slot
				.child(prelude::image(source.clone()).object_fit(ResizeMode::Contain).size_full());
		}

		let bitmap = match name {
			"Finder folder" => NSImage::imageNamed(unsafe { NSImageNameFolder })
				.and_then(|image| icon_bitmap(&image)),
			"Rsnap" => app_icon(),
			_ => symbol(name, tint),
		};

		if let Some(bitmap) = bitmap {
			let source = ImageSrc::rgba(bitmap.width(), bitmap.height(), bitmap.into_raw());

			cache.insert((name, tint), source.clone());

			return slot.child(prelude::image(source).object_fit(ResizeMode::Contain).size_full());
		}

		slot
	}
}

struct Prefix {
	text: Retained<NSTextField>,
	_actions: Retained<Actions>,
}
impl Prefix {
	fn new(tx: Sender<Change>) -> Self {
		let mtm = host::main_thread();
		let actions = Actions::new(tx);
		let text = NSTextField::initWithFrame(NSTextField::alloc(mtm), NSRect::ZERO);

		unsafe {
			let _: () = objc2::msg_send![&*text, setAccessibilityLabel: &*NSString::from_str(t!("Filename prefix"))];
		}

		text.setBezeled(true);
		text.setDrawsBackground(true);
		text.setFont(Some(&NSFont::systemFontOfSize(BODY.into())));
		text.setStringValue(&NSString::from_str(&super::stored("outputFilenamePrefix", "Rsnap")));
		unsafe { text.setDelegate(Some(ProtocolObject::from_ref(&*actions))) };

		Self { text, _actions: actions }
	}
}

impl NativeComponent for Prefix {
	fn view(&self) -> Retained<NSView> {
		self.text.clone().into_super().into_super()
	}

	fn set_prop(&mut self, name: &str, value: Option<&Value>) {
		if name == "value"
			&& let Some(value) = value.and_then(Value::as_str)
			&& self.text.stringValue().to_string() != value
		{
			self.text.setStringValue(&NSString::from_str(value));
		}
	}

	fn focus(&mut self, _: FocusDirection) -> bool {
		self.text.window().is_some_and(|w| w.makeFirstResponder(Some(&self.text)))
	}
}

struct Tint {
	swatch: Retained<TintSwatch>,
	_actions: Retained<Actions>,
}
impl Tint {
	fn new(tx: Sender<Change>) -> Self {
		let mtm = host::main_thread();
		let actions = Actions::new(tx);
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
			let _: () = objc2::msg_send![&**well, setAccessibilityLabel: &*NSString::from_str(t!("Tint color"))];

			well.setTarget(Some(&actions));
			well.setAction(Some(objc2::sel!(rsnapTint:)));
		}

		swatch.addSubview(well);

		Self { swatch, _actions: actions }
	}
}

impl NativeComponent for Tint {
	fn view(&self) -> Retained<NSView> {
		self.swatch.clone().into_super()
	}

	fn set_prop(&mut self, name: &str, value: Option<&Value>) {
		let well = self.swatch.ivars();

		if name == "enabled" {
			well.setEnabled(value.and_then(Value::as_bool).unwrap_or(false));
		}
		if name == "revision" {
			let color = material::tint_swatch_color().unwrap_or_else(NSColor::clearColor);

			if well.color() != color {
				well.setColor(&color);
			}
		}
	}

	fn focus(&mut self, _: FocusDirection) -> bool {
		self.swatch.window().is_some_and(|w| w.makeFirstResponder(Some(self.swatch.ivars())))
	}
}

impl Actions {
	fn new(tx: Sender<Change>) -> Retained<Self> {
		unsafe { objc2::msg_send![super(Self::alloc(host::main_thread()).set_ivars(tx)), init] }
	}
}

pub(super) fn register(app: &AppView, tx: Sender<Change>) {
	let prefix = tx.clone();

	app.register_component("RsnapPrefix", Rc::new(move |_| Box::new(Prefix::new(prefix.clone()))));
	app.register_component("RsnapTint", Rc::new(move |_| Box::new(Tint::new(tx.clone()))));
}

pub(super) fn prefix_field(width: f32) -> View {
	let value = super::stored("outputFilenamePrefix", "Rsnap");

	view().flex_none().w(prelude::px(width)).h(prelude::px(CONTROL_HEIGHT)).child(
		element::native("RsnapPrefix")
			.focusable(true)
			.size_full()
			.prop("value", Value::String(value)),
	)
}

pub(super) fn tint_field(enabled: bool, revision: u64) -> View {
	view().flex_none().w(prelude::px(CONTROL_HEIGHT)).h(prelude::px(CONTROL_HEIGHT)).child(
		element::native("RsnapTint")
			.focusable(enabled)
			.size_full()
			.prop("enabled", Value::Bool(enabled))
			.prop("revision", Value::from(revision)),
	)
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
