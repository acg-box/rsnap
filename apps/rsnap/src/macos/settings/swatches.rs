//! Small preset samples drawn from the same color stops as the export renderer.
use std::{cell::RefCell, collections::HashMap, sync::Arc};

use gpui::{Div, ParentElement as _, RenderImage, Styled as _, prelude::FluentBuilder as _};
use image::{Frame, Rgba, RgbaImage};

use crate::macos::frame_effect::FrameEffect;
use crate::macos::settings::{controls::Controls, dashboard, widgets::Choices};

pub(super) const FRAMES: Choices = &[
	("none", || t!("None")),
	("system_wallpaper", || t!("Wallpaper")),
	("aurora", || t!("Aurora")),
	("graphite", || t!("Graphite")),
	("linen", || t!("Linen")),
];

#[derive(Default)]
pub(super) struct Swatches(RefCell<HashMap<&'static str, Arc<RenderImage>>>);
impl Swatches {
	pub fn tile(
		&self,
		key: &'static str,
		dark: bool,
		controls: &Controls,
		selected: f32,
		pointer: f32,
	) -> Div {
		let radius = gpui::px(6.);
		let mut tile = gpui::div()
			.relative()
			.flex()
			.items_center()
			.justify_center()
			.w(gpui::px(78. + pointer))
			.h(gpui::px(34.))
			.rounded(radius)
			.bg(gpui::rgb(if dark { 0x383a40 } else { 0xeceef0 }));

		if matches!(key, "none" | "system_wallpaper") {
			tile = tile.child(controls.icon(
				if key == "none" { "nosign" } else { "desktopcomputer" },
				if dark { 0xb9bdc5ff } else { 0x656a72ff },
				15.,
			));
		} else {
			let image = self.0.borrow_mut().entry(key).or_insert_with(|| gradient(key)).clone();

			tile = tile.child(gpui::img(image).size_full().rounded(radius));
		}

		tile.child(
			gpui::div()
				.absolute()
				.inset_0()
				.rounded(radius)
				.border_1()
				.border_color(gpui::rgba(if dark { 0xffffff2a } else { 0x0000001a })),
		)
		.when(selected > 0., |tile| {
			tile.child(
				gpui::div()
					.absolute()
					.inset_0()
					.rounded(radius)
					.border(gpui::px(2.))
					.border_color(gpui::rgba(dashboard::accent(255)))
					.opacity(selected),
			)
		})
	}
}

fn gradient(key: &str) -> Arc<RenderImage> {
	let plan =
		rsnap_capture_core::capture_frame_background_plan(FrameEffect::background(Some(key)));
	let image = RgbaImage::from_fn(156, 68, |x, y| {
		let t = (f64::from(x) * 155. + f64::from(y) * 67.) / (155. * 155. + 67. * 67.);
		let i = usize::from(t > plan.locations[1]);
		let blend = (t - plan.locations[i]) / (plan.locations[i + 1] - plan.locations[i]);
		let [a, b] = [plan.colors[i], plan.colors[i + 1]];
		let channel = |a: f64, b: f64| ((a + (b - a) * blend) * 255.).round() as u8;

		Rgba([channel(a.blue, b.blue), channel(a.green, b.green), channel(a.red, b.red), 255])
	});

	Arc::new(RenderImage::new([Frame::new(image)]))
}
