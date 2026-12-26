//! A non-interactive sample of the actual color readout. No screen capture is needed.
use std::rc::Rc;

use nsh_core::{
	GlassEffect, MacOsBackdrop, element,
	prelude::{
		self, Accessible as _, FluentBuilder as _, Interactive as _, ParentElement as _,
		Styled as _, View,
	},
};
use nsh_platform_macos::{AppView, NativeComponent};
use objc2::rc::Retained;
use objc2_app_kit::NSView;
use serde_json::Value;

use crate::macos::{
	foreground::{self, Chrome, Content, Foreground},
	host,
	material::{self, ClassicStyle, OverlayStyle},
	overlay::chrome,
	selection,
};
use rsnap_capture_core::Rgb;

const POSITION: (i32, i32) = (640, 360);

struct Sample(Retained<Foreground>);
impl NativeComponent for Sample {
	fn view(&self) -> Retained<NSView> {
		self.0.clone().into_super()
	}

	fn set_prop(&mut self, name: &str, value: Option<&Value>) {
		if name != "dark" {
			return;
		}

		let dark = value.and_then(Value::as_bool).unwrap_or_default();
		let hint = material::flag("showAltHintKeycap", true);
		let (w, h) = hud_size(hint);
		let rgb = Some(Rgb::new(78, 146, 203));
		let content = Content::Hud { position: POSITION, rgb, hint };

		self.0.update(selection::rect(0., 0., w.into(), h.into()), Chrome { dark, content });
	}
}

pub(super) fn register(app: &AppView) {
	app.register_component(
		"RsnapHudSample",
		Rc::new(|_| Box::new(Sample(Foreground::new(host::main_thread())))),
	);
}

pub(super) fn overlay(dark: bool) -> View {
	let style = OverlayStyle::read();
	let (w, h) = hud_size(material::flag("showAltHintKeycap", true));
	let bounds = (0., 0., w, h);
	let glass = chrome::frame(bounds)
		.rounded(prelude::px(18.))
		.when(style.liquid, |panel| {
			let effect = if style.clear { GlassEffect::Clear } else { GlassEffect::Regular };

			panel.glass_effect(effect).when_some(style.liquid_tint_alpha(), |panel, alpha| {
				panel.glass_tint_color(style.tint.alpha(alpha as f32))
			})
		})
		.when_some(style.classic, |panel, classic| {
			panel
				.macos_backdrop(Some(MacOsBackdrop::default()))
				.when(classic == ClassicStyle::Soft, |panel| panel.opacity(0.7))
		});
	let hud = prelude::view()
		.relative()
		.w(prelude::px(w))
		.h(prelude::px(h))
		.child(glass)
		.child(chrome::surface(bounds, chrome::surface_style(Some(&style), dark)))
		.child(element::native("RsnapHudSample").size_full().prop("dark", Value::Bool(dark)));

	backdrop(dark).child(hud)
}

fn hud_size(hint: bool) -> (f32, f32) {
	foreground::reserved_hud_size("x=640,y=360".len(), hint)
}

fn backdrop(dark: bool) -> View {
	// Several edges pass behind the readout to make the different blurs visible.
	let [sky, light, mist, water, deep] = if dark {
		[0x203758, 0x6195ad, 0x43668a, 0x264465, 0x101e38]
	} else {
		[0x87abc8, 0xe9f4fb, 0xb6d7e1, 0x87aacb, 0x4e79a3]
	};
	let curve = |bounds, slope, top, bottom| {
		chrome::frame(bounds)
			.rotate(prelude::deg(slope))
			.rounded(prelude::px(110.))
			.bg_linear_to_b()
			.gradient_from(prelude::rgb(top))
			.gradient_to(prelude::rgb(bottom))
	};

	prelude::view()
		.relative()
		.w_full()
		.h(prelude::px(88.))
		.overflow_hidden()
		.rounded(prelude::px(9.))
		.items_center()
		.justify_center()
		.accessibility_elements_hidden(true)
		.bg_linear_to_r()
		.gradient_from(prelude::rgb(sky))
		.gradient_via(prelude::rgb(light))
		.gradient_to(prelude::rgb(mist))
		.child(curve((-158., 32., 610., 220.), 13., mist, deep))
		.child(curve((84., 7., 550., 220.), -18., light, water))
		.child(curve((128., 30., 520., 220.), -21., water, deep))
		.child(curve((-150., 61., 530., 220.), 10., sky, water))
}
