//! Small preset samples with the same background renderer as exported screenshots.
use std::{cell::RefCell, collections::HashMap};

use image::{Rgba, RgbaImage};
use nsh_core::{
	TransformKind,
	element::ImageSrc,
	prelude::{
		self, AnimatedValue, Element as _, FluentBuilder as _, ParentElement as _, Styled as _,
		View,
	},
};

use crate::macos::{
	frame_effect::{FrameEffect, FramePreferences},
	host::Host,
	overlay::chrome,
	settings::{Pane, Settings, dashboard, widgets::Choices},
};
use rsnap_capture_core::{CaptureFrameBackgroundKind, CaptureFrameRenderImageRef};

pub(super) const FRAMES: Choices = &[
	("none", || t!("None")),
	("system_wallpaper", || t!("Wallpaper")),
	("aurora", || t!("Aurora")),
	("graphite", || t!("Graphite")),
	("linen", || t!("Linen")),
];

// A wallpaper can be hundreds of megabytes. Only request its cached export
// thumbnail when this preset is selected. Other tiles are always ready.
#[derive(Clone, Default, PartialEq)]
pub(super) enum Wallpaper {
	#[default]
	Idle,
	Loading,
	Ready(ImageSrc),
}
impl Wallpaper {
	pub fn load_if_selected(&mut self, host: &Host<Settings>) {
		if !matches!(self, Self::Idle)
			|| FramePreferences::read().background
				!= Some(CaptureFrameBackgroundKind::SystemWallpaper)
		{
			return;
		}

		*self = Self::Loading;

		let path = FrameEffect::wallpaper_path(&host.window);

		host.run(async move |listener| {
			let image = smol::unblock(move || {
				let wallpaper = path.as_deref().and_then(FrameEffect::wallpaper_thumbnail);

				background(
					"system_wallpaper",
					wallpaper.as_ref().map(CaptureFrameRenderImageRef::from_export),
				)
			})
			.await;
			let _ = listener.call(|settings, host| {
				settings.state.wallpaper = Self::Ready(image);

				if settings.state.section == Pane::Output {
					host.changed();
				}
			});
		})
		.detach();
	}
}

#[derive(Default)]
pub(super) struct Swatches(RefCell<HashMap<&'static str, ImageSrc>>);
impl Swatches {
	pub fn tile(
		&self,
		key: &'static str,
		dark: bool,
		wallpaper: &Wallpaper,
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
			.when(!prelude::reduce_motion(), |tile| {
				tile.bind_transform(
					TransformKind::Scale,
					&pointer.interpolate(&[0., 0.46, 1.], &[1., 1.025, 0.98]),
				)
			})
			.h(prelude::px(34.))
			.rounded(radius)
			.bg(prelude::rgb(if dark { 0x383a40 } else { 0xeceef0 }));

		if key != "none" {
			let source = if key == "system_wallpaper"
				&& let Wallpaper::Ready(image) = wallpaper
			{
				image.clone()
			} else {
				self.0.borrow_mut().entry(key).or_insert_with(|| placeholder(key)).clone()
			};

			tile = tile.child(prelude::image(source).size_full().rounded(radius));
		}

		tile.child(miniature(key == "none", dark))
			.child(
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

fn miniature(bare: bool, dark: bool) -> View {
	let (x, y, w, h, radius) = if bare { (0., 0., 78., 34., 6.) } else { (12., 6., 54., 22., 3.) };
	let ink = |alpha| dashboard::ink_for_theme(dark, alpha);

	chrome::frame((x, y, w, h))
		.rounded(prelude::px(radius))
		.bg(prelude::rgb(if dark { 0x383b42 } else { 0xffffff }))
		.when(!bare, |window| window.shadow_sm())
		.child(
			chrome::frame((0., 0., w, h))
				.rounded(prelude::px(radius))
				.overflow_hidden()
				.child(chrome::frame((0., 0., w, 7.)).bg(ink(16)))
				.children([0xff655a, 0xffbb38, 0x38c655].into_iter().enumerate().map(
					|(i, color)| {
						chrome::frame((4. + i as f32 * 4., 2.5, 2., 2.))
							.rounded_full()
							.bg(prelude::rgb(color))
					},
				))
				.child(chrome::frame((0., 7., w * 0.25, h - 7.)).bg(ink(20)))
				.children([0.48, 0.33].into_iter().enumerate().map(|(i, width)| {
					chrome::frame((
						w * 0.25 + 4.,
						7. + (h - 7.) * (i + 1) as f32 / 3. - 1.,
						w * width,
						2.,
					))
					.rounded_full()
					.bg(ink(40))
				})),
		)
}

fn placeholder(key: &str) -> ImageSrc {
	if key == "system_wallpaper" {
		let image = RgbaImage::from_fn(156, 68, |x, y| {
			if y + x / 3 < 51 {
				Rgba([123, 173, 187, 255])
			} else if y + x / 3 < 77 {
				Rgba([64, 124, 145, 255])
			} else {
				Rgba([43, 78, 105, 255])
			}
		});

		return ImageSrc::rgba(156, 68, image.into_raw());
	}

	background(key, None)
}

fn background(key: &str, wallpaper: Option<CaptureFrameRenderImageRef<'_>>) -> ImageSrc {
	let kind = FrameEffect::background(Some(key));
	let render =
		|source| rsnap_capture_core::render_capture_frame_background(156, 68, kind, source);
	let tile = render(wallpaper)
		.or_else(|_| render(None))
		.expect("a fixed-size gradient has valid dimensions");

	ImageSrc::rgba(tile.width(), tile.height(), tile.into_image().into_raw())
}
