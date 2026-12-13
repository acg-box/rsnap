//! File export preferences and their on-screen examples.
use std::{env, path::Path};

use gpui::{
	Context, Div, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
	ParentElement as _, StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _,
};

use crate::macos::export::ScreenshotFormat;
use crate::macos::frame_effect::{ALL_SCREENSHOTS, FrameEffect, FramePreferences};
use crate::macos::platform;
use crate::macos::settings::dashboard::Choices;
use crate::macos::settings::dashboard::{self, BODY, CAPTION, ROW_INSET, Settings};
use crate::macos::settings::{self, motion::Track, swatches::FRAMES};
use crate::macos::settings::{FORMAT_KEY, PNG_COMPRESSION_KEY};
use rsnap_capture_core::PngCompression;

impl Settings {
	pub(super) fn output(&self, cx: &Context<Self>) -> Div {
		dashboard::groups()
			.gap(gpui::px(10.))
			.child(
				self.surface()
					.child(self.destination(cx))
					.child(self.divider())
					.child(self.filename_editor())
					.child(self.divider())
					.child(self.format())
					.when(settings::screenshot_format() == ScreenshotFormat::Sdr, |panel| {
						panel.child(self.divider()).child(self.compression())
					}),
			)
			.child(self.frame_settings(cx))
	}
	fn destination(&self, cx: &Context<Self>) -> Div {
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
			.min_w_0()
			.gap(gpui::px(7.))
			.child(dashboard::text(name, BODY, FontWeight::MEDIUM).min_w_0().truncate())
			.when_some(parent, |row, parent| {
				row.child(
					dashboard::text(parent, CAPTION, FontWeight::NORMAL)
						.min_w_0()
						.truncate()
						.text_color(self.dim()),
				)
			});
		let change = self.button("folder", t!("Change…"), |s, w, c| s.choose_directory(w, c), cx);

		dashboard::line()
			.px(gpui::px(ROW_INSET))
			.h(gpui::px(44.))
			.gap(gpui::px(10.))
			.child(self.controls.icon("Finder folder", 0, 28.))
			.child(
				dashboard::stack()
					.flex_1()
					.min_w_0()
					.gap(gpui::px(1.))
					.child(
						dashboard::text(t!("Save screenshots to"), CAPTION, FontWeight::MEDIUM)
							.text_color(self.dim()),
					)
					.child(path),
			)
			.child(change)
	}
	fn filename_editor(&self) -> Div {
		let naming = settings::stored("outputNaming", "timestamp");
		let name = platform::image_name(
			settings::screenshot_format(),
			&platform::filename_stem(),
			naming == "sequence",
			&self.example_timestamp,
			1,
		);
		let append = self.choice_control(
			"outputNaming",
			t!("Append to filename"),
			&[("timestamp", || t!("Date & time")), ("sequence", || t!("Sequence number"))],
			&naming,
			true,
		);

		dashboard::stack()
			.child(
				self.row(
					t!("Filename prefix"),
					"",
					self.controls.prefix_field(self.motion.page()).into_any_element(),
				)
				.px(gpui::px(ROW_INSET)),
			)
			.child(self.divider())
			.child(
				dashboard::line()
					.w_full()
					.px(gpui::px(ROW_INSET))
					.min_h(gpui::px(43.))
					.gap(gpui::px(12.))
					.child(
						dashboard::stack()
							.min_w_0()
							.flex_1()
							.gap(gpui::px(2.))
							.child(dashboard::text(
								t!("Append to filename"),
								BODY,
								FontWeight::NORMAL,
							))
							.child(
								dashboard::text(name, CAPTION, FontWeight::NORMAL)
									.truncate()
									.text_color(self.dim()),
							),
					)
					.child(append),
			)
	}

	fn format(&self) -> Div {
		let available = ScreenshotFormat::hdr_available();
		let choice = self.choice_control(
			FORMAT_KEY,
			t!("Screenshot format"),
			&[("png", || "SDR (PNG)"), ("heic", || "HDR (HEIC)")],
			settings::screenshot_format().extension(),
			available,
		);
		let hint = if available {
			t!("HDR preserves bright highlights.")
		} else {
			t!("HDR requires Apple silicon and macOS 15 or later.")
		};

		self.row(t!("Screenshot format"), hint, choice).px(gpui::px(ROW_INSET))
	}
	fn compression(&self) -> Div {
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
			.px(gpui::px(ROW_INSET))
	}

	fn frame_settings(&self, cx: &Context<Self>) -> Div {
		let frame = FramePreferences::read();
		let selected = frame.background;
		let enabled = selected.is_some();
		let tray = dashboard::line().w_full().gap(gpui::px(6.)).children(FRAMES.iter().map(
			|&(key, name)| {
				let active =
					selected == (key != "none").then(|| FrameEffect::background(Some(key)));
				let highlight = self.motion.value(key, Track::Selection, f32::from(active));

				self.interaction(key, dashboard::stack(), cx)
					.min_w_0()
					.flex_1()
					.items_center()
					.justify_center()
					.py(gpui::px(3.))
					.gap(gpui::px(4.))
					.rounded(gpui::px(7.))
					.child(self.swatches.tile(
						key,
						self.dark,
						&self.controls,
						highlight,
						self.pointer(key),
					))
					.child(
						dashboard::text(
							name(),
							BODY,
							if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
						)
						.when(!active, |t| t.text_color(self.dim())),
					)
					.focusable()
					.tab_stop(true)
					.focus(|s| s.bg(gpui::rgba(dashboard::accent(30))))
					.on_key_down(cx.listener(move |_, event: &KeyDownEvent, _, cx| {
						if matches!(event.keystroke.key.as_str(), "enter" | "space") {
							Self::set_frame(key);

							cx.notify();
							cx.stop_propagation();
						}
					}))
					.on_click(cx.listener(move |_, _, _, cx| {
						Self::set_frame(key);

						cx.notify();
					}))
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
				.child(tray.px(gpui::px(9.)).pt(gpui::px(7.)).pb(gpui::px(5.)))
				.child(self.divider())
				.child(scope_row.px(gpui::px(ROW_INSET))),
		)
	}
	fn set_frame(key: &str) {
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
