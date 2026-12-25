//! Small preset samples drawn from the same color stops as the export renderer.
use std::{cell::RefCell, collections::HashMap};

use image::{Rgba, RgbaImage};
use nsh_core::{
	TransformKind,
	element::ImageSrc,
	prelude::{self, AnimatedValue, Element as _, ParentElement as _, Styled as _, View},
};

use crate::macos::{
	frame_effect::FrameEffect,
	settings::{controls::Icons, dashboard, widgets::Choices},
};

pub(super) const FRAMES: Choices = &[
	("none", || t!("None")),
	("system_wallpaper", || t!("Wallpaper")),
	("aurora", || t!("Aurora")),
	("graphite", || t!("Graphite")),
	("linen", || t!("Linen")),
];

#[derive(Default)]
pub(super) struct Swatches(RefCell<HashMap<&'static str, ImageSrc>>);
impl Swatches {
	pub fn tile(
		&self,
		key: &'static str,
		dark: bool,
		controls: &Icons,
		selected: AnimatedValue,
		pointer: AnimatedValue,
	) -> View {
		let radius = prelude::px(6.);
		let mut tile = prelude::view()
			.relative()
			.flex()
			.items_center()
			.justify_center()
			.w(prelude::px(78.))
			.bind_transform(
				TransformKind::ScaleX,
				&pointer.interpolate(&[0., 1.], &[1., 79. / 78.]),
			)
			.h(prelude::px(34.))
			.rounded(radius)
			.bg(prelude::rgb(if dark { 0x383a40 } else { 0xeceef0 }));

		if matches!(key, "none" | "system_wallpaper") {
			tile = tile.child(controls.icon(
				if key == "none" { "nosign" } else { "desktopcomputer" },
				if dark { 0xb9bdc5ff } else { 0x656a72ff },
				15.,
			));
		} else {
			let image = self.0.borrow_mut().entry(key).or_insert_with(|| gradient(key)).clone();

			tile = tile.child(prelude::image(image).size_full().rounded(radius));
		}

		tile.child(
			prelude::view()
				.absolute()
				.left(prelude::px(0.))
				.top(prelude::px(0.))
				.size_full()
				.rounded(radius)
				.border_1()
				.border_color(prelude::rgba(if dark { 0xffffff2a } else { 0x0000001a })),
		)
		.child(
			prelude::view()
				.absolute()
				.left(prelude::px(0.))
				.top(prelude::px(0.))
				.size_full()
				.rounded(radius)
				.border(prelude::px(2.))
				.border_color(prelude::rgba(dashboard::accent(255)))
				.bind_opacity(&selected),
		)
	}
}

fn gradient(key: &str) -> ImageSrc {
	let plan =
		rsnap_capture_core::capture_frame_background_plan(FrameEffect::background(Some(key)));
	let image = RgbaImage::from_fn(156, 68, |x, y| {
		let t = (f64::from(x) * 155. + f64::from(y) * 67.) / (155. * 155. + 67. * 67.);
		let i = usize::from(t > plan.locations[1]);
		let blend = (t - plan.locations[i]) / (plan.locations[i + 1] - plan.locations[i]);
		let [a, b] = [plan.colors[i], plan.colors[i + 1]];
		let channel = |a: f64, b: f64| ((a + (b - a) * blend) * 255.).round() as u8;

		Rgba([channel(a.red, b.red), channel(a.green, b.green), channel(a.blue, b.blue), 255])
	});

	ImageSrc::rgba(156, 68, image.into_raw())
}
