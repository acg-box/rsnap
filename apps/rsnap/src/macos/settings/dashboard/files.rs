//! File export preferences and their on-screen examples.
use std::{env, path::Path};

use nsh_core::prelude::{
	self, AccessibilityState, Accessible as _, FluentBuilder as _, FontWeight, Interactive as _,
	IntoElement as _, ParentElement as _, Styled as _, View,
};

use crate::macos::{
	export::ScreenshotFormat,
	frame_effect::{ALL_SCREENSHOTS, FrameEffect, FramePreferences},
	platform,
	settings::{
		self, Change, FORMAT_KEY, PNG_COMPRESSION_KEY, controls,
		dashboard::{self, BODY, CAPTION, Choices, Dashboard, ROW_INSET},
		segments::Label,
		swatches::FRAMES,
	},
};
use rsnap_capture_core::PngCompression;

const NAMING: Choices =
	&[("timestamp", || t!("Date & time")), ("sequence", || t!("Sequence number"))];

impl Dashboard {
	pub(super) fn output(&self) -> View {
		dashboard::groups()
			.gap(prelude::px(10.))
			.child(
				self.surface()
					.child(self.destination())
					.child(self.divider())
					.child(self.filename_editor())
					.child(self.divider())
					.child(self.format())
					.when(settings::screenshot_format() == ScreenshotFormat::Sdr, |panel| {
						panel.child(self.divider()).child(self.compression())
					}),
			)
			.child(self.frame_settings())
	}

	fn destination(&self) -> View {
		let folder = platform::output_directory().ok();
		let name = folder
			.as_deref()
			.map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned())
			.unwrap_or_else(|| t!("Choose a folder").into());
		let parent = folder.as_deref().and_then(Path::parent).and_then(|p| {
			let home = env::var_os("HOME");

			match home.as_deref().and_then(|home| p.strip_prefix(home).ok()) {
				Some(rel) if rel.as_os_str().is_empty() => None,
				Some(rel) => Some(format!("~/{}", rel.display())),
				None => Some(p.display().to_string()),
			}
		});
		let path = dashboard::line()
			.w_full()
			.overflow_hidden()
			.gap(prelude::px(7.))
			.child(
				dashboard::text(name, BODY, FontWeight::MEDIUM)
					.min_w(prelude::px(0.))
					.flex_shrink(1.)
					.truncate(),
			)
			.when_some(parent, |row, parent| {
				row.child(
					dashboard::text(parent, CAPTION, FontWeight::NORMAL)
						.min_w(prelude::px(0.))
						.flex_shrink(1.)
						.truncate()
						.text_color(self.dim()),
				)
			});
		let change = self.button("folder", t!("Change…"), Change::Directory);

		dashboard::line()
			.px(prelude::px(ROW_INSET))
			.h(prelude::px(44.))
			.gap(prelude::px(10.))
			.child(self.icons.icon("Finder folder", 0, 28.))
			.child(
				dashboard::stack()
					.flex_1()
					.min_w(prelude::px(0.))
					.gap(prelude::px(1.))
					.child(
						dashboard::text(t!("Save screenshots to"), CAPTION, FontWeight::MEDIUM)
							.text_color(self.dim()),
					)
					.child(path),
			)
			.child(change)
	}

	fn filename_editor(&self) -> View {
		let naming = settings::stored("outputNaming", "timestamp");
		let name = platform::image_name(
			settings::screenshot_format(),
			&platform::filename_stem(),
			naming == "sequence",
			&self.state.example_timestamp,
			1,
		);
		let append =
			self.choice_control("outputNaming", t!("Append to filename"), NAMING, &naming, true);

		dashboard::stack()
			.child(
				self.row(
					t!("Filename prefix"),
					"",
					controls::prefix_field(self.column as f32).into_element(),
				)
				.px(prelude::px(ROW_INSET)),
			)
			.child(self.divider())
			.child(
				dashboard::line()
					.w_full()
					.px(prelude::px(ROW_INSET))
					.min_h(prelude::px(43.))
					.gap(prelude::px(12.))
					.child(
						dashboard::stack()
							.min_w(prelude::px(0.))
							.flex_1()
							.gap(prelude::px(2.))
							.child(dashboard::text(
								t!("Append to filename"),
								BODY,
								FontWeight::NORMAL,
							))
							.child(
								dashboard::text(name, CAPTION, FontWeight::NORMAL)
									.w_full()
									.truncate()
									.text_color(self.dim()),
							),
					)
					.child(append),
			)
	}

	fn format(&self) -> View {
		let available = ScreenshotFormat::hdr_available();
		let choice = self.choice_control(
			FORMAT_KEY,
			t!("Screenshot format"),
			&[("png", || "SDR (PNG)"), ("heic", || "HDR (HEIC)")],
			settings::screenshot_format().extension(),
			available,
		);

		if available {
			return self
				.row(t!("Screenshot format"), t!("HDR preserves bright highlights."), choice)
				.gap(prelude::px(6.))
				.px(prelude::px(ROW_INSET));
		}

		// Give the longer hardware requirement the full row in every language.
		dashboard::stack()
			.min_h(prelude::px(43.))
			.justify_center()
			.px(prelude::px(ROW_INSET))
			.child(
				dashboard::line()
					.justify_between()
					.child(dashboard::text(t!("Screenshot format"), BODY, FontWeight::NORMAL))
					.child(choice),
			)
			.child(
				dashboard::text(
					t!("HDR requires Apple silicon and macOS 15 or later."),
					CAPTION,
					FontWeight::NORMAL,
				)
				.text_color(self.dim()),
			)
	}

	fn compression(&self) -> View {
		const OPTIONS: Choices = &[
			(PngCompression::Original.as_str(), || t!("Original")),
			(PngCompression::Fast.as_str(), || t!("Fast")),
			(PngCompression::Compact.as_str(), || t!("Compact")),
		];

		let control = self.choice_control(
			PNG_COMPRESSION_KEY,
			t!("PNG compression"),
			OPTIONS,
			settings::png_compression().as_str(),
			true,
		);

		self.row(t!("PNG compression"), t!("All three options preserve every pixel."), control)
			.px(prelude::px(ROW_INSET))
	}

	fn frame_settings(&self) -> View {
		let frame = FramePreferences::read();
		let selected = frame.background;
		let enabled = selected.is_some();
		let tray = dashboard::line().w_full().gap(prelude::px(6.)).children(FRAMES.iter().map(
			|&(key, name)| {
				let active =
					selected == (key != "none").then(|| FrameEffect::background(Some(key)));
				let highlight = self.motion.selection(key, f32::from(active));

				self.interaction(key, dashboard::stack())
					.min_w(prelude::px(0.))
					.flex_1()
					.items_center()
					.justify_center()
					.py(prelude::px(3.))
					.gap(prelude::px(4.))
					.rounded(prelude::px(7.))
					.child(self.swatches.tile(
						key,
						self.dark,
						&self.state.wallpaper,
						highlight,
						self.motion.hover(key),
					))
					.child(
						dashboard::text(
							name(),
							BODY,
							if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
						)
						.when(!active, |t| t.text_color(self.dim())),
					)
					.focusable(true)
					.focus_visible(|s| s.bg(prelude::rgba(dashboard::accent(30))))
					.accessibility_state(AccessibilityState {
						selected: active,
						..Default::default()
					})
					.label(name())
					.on_press(self.send(Change::Frame(key)))
			},
		));

		const SCOPES: Choices = &[
			(ALL_SCREENSHOTS, || t!("All screenshots")),
			("window", || t!("Windows")),
			("drag_region", || t!("Areas")),
			("all", || t!("Areas & windows")),
			("scroll_capture", || t!("Scroll")),
		];

		let choices = if frame.scope == "scroll_capture" { SCOPES } else { &SCOPES[..4] };
		let scope = self.choice_control(
			"captureFrameApplicability",
			t!("Apply frame to"),
			choices,
			&frame.scope,
			enabled,
		);
		let scope_row =
			self.row(t!("Apply to"), "", scope).when(!enabled, |row| row.text_color(self.dim()));

		self.section_block(
			t!("Screenshot frame"),
			self.surface()
				.child(tray.px(prelude::px(9.)).pt(prelude::px(7.)).pb(prelude::px(5.)))
				.child(self.divider())
				.child(scope_row.px(prelude::px(ROW_INSET))),
		)
	}

	pub(in crate::macos::settings) fn set_frame(key: &str) {
		// Keep the current scope when the user first chooses or disables a preset.
		if platform::preference("captureFrameApplicability").is_none() {
			settings::set("captureFrameApplicability", &FramePreferences::read().scope);
		}
		if key != "none" {
			settings::set("captureFrameBackground", key);
		}

		super::bool_pref("captureFrameEffectEnabled", key != "none");
	}
}

pub(super) fn column_width() -> f64 {
	Label::measure(NAMING).iter().map(Label::segment_width).sum::<f64>().max(184.)
}
