pub(super) mod text_recognition;

mod files;
mod getting_started;

use std::mem;

use gpui::KeyDownEvent;
use gpui::Rgba;
use gpui::Stateful;
use gpui::TextAlign;
use gpui::{
	AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
	ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
	prelude::FluentBuilder as _,
};
use objc2_app_kit::NSColor;
use objc2_app_kit::NSColorSpace;
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSBundle, NSString, NSUserDefaults};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::macos::ocr::paddle::PREFERENCE;
use crate::macos::settings::motion::Track;
use crate::macos::settings::widgets::Change;
use crate::macos::settings::widgets::Choices;
use crate::macos::settings::widgets::Value;
use crate::macos::settings::{
	self, CAPTURE_KEY, CUT_MARKER_KEY, DEFAULT_HOTKEY, FORMAT_KEY, PNG_COMPRESSION_KEY, Settings,
};
use crate::macos::{
	Command,
	material::{self, ClassicStyle},
};
use crate::macos::{localization, login_item};

pub(super) const BODY: f32 = 12.;
pub(super) const CONTROL_HEIGHT: f32 = 22.;

const CAPTION: f32 = 11.;
const TITLE: f32 = 17.;
const ROW_INSET: f32 = 12.;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum ScreenAccess {
	Required,
	Allowed,
}
impl ScreenAccess {
	pub(super) fn read() -> Self {
		if CGPreflightScreenCaptureAccess() { Self::Allowed } else { Self::Required }
	}
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::macos) enum Pane {
	General,
	Appearance,
	Capture,
	Output,
	About,
}
impl Pane {
	pub(super) const ALL: [Self; 5] =
		[Self::General, Self::Appearance, Self::Capture, Self::Output, Self::About];
	// Existing installations use the original pane names for lastSettingsPane.
	pub(super) fn key(self) -> &'static str {
		match self {
			Self::Capture => "Capture",
			Self::Appearance => "Appearance",
			Self::Output => "Files",
			Self::General => "General",
			Self::About => "About",
		}
	}
	fn title(self) -> &'static str {
		match self {
			Self::Capture => t!("Capture"),
			Self::Appearance => t!("Appearance"),
			Self::Output => t!("Files"),
			Self::General => t!("General"),
			Self::About => t!("About"),
		}
	}
	pub(super) fn last_selected() -> Self {
		let selected = settings::stored("lastSettingsPane", "");

		Self::ALL.into_iter().find(|p| p.key() == selected).unwrap_or(Self::General)
	}
	fn icon(self) -> &'static str {
		match self {
			Self::Capture => "viewfinder",
			Self::Appearance => "sparkles",
			Self::Output => "folder",
			Self::General => "gearshape",
			Self::About => "info.circle",
		}
	}
}

impl Settings {
	fn dim(&self) -> Rgba {
		gpui::rgba(if self.dark { 0xb7b7bfff } else { 0x63636dff })
	}
	fn pointer(&self, id: &'static str) -> f32 {
		let target = if self.pressed == Some(id) {
			1.
		} else if self.hovered == Some(id) {
			0.46
		} else {
			0.
		};

		self.motion.value(id, Track::Pointer, target)
	}
	fn interaction(&self, id: &'static str, element: Div, cx: &Context<Self>) -> Stateful<Div> {
		let amount = self.pointer(id);

		element
			.id(id)
			.relative()
			.cursor_pointer()
			.child(
				gpui::div()
					.absolute()
					.inset_0()
					.rounded(gpui::px(7.))
					.bg(ink_for_theme(self.dark, (amount * 27.) as u8)),
			)
			.on_hover(cx.listener(move |s, over: &bool, _, cx| {
				if *over {
					s.hovered = Some(id);
				} else if s.hovered == Some(id) {
					s.hovered = None;
				}

				cx.notify();
			}))
			.on_mouse_down(
				MouseButton::Left,
				cx.listener(move |s, _, _, cx| {
					s.pressed = Some(id);

					cx.notify();
				}),
			)
			.on_mouse_up(
				MouseButton::Left,
				cx.listener(move |s, _, _, cx| {
					if s.pressed == Some(id) {
						s.pressed = None;

						cx.notify();
					}
				}),
			)
			.on_mouse_up_out(
				MouseButton::Left,
				cx.listener(move |s, _, _, cx| {
					if s.pressed == Some(id) {
						s.pressed = None;

						cx.notify();
					}
				}),
			)
	}
	fn button(
		&self,
		id: &'static str,
		title: &'static str,
		action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
		cx: &Context<Self>,
	) -> Stateful<Div> {
		let keyboard = action.clone();

		self.interaction(id, line(), cx)
			.focusable()
			.tab_stop(true)
			.focus(|s| s.bg(gpui::rgba(accent(38))))
			.on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
				if matches!(event.keystroke.key.as_str(), "space" | "enter") {
					keyboard(s, w, cx);

					cx.stop_propagation();
				}
			}))
			.h(gpui::px(CONTROL_HEIGHT))
			.px(gpui::px(9.))
			.rounded(gpui::px(6.))
			.bg(ink_for_theme(self.dark, 13))
			.child(text(title, BODY, FontWeight::NORMAL))
			.on_click(cx.listener(move |this, _, w, cx| action(this, w, cx)))
	}
	fn row(&self, title: &str, note: &str, control: AnyElement) -> Div {
		line()
			.w_full()
			.min_h(gpui::px(if note.is_empty() { 32. } else { 43. }))
			.py(gpui::px(4.))
			.gap(gpui::px(12.))
			.child(
				stack()
					.min_w_0()
					.flex_1()
					.gap(gpui::px(2.))
					.child(text(title.to_owned(), BODY, FontWeight::NORMAL))
					.when(!note.is_empty(), |d| {
						d.child(
							text(note.to_owned(), CAPTION, FontWeight::NORMAL)
								.text_color(self.dim()),
						)
					}),
			)
			.child(control)
	}
	fn surface(&self) -> Div {
		stack()
			.w_full()
			.rounded(gpui::px(9.))
			.border_1()
			.border_color(ink_for_theme(self.dark, 17))
			.bg(gpui::rgb(if self.dark { 0x2d2e32 } else { 0xf7f7f9 }))
	}
	fn divider(&self) -> Div {
		gpui::div().mx(gpui::px(ROW_INSET)).h(gpui::px(1.)).bg(ink_for_theme(self.dark, 15))
	}
	fn group(&self, title: &'static str, rows: impl IntoIterator<Item = Div>) -> Div {
		let mut surface = self.surface();

		for (i, row) in rows.into_iter().enumerate() {
			if i > 0 {
				surface = surface.child(self.divider());
			}

			surface = surface.child(row.px(gpui::px(ROW_INSET)));
		}

		self.section_block(title, surface)
	}
	fn section_block(&self, title: &'static str, contents: Div) -> Div {
		stack()
			.w_full()
			.gap(gpui::px(6.))
			.child(text(title, BODY, FontWeight::SEMIBOLD).pl(gpui::px(ROW_INSET)))
			.child(contents)
	}
	fn choices(
		&self,
		title: &str,
		key: &'static str,
		opts: Choices,
		default: &str,
		enabled: bool,
	) -> Div {
		let value = settings::stored(key, default);

		self.row(title, "", self.choice_control(key, title, opts, &value, enabled))
	}
	fn choice_control(
		&self,
		key: &'static str,
		title: &str,
		opts: Choices,
		selected: &str,
		enabled: bool,
	) -> AnyElement {
		let index = opts.iter().position(|&(v, _)| v == selected).unwrap_or(0);

		self.widgets
			.field(key, title, Value::Choice(opts, index), enabled, &self.motion, self.dark)
			.into_any_element()
	}
	fn switch(&self, key: &'static str, title: &str, on: bool, cx: &Context<Self>) -> Div {
		let control =
			self.widgets.field(key, title, Value::Switch(on), true, &self.motion, self.dark);

		// The native switch handles its own clicks. The row label toggles it too.
		gpui::div().child(
			self.row(title, "", control.into_any_element())
				.id(key)
				.on_click(cx.listener(move |s, _, _, _| s.widgets.click_switch(key))),
		)
	}
	fn slider(&self, key: &'static str, title: &str, value: f64, enabled: bool) -> AnyElement {
		let value = value.clamp(0., 1.);

		line()
			.gap(gpui::px(8.))
			.child(self.widgets.field(
				key,
				title,
				Value::Number(value),
				enabled,
				&self.motion,
				self.dark,
			))
			.child(
				text(format!("{:.0}%", value * 100.), BODY, FontWeight::NORMAL)
					.text_align(TextAlign::Right)
					.w(gpui::px(41.))
					.text_color(self.dim()),
			)
			.into_any_element()
	}
	pub(super) fn apply_control(&mut self, change: Change, w: &mut Window, cx: &mut Context<Self>) {
		match change {
			Change::Language(index) => {
				if index == localization::selected() {
					return;
				}

				localization::select(index);

				self.message = None;

				// AppKit measures the translated labels when it creates the controls.
				self.widgets.clear();
				self.controls.reset_native();
				w.set_window_title(t!("Settings"));
				cx.refresh_windows();

				let _ = self.commands.try_send(Command::LanguageChanged);
			},
			Change::Choice("updateMode", v) => {
				if let Some(u) = &self.updater {
					u.set_mode(match v {
						"off" => 0,
						"check" => 1,
						_ => 2,
					});
				}
			},
			Change::Choice(PREFERENCE, engine) => {
				bool_pref(PREFERENCE, engine == "paddle");
			},
			Change::Choice(key, v) => settings::set(key, v),
			Change::Refresh => {},
			Change::Switch("login", on) => {
				self.message = login_item::set_enabled(on).err().map(|e| {
					tracing::warn!(error=%e.localizedDescription(),"Could not change login item");

					t!("Could not change the login item. Check Login Items in System Settings.")
						.into()
				});
			},
			Change::Switch(key, on) => bool_pref(key, on),
			Change::Number(key, v) => {
				NSUserDefaults::standardUserDefaults().setDouble_forKey(v, &NSString::from_str(key))
			},
		}

		cx.notify();
	}

	fn appearance(&self, cx: &Context<Self>) -> Div {
		let enabled = material::flag("hudGlassEnabled", true);
		let available = material::liquid_glass_class().is_some();
		let liquid = available && material::prefers_liquid_glass();
		let material_row = if available {
			let control = self.choice_control(
				"hudGlassMode",
				t!("Material"),
				&[
					("classic_glass", || t!("Classic Glass")),
					("liquid_glass", || t!("Liquid Glass")),
				],
				if liquid { "liquid_glass" } else { "classic_glass" },
				enabled,
			);

			self.row(t!("Material"), "", control)
		} else {
			self.row(
				t!("Material"),
				t!("Liquid Glass requires macOS 26 or later."),
				text(t!("Classic Glass"), BODY, FontWeight::NORMAL).into_any_element(),
			)
		};
		let style = if liquid {
			self.choices(
				t!("Glass style"),
				"liquidGlassStyle",
				&[("regular", || t!("Regular")), ("clear", || t!("Clear"))],
				"clear",
				enabled,
			)
		} else {
			let control = self.choice_control(
				ClassicStyle::KEY,
				t!("Glass style"),
				&[("soft", || t!("Soft")), ("frosted", || t!("Frosted"))],
				ClassicStyle::read().value(),
				enabled,
			);

			self.row(t!("Glass style"), "", control)
		};
		let surface = self.group(
			t!("Screenshot overlay"),
			[
				self.switch("hudGlassEnabled", t!("Use a glass background"), enabled, cx),
				material_row,
				style,
			],
		);
		let tint = material::tint_swatch_color();
		let tint_control = line()
			.gap(gpui::px(5.))
			.when(tint.is_none(), |row| {
				row.child(text(t!("None"), BODY, FontWeight::NORMAL).text_color(self.dim()))
			})
			.child(self.controls.tint_field(tint, enabled, self.motion.page()));

		groups().child(surface).child(self.group(
			t!("Tint"),
			[
				self.row(t!("Color"), "", tint_control.into_any_element()),
				self.row(
					t!("Strength"),
					"",
					self.slider("hudTint", t!("Strength"), material::tint_strength(), enabled),
				),
			],
		))
	}
	fn capture(&self, cx: &Context<Self>) -> Div {
		let shortcut = {
			let recording = self.recording;
			let chord = settings::stored(CAPTURE_KEY, DEFAULT_HOTKEY)
				.split(['-', '+'])
				.map(key_label)
				.collect::<Vec<_>>()
				.join(" ");
			let begin = move |s: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
				s.recording = true;
				s.message = None;

				w.focus(&s.focus, cx);
				cx.notify();
			};
			let entry = self
				.interaction(CAPTURE_KEY, line(), cx)
				.focusable()
				.tab_stop(true)
				.focus(|s| s.bg(gpui::rgba(accent(38))))
				.on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
					if matches!(event.keystroke.key.as_str(), "space" | "enter") {
						begin(s, w, cx);

						cx.stop_propagation();
					}
				}))
				.min_w(gpui::px(65.))
				.h(gpui::px(CONTROL_HEIGHT))
				.px(gpui::px(8.))
				.gap(gpui::px(7.))
				.justify_center()
				.rounded(gpui::px(6.))
				.border_1()
				.border_color(ink_for_theme(self.dark, 37))
				.bg(gpui::rgba(accent(
					(40. * self.motion.value(CAPTURE_KEY, Track::Selection, f32::from(recording)))
						as u8,
				)))
				.child(text(
					if recording { t!("Press shortcut…").into() } else { chord },
					BODY,
					FontWeight::MEDIUM,
				))
				.when(!recording, |e| {
					e.child(self.controls.icon(
						"pencil",
						if self.dark { 0xb9bdc5ff } else { 0x757982ff },
						9.,
					))
				})
				.on_click(cx.listener(move |s, _, w, cx| begin(s, w, cx)));

			self.row(
				t!("New Screenshot"),
				if recording {
					self.message.as_deref().unwrap_or_else(|| t!("Esc to cancel"))
				} else if let Err(error) = self.shortcuts.borrow().capture {
					error.message()
				} else {
					t!("Freeze the screen before selecting.")
				},
				entry.into_any_element(),
			)
		};

		groups().child(self.group(t!("Keyboard shortcut"), [shortcut])).child(self.group(
			t!("Selection tools"),
			[
				self.choices(
					t!("Toolbar position"),
					"toolbarPlacement",
					&[("top", || t!("Above")), ("bottom", || t!("Below"))],
					"bottom",
					true,
				),
				self.choices(
					t!("Resize handle direction"),
					"frozenResizeHandleOrientation",
					&[("inward", || t!("Inward")), ("outward", || t!("Outward"))],
					"outward",
					true,
				),
				self.switch(
					"showAltHintKeycap",
					t!("Show Tab hint next to the color code"),
					material::flag("showAltHintKeycap", true),
					cx,
				),
				self.switch(
					CUT_MARKER_KEY,
					t!("Mark cuts in the middle of the image"),
					settings::show_cut_marker(),
					cx,
				),
			],
		))
	}
	fn request_screen_access(&self, cx: &Context<Self>) -> Stateful<Div> {
		self.button(
			"request-screen-recording",
			t!("Request Access…"),
			|s, _, cx| {
				CGRequestScreenCaptureAccess();

				s.screen_access = ScreenAccess::read();

				cx.notify();
			},
			cx,
		)
	}
	fn screen_recording(&self, cx: &Context<Self>) -> Div {
		let allowed = self.screen_access == ScreenAccess::Allowed;
		let guiding = self.getting_started;
		let (symbol, status, tint) = if allowed {
			(
				"checkmark.circle.fill",
				t!("Allowed"),
				if self.dark { 0x78ca8dff } else { 0x23733cff },
			)
		} else {
			("lock", t!("Access required"), if self.dark { 0xe5bd7aff } else { 0x84551fff })
		};
		let status = line()
			.gap(gpui::px(5.))
			.child(self.controls.icon(symbol, tint, 12.))
			.child(text(status, CAPTION, FontWeight::MEDIUM).text_color(gpui::rgba(tint)));
		let actions = line()
			.gap(gpui::px(6.))
			.flex_none()
			.when(!allowed, |row| {
				row.child(self.request_screen_access(cx).when(guiding, |button| {
					button.bg(gpui::rgba(accent(if self.dark { 58 } else { 35 })))
				}))
			})
			.child(self.button(
				"privacy",
				t!("Open System Settings…"),
				|_, _, cx| {
					cx.open_url(
						"x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
					)
				},
				cx,
			));
		let header = line()
			.px(gpui::px(ROW_INSET))
			.min_h(gpui::px(48.))
			.gap(gpui::px(11.))
			.child(
				line()
					.size(gpui::px(28.))
					.rounded(gpui::px(7.))
					.justify_center()
					.bg(gpui::rgba(accent(if self.dark { 34 } else { 19 })))
					.child(self.controls.icon("display", accent(255), 17.)),
			)
			.child(
				stack()
					.flex_1()
					.gap(gpui::px(4.))
					.child(text(t!("Screen Recording"), BODY, FontWeight::NORMAL))
					.child(status),
			)
			.child(actions);
		let panel = self.surface().child(header);
		let contents = if !allowed {
			panel.child(self.divider()).child(
				line()
					.px(gpui::px(ROW_INSET))
					.py(gpui::px(6.))
					.gap(gpui::px(12.))
					.child(
						text(
							t!("Turn on Rsnap in Screen & System Audio Recording. If it is missing, click + and select Rsnap from Applications. Reopen Rsnap if macOS asks."),
							CAPTION,
							FontWeight::NORMAL,
						)
						.flex_1()
						.min_w_0()
						.text_color(self.dim()),
					)
					.when(guiding, |row| {
						row.child(self.dismiss_guide(t!("Later"), cx).flex_none())
					}),
			)
		} else if guiding {
			panel.child(self.divider()).child(self.getting_started(cx).px(gpui::px(ROW_INSET)))
		} else {
			panel
		};

		self.section_block(
			if guiding { t!("Getting Started") } else { t!("Permissions") },
			contents,
		)
	}
	fn general(&self, cx: &Context<Self>) -> Div {
		let status = unsafe { SMAppService::mainAppService().status() };
		#[cfg(debug_assertions)]
		let status =
			self.preview_layout.as_ref().and_then(|layout| layout.login_status).unwrap_or(status);
		let on = status == SMAppServiceStatus::Enabled;
		let startup = if status == SMAppServiceStatus::RequiresApproval {
			self.row(
				t!("Open Rsnap at login"),
				t!("Allow Rsnap in Login Items."),
				self.button(
					"open-login-items",
					t!("Open Login Items…"),
					|_, _, _| unsafe { SMAppService::openSystemSettingsLoginItems() },
					cx,
				)
				.into_any_element(),
			)
		} else {
			self.switch("login", t!("Open Rsnap at login"), on, cx)
		};
		let title = t!("Language");
		let picker = self.widgets.field(
			"language",
			title,
			Value::Language(localization::selected()),
			true,
			&self.motion,
			self.dark,
		);
		let language = self.row(title, "", picker.into_any_element());

		groups()
			.gap(gpui::px(10.))
			.child(self.screen_recording(cx))
			.child(self.group(t!("App"), [language, startup]))
			.child(self.text_recognition(cx))
	}

	fn about(&self, cx: &Context<Self>) -> Div {
		let version = NSBundle::mainBundle()
			.objectForInfoDictionaryKey(&NSString::from_str("CFBundleVersion"))
			.and_then(|v| v.downcast::<NSString>().ok())
			.map(|v| v.to_string())
			.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
		let project =
			line().gap(gpui::px(15.)).child(self.controls.icon("Rsnap", 0xffffffff, 44.)).child(
				stack()
					.flex_1()
					.gap(gpui::px(4.))
					.child(text("Rsnap", BODY, FontWeight::SEMIBOLD))
					.child(
						text(
							t!("Version {version}").replace("{version}", &version),
							CAPTION,
							FontWeight::NORMAL,
						)
						.text_color(self.dim()),
					)
					.child(
						text("Yvette Carlisle", CAPTION, FontWeight::NORMAL).text_color(self.dim()),
					),
			);
		let project = project.when(self.updater.is_some(), |p| {
			p.child(self.button(
				"check",
				t!("Check for Updates…"),
				|s, _, _| {
					let _ = s.commands.try_send(Command::Update);
				},
				cx,
			))
		});
		let updates = if let Some(updater) = &self.updater {
			self.row(
				t!("Automatic updates"),
				"",
				self.choice_control(
					"updateMode",
					t!("Automatic updates"),
					&[
						("off", || t!("Off")),
						("check", || t!("Check only")),
						("install", || t!("Download")),
					],
					updater.mode(),
					true,
				),
			)
		} else {
			self.row(
				t!("Updates are unavailable in this build."),
				"",
				gpui::div().into_any_element(),
			)
		};
		let links = [
			("github", "GitHub", env!("CARGO_PKG_REPOSITORY")),
			("issues", t!("Report an issue"), concat!(env!("CARGO_PKG_REPOSITORY"), "/issues")),
			("social", t!("@acgbox on X"), "https://x.com/acgbox"),
		];
		let resources = line().gap(gpui::px(13.)).children(links.map(|(id, title, url)| {
			self.button(id, title, move |_, _, cx| cx.open_url(url), cx)
				.px(gpui::px(2.))
				.gap(gpui::px(3.))
				.bg(gpui::rgba(0))
				.child(self.controls.icon(
					"arrow.up.right",
					if self.dark { 0xb9bdc5ff } else { 0x757982ff },
					8.,
				))
		}));

		groups()
			.child(
				self.surface()
					.child(project.px(gpui::px(ROW_INSET)).py(gpui::px(10.)))
					.child(self.divider())
					.child(updates.px(gpui::px(ROW_INSET))),
			)
			.child(resources)
	}
	fn reset(&mut self, cx: &mut Context<Self>) {
		let prefs = NSUserDefaults::standardUserDefaults();

		if self.section == Pane::Capture
			&& self.shortcuts.borrow_mut().bind(DEFAULT_HOTKEY).is_err()
		{
			self.message =
				Some(t!("The default shortcut is unavailable. Your shortcut is unchanged.").into());

			cx.notify();

			return;
		}

		let keys: &[&str] = match self.section {
			Pane::Capture => &[
				CAPTURE_KEY,
				"toolbarPlacement",
				"frozenResizeHandleOrientation",
				"showAltHintKeycap",
				CUT_MARKER_KEY,
			],
			Pane::Output => &[
				"outputDirectory",
				"outputNaming",
				"outputFilenamePrefix",
				PNG_COMPRESSION_KEY,
				FORMAT_KEY,
				"captureFrameEffectEnabled",
				"captureFrameBackground",
				"captureFrameApplicability",
			],
			Pane::Appearance => &[
				"hudGlassEnabled",
				"hudGlassMode",
				"hudTint",
				"hudTintHue",
				"hudTintSaturation",
				"hudTintBrightness",
				ClassicStyle::KEY,
				"liquidGlassStyle",
			],
			_ => return,
		};

		for key in keys {
			prefs.removeObjectForKey(&NSString::from_str(key));
		}

		if self.section == Pane::Output {
			self.controls.reset_prefix();
		}
		if self.section == Pane::Capture {
			let _ = self.commands.try_send(Command::ShortcutsChanged);
		}

		self.message = None;

		cx.notify();
	}
}

impl Settings {
	pub(super) fn select_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
		if self.section != pane {
			self.motion.change_page();

			self.hovered = None;
			self.pressed = None;
		}
		if pane == Pane::General {
			self.screen_access = ScreenAccess::read();
		}

		self.section = pane;
		self.recording = false;
		self.message = None;

		cx.notify();
	}
	fn sidebar(&self, cx: &Context<Self>) -> Div {
		let mut sidebar = stack()
			.flex_none()
			.w(gpui::px(146.))
			.h_full()
			.pt(gpui::px(51.))
			.px(gpui::px(8.))
			.gap(gpui::px(2.))
			.border_r_1()
			.border_color(ink_for_theme(self.dark, 20));

		for pane in Pane::ALL {
			let selected = self.section == pane;
			let tint = if selected {
				accent(255)
			} else if self.dark {
				0xc3c5cbff
			} else {
				0x646872ff
			};
			let icon = self.controls.icon(pane.icon(), tint, 14.);

			sidebar = sidebar.child(
				self.interaction(pane.key(), line(), cx)
					.w_full()
					.h(gpui::px(28.))
					.px(gpui::px(9.))
					.gap(gpui::px(9.))
					.rounded(gpui::px(7.))
					.bg(ink_for_theme(
						self.dark,
						((if self.dark { 26. } else { 15. })
							* self.motion.value(pane.key(), Track::Selection, f32::from(selected)))
							as u8,
					))
					.child(icon)
					.child(
						text(
							pane.title(),
							BODY,
							if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
						)
						.text_color(gpui::rgb(if self.dark {
							0xe5e5e9
						} else {
							0x33333a
						})),
					)
					.on_click(cx.listener(move |s, _, _, cx| {
						settings::set("lastSettingsPane", pane.key());

						s.select_pane(pane, cx);
					})),
			);
		}

		sidebar.bg(gpui::rgb(if self.dark { 0x1e2024 } else { 0xf2f3f5 }))
	}
}

impl Render for Settings {
	fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		self.dark = matches!(
			w.appearance(),
			gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
		);

		self.controls.attach(w);
		self.motion.frame();
		self.controls.show(self.section == Pane::Output, self.section == Pane::Appearance);

		let body = match self.section {
			Pane::Capture => self.capture(cx),
			Pane::Appearance => self.appearance(cx),
			Pane::Output => self.output(cx),
			Pane::General => self.general(cx),
			Pane::About => self.about(cx),
		};

		self.widgets.finish();

		let mut header = line().justify_between().h(gpui::px(28.)).child(text(
			self.section.title(),
			TITLE,
			FontWeight::SEMIBOLD,
		));

		if matches!(self.section, Pane::Capture | Pane::Appearance | Pane::Output) {
			header = header.child(
				self.button("restore", t!("Restore defaults"), |s, _, cx| s.reset(cx), cx)
					.bg(gpui::rgba(0))
					.text_color(self.dim()),
			);
		}

		let sidebar = self.sidebar(cx);

		self.motion.schedule(w);

		let content = stack()
			.max_w(gpui::px(720.))
			.w_full()
			.px(gpui::px(22.))
			.py(gpui::px(20.))
			.gap(gpui::px(14.))
			.child(header)
			.child(body.opacity(self.motion.page()))
			.when_some(self.message.clone().filter(|_| !self.recording), |d, s| {
				d.child(text(s, CAPTION, FontWeight::NORMAL).text_color(self.dim()))
			});
		let page = stack()
			.id(("settings-page", self.section as usize))
			.min_h_0()
			.min_w_0()
			.flex_1()
			.items_center()
			.overflow_y_scroll()
			.bg(gpui::rgb(if self.dark { 0x25262a } else { 0xfdfdfe }));
		#[cfg(debug_assertions)]
		let page = page.when_some(self.preview_layout.as_ref(), |page, layout| {
			page.track_scroll(&layout.scroll)
		});

		gpui::div()
			.flex()
			.id("settings")
			.size_full()
			.key_context("Settings")
			.track_focus(&self.focus)
			.on_key_down(cx.listener(Self::key))
			.capture_any_mouse_down(cx.listener(|s, _, _, cx| {
				if mem::take(&mut s.recording) {
					s.message = None;

					cx.notify();
				}
			}))
			.font_family(".SystemUIFont")
			.text_color(gpui::rgb(if self.dark { 0xf2f2f5 } else { 0x222226 }))
			.child(sidebar)
			.child(page.child(content))
	}
}

pub(super) fn accent(alpha: u8) -> u32 {
	let color = NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace());
	let [r, g, b] = color
		.map(|c| {
			[c.redComponent(), c.greenComponent(), c.blueComponent()]
				.map(|v| (255. * v).round() as u8)
		})
		.unwrap_or([10, 132, 255]);

	u32::from_be_bytes([r, g, b, alpha])
}

fn key_label(part: &str) -> &str {
	match part {
		"Command" | "Cmd" | "Super" => "⌘",
		"Control" | "Ctrl" => "⌃",
		"Option" | "Alt" => "⌥",
		"Shift" => "⇧",
		key => key,
	}
}

fn groups() -> Div {
	stack().w_full().gap(gpui::px(14.))
}

fn text(s: impl Into<SharedString>, size: f32, weight: FontWeight) -> Div {
	gpui::div()
		.text_size(gpui::px(size))
		.line_height(gpui::px((size * 1.24).ceil()))
		.font_weight(weight)
		.child(s.into())
}

fn stack() -> Div {
	gpui::div().flex().flex_col()
}

fn line() -> Div {
	gpui::div().flex().items_center()
}

fn bool_pref(key: &str, value: bool) {
	NSUserDefaults::standardUserDefaults().setBool_forKey(value, &NSString::from_str(key));
}

fn ink_for_theme(dark: bool, alpha: u8) -> Rgba {
	gpui::rgba(if dark { 0xffffff00 } else { 0 } | u32::from(alpha))
}
