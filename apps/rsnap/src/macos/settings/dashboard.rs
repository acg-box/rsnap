pub(super) mod text_recognition;

mod files;
mod getting_started;

use std::rc::Rc;

use async_channel::Sender;
use nsh_core::{
	GlassEffect,
	prelude::{
		self, AccessibilityRole, AccessibilityState, Accessible, AnyElement, Element,
		FluentBuilder, FontWeight, Interactive, IntoElement, ParentElement, Rgba, Signal, Styled,
		Text, View,
	},
};
use objc2_app_kit::{NSColor, NSColorSpace};
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::{NSBundle, NSString, NSUserDefaults};
use objc2_service_management::SMAppServiceStatus;

use crate::macos::{
	localization,
	material::{self, ClassicStyle},
	settings::{
		self, CAPTURE_KEY, CUT_MARKER_KEY, Change, DEFAULT_HOTKEY, Snapshot,
		controls::{self, Icons},
		motion::Motion,
		sample,
		segments::Label,
		swatches::Swatches,
		widgets::{Choices, Value},
	},
};

pub(super) const BODY: f32 = 12.;
pub(super) const CONTROL_HEIGHT: f32 = 22.;

const CAPTION: f32 = 11.;
const TITLE: f32 = 17.;
const ROW_INSET: f32 = 12.;
const MATERIALS: Choices =
	&[("classic_glass", || t!("Classic Glass")), ("liquid_glass", || t!("Liquid Glass"))];
const DIRECTIONS: Choices = &[("inward", || t!("Inward")), ("outward", || t!("Outward"))];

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

pub(super) struct Dashboard {
	pub(super) actions: Sender<Change>,
	state: Snapshot,
	pub(super) dark: bool,
	pub(super) column: f64,
	icons: Rc<Icons>,
	swatches: Rc<Swatches>,
	pub(super) motion: Rc<Motion>,
}
impl Dashboard {
	fn send(&self, change: Change) -> impl Fn() + use<> {
		let tx = self.actions.clone();

		move || {
			let _ = tx.try_send(change);
		}
	}

	fn interaction(&self, id: &'static str, element: View) -> View {
		self.motion.interactive(id, element, self.dark).role(AccessibilityRole::Button)
	}

	fn button(&self, id: &'static str, title: &'static str, change: Change) -> View {
		self.interaction(id, line())
			.label(title)
			.focusable(true)
			.focus_visible(|s| s.bg(prelude::rgba(accent(38))))
			.h(prelude::px(CONTROL_HEIGHT))
			.px(prelude::px(9.))
			.rounded(prelude::px(6.))
			.bg(ink_for_theme(self.dark, 13))
			.child(text(title, BODY, FontWeight::NORMAL))
			.on_press(self.send(change))
	}

	fn dim(&self) -> Rgba {
		prelude::rgba(if self.dark { 0xb7b7bfff } else { 0x63636dff })
	}

	fn row(&self, title: &str, note: &str, control: AnyElement) -> View {
		// Keep space for the permission guide and the optional login approval row.
		let height = match self.state.section {
			Pane::Capture | Pane::About => 44.,
			Pane::Appearance => 34.,
			Pane::General
				if !self.state.getting_started
					&& self.state.screen_access == ScreenAccess::Allowed =>
				40.,
			_ => 32.,
		};

		line()
			.w_full()
			.min_h(prelude::px(if note.is_empty() { height } else { height + 11. }))
			.py(prelude::px(4.))
			.gap(prelude::px(12.))
			.child(
				stack()
					.min_w(prelude::px(0.))
					.flex_1()
					.gap(prelude::px(2.))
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

	fn surface(&self) -> View {
		stack()
			.w_full()
			.rounded(prelude::px(9.))
			.border_1()
			.border_color(ink_for_theme(self.dark, 17))
			.bg(prelude::rgb(if self.dark { 0x2d2e32 } else { 0xf7f7f9 }))
	}

	fn divider(&self) -> View {
		prelude::view()
			.mx(prelude::px(ROW_INSET))
			.h(prelude::px(1.))
			.bg(ink_for_theme(self.dark, 15))
	}

	fn group(&self, title: &'static str, rows: impl IntoIterator<Item = View>) -> View {
		let mut surface = self.surface();

		for (i, row) in rows.into_iter().enumerate() {
			if i > 0 {
				surface = surface.child(self.divider());
			}

			surface = surface.child(row.px(prelude::px(ROW_INSET)));
		}

		self.section_block(title, surface)
	}

	fn section_block(&self, title: &'static str, contents: View) -> View {
		stack()
			.w_full()
			.gap(prelude::px(6.))
			.child(text(title, BODY, FontWeight::SEMIBOLD).pl(prelude::px(ROW_INSET)))
			.child(contents)
	}

	fn choices(
		&self,
		title: &str,
		key: &'static str,
		opts: Choices,
		default: &str,
		enabled: bool,
	) -> View {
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

		self.field(key, title, Value::Choice(opts, index), enabled).into_element()
	}

	fn switch(&self, key: &'static str, title: &str, on: bool) -> View {
		let control = self.field(key, title, Value::Switch(on), true);

		// The native switch handles its own clicks. The row label toggles it too.
		prelude::view().child(
			self.row(title, "", control.into_element())
				.key(key)
				.on_press(self.send(Change::Switch(key, !on))),
		)
	}

	fn slider(&self, key: &'static str, title: &str, value: f64, enabled: bool) -> AnyElement {
		let value = value.clamp(0., 1.);

		line()
			.gap(prelude::px(8.))
			.child(self.field(key, title, Value::Number(value), enabled))
			.child(
				text(format!("{:.0}%", value * 100.), BODY, FontWeight::NORMAL)
					.text_right()
					.w(prelude::px(41.))
					.text_color(self.dim()),
			)
			.into_element()
	}

	fn appearance(&self) -> View {
		let enabled = material::flag("hudGlassEnabled", true);
		let available = material::liquid_glass_class().is_some();
		let liquid = available && material::prefers_liquid_glass();
		let material_row = if available {
			let control = self.choice_control(
				"hudGlassMode",
				t!("Material"),
				MATERIALS,
				if liquid { "liquid_glass" } else { "classic_glass" },
				enabled,
			);

			self.row(t!("Material"), "", control)
		} else {
			self.row(
				t!("Material"),
				t!("Liquid Glass requires macOS 26 or later."),
				text(t!("Classic Glass"), BODY, FontWeight::NORMAL).into_element(),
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
				self.switch("hudGlassEnabled", t!("Use a glass background"), enabled),
				material_row,
				style,
			],
		);
		let tint = material::tint_swatch_color();
		let tint_control = line()
			.gap(prelude::px(5.))
			.when(tint.is_none(), |row| {
				row.child(text(t!("None"), BODY, FontWeight::NORMAL).text_color(self.dim()))
			})
			.child(controls::tint_field(enabled, self.state.revision));

		groups()
			.child(surface)
			.child(self.group(
				t!("Tint"),
				[
					self.row(t!("Color"), "", tint_control.into_element()),
					self.row(
						t!("Strength"),
						"",
						self.slider("hudTint", t!("Strength"), material::tint_strength(), enabled),
					),
				],
			))
			.child(sample::overlay(self.dark))
	}

	fn capture(&self) -> View {
		let shortcut = {
			let recording = self.state.recording;
			let chord = settings::stored(CAPTURE_KEY, DEFAULT_HOTKEY)
				.split(['-', '+'])
				.map(key_label)
				.collect::<Vec<_>>()
				.join(" ");
			let entry = self
				.interaction(CAPTURE_KEY, line())
				.label(t!("New Screenshot"))
				.focusable(true)
				.focus_visible(|s| s.bg(prelude::rgba(accent(38))))
				.min_w(prelude::px(65.))
				.h(prelude::px(CONTROL_HEIGHT))
				.px(prelude::px(8.))
				.gap(prelude::px(7.))
				.justify_center()
				.rounded(prelude::px(6.))
				.border_1()
				.border_color(ink_for_theme(self.dark, 37))
				.bind_background(
					&self.motion.selection(CAPTURE_KEY, f32::from(recording)).interpolate_colors(
						&[0., 1.],
						&[prelude::rgba(accent(0)), prelude::rgba(accent(40))],
					),
				)
				.child(text(
					if recording { t!("Press shortcut…").into() } else { chord },
					BODY,
					FontWeight::MEDIUM,
				))
				.when(!recording, |e| {
					e.child(self.icons.icon(
						"pencil",
						if self.dark { 0xb9bdc5ff } else { 0x757982ff },
						9.,
					))
				})
				.on_press(self.send(Change::Record));

			self.row(
				t!("New Screenshot"),
				if recording {
					self.state.message.as_deref().unwrap_or_else(|| t!("Esc to cancel"))
				} else if let Some(error) = self.state.shortcut_error {
					error.message()
				} else {
					t!("Freeze the screen before selecting.")
				},
				entry.into_element(),
			)
		};

		groups().gap(prelude::px(20.)).child(self.group(t!("Keyboard shortcut"), [shortcut])).child(
			self.group(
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
						DIRECTIONS,
						"outward",
						true,
					),
					self.switch(
						"showAltHintKeycap",
						t!("Show Tab hint next to the color code"),
						material::flag("showAltHintKeycap", true),
					),
					self.switch(
						CUT_MARKER_KEY,
						t!("Mark cuts in the middle of the image"),
						settings::show_cut_marker(),
					),
				],
			),
		)
	}

	fn request_screen_access(&self) -> View {
		self.button("request-screen-recording", t!("Request Access…"), Change::RequestAccess)
	}

	fn screen_recording(&self) -> View {
		let allowed = self.state.screen_access == ScreenAccess::Allowed;
		let guiding = self.state.getting_started;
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
			.gap(prelude::px(5.))
			.child(self.icons.icon(symbol, tint, 12.))
			.child(text(status, CAPTION, FontWeight::MEDIUM).text_color(prelude::rgba(tint)));
		let actions = line()
			.gap(prelude::px(6.))
			.flex_none()
			.when(!allowed, |row| {
				row.child(self.request_screen_access().when(guiding, |button| {
					button.bg(prelude::rgba(accent(if self.dark { 58 } else { 35 })))
				}))
			})
			.child(self.button(
				"privacy",
				t!("Open System Settings…"),
				Change::Open(
					"x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
				),
			));
		let header = line()
			.px(prelude::px(ROW_INSET))
			.min_h(prelude::px(48.))
			.gap(prelude::px(11.))
			.child(
				line()
					.w(prelude::px(28.))
					.h(prelude::px(28.))
					.rounded(prelude::px(7.))
					.justify_center()
					.bg(prelude::rgba(accent(if self.dark { 34 } else { 19 })))
					.child(self.icons.icon("display", accent(255), 17.)),
			)
			.child(
				stack()
					.flex_1()
					.gap(prelude::px(4.))
					.child(text(t!("Screen Recording"), BODY, FontWeight::NORMAL))
					.child(status),
			)
			.child(actions);
		let panel = self.surface().child(header);
		let contents = if !allowed {
			panel.child(self.divider()).child(
				line()
					.px(prelude::px(ROW_INSET))
					.py(prelude::px(6.))
					.gap(prelude::px(12.))
					.child(
						text(
							t!("Turn on Rsnap in Screen & System Audio Recording. If it is missing, click + and select Rsnap from Applications. Reopen Rsnap if macOS asks."),
							CAPTION,
							FontWeight::NORMAL,
						)
						.flex_1()
						.min_w(prelude::px(0.))
						.text_color(self.dim()),
					)
					.when(guiding, |row| {
						row.child(self.dismiss_guide(t!("Later")).flex_none())
					}),
			)
		} else if guiding {
			panel.child(self.divider()).child(self.getting_started().px(prelude::px(ROW_INSET)))
		} else {
			panel
		};

		self.section_block(
			if guiding { t!("Getting Started") } else { t!("Permissions") },
			contents,
		)
	}

	fn general(&self) -> View {
		let status = self.state.login;
		let on = status == Some(SMAppServiceStatus::Enabled);
		let startup = if status == Some(SMAppServiceStatus::RequiresApproval) {
			self.row(
				t!("Open Rsnap at login"),
				t!("Allow Rsnap in Login Items."),
				self.button("open-login-items", t!("Open Login Items…"), Change::LoginItems)
					.into_element(),
			)
		} else {
			let title = t!("Open Rsnap at login");

			if status.is_some() {
				self.switch("login", title, on)
			} else {
				let pending = self.field("login", title, Value::Switch(false), false);

				self.row(title, "", pending.into_element())
			}
		};
		let title = t!("Language");
		let picker = self.field("language", title, Value::Language(localization::selected()), true);
		let language = self.row(title, "", picker.into_element());

		groups()
			.gap(prelude::px(10.))
			.child(self.screen_recording())
			.child(self.group(t!("App"), [language, startup]))
			.child(self.text_recognition())
	}

	fn about(&self) -> View {
		let version = NSBundle::mainBundle()
			.objectForInfoDictionaryKey(&NSString::from_str("CFBundleVersion"))
			.and_then(|v| v.downcast::<NSString>().ok())
			.map(|v| v.to_string())
			.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
		let project =
			line().gap(prelude::px(15.)).child(self.icons.icon("Rsnap", 0xffffffff, 68.)).child(
				stack()
					.flex_1()
					.gap(prelude::px(4.))
					.child(text("Rsnap", TITLE, FontWeight::SEMIBOLD))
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
		let project = project.when(self.state.updates.is_some(), |p| {
			p.child(self.button("check", t!("Check for Updates…"), Change::CheckUpdates))
		});
		let updates = if let Some(updater) = &self.state.updates {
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
					updater,
					true,
				),
			)
		} else {
			self.row(
				t!("Updates are unavailable in this build."),
				"",
				prelude::view().into_element(),
			)
		};
		let x_profile = "https://x.com/acgski";
		let x_title = t!("@{handle} on X")
			.replace("{handle}", x_profile.trim_start_matches("https://x.com/"));
		let links = [
			(
				"github",
				"chevron.left.forwardslash.chevron.right",
				"GitHub",
				env!("CARGO_PKG_REPOSITORY"),
			),
			(
				"issues",
				"bubble.left",
				t!("Report an issue"),
				concat!(env!("CARGO_PKG_REPOSITORY"), "/issues"),
			),
			("social", "at", x_title.as_str(), x_profile),
		];
		let mut resources = self.surface();
		let tint = if self.dark { 0xb9bdc5ff } else { 0x757982ff };

		for (i, (id, symbol, title, url)) in links.into_iter().enumerate() {
			if i > 0 {
				resources = resources.child(self.divider());
			}

			resources = resources.child(
				self.interaction(id, line())
					.label(title.to_owned())
					.focusable(true)
					.focus_visible(|s| s.bg(prelude::rgba(accent(38))))
					.h(prelude::px(41.))
					.px(prelude::px(ROW_INSET))
					.gap(prelude::px(10.))
					.rounded(prelude::px(7.))
					.child(self.icons.icon(symbol, tint, 14.))
					.child(text(title, BODY, FontWeight::NORMAL).flex_1())
					.child(self.icons.icon("arrow.up.right", tint, 9.))
					.on_press(self.send(Change::Open(url))),
			);
		}

		groups()
			.child(
				self.surface()
					.child(project.px(prelude::px(ROW_INSET)).py(prelude::px(15.)))
					.child(self.divider())
					.child(updates.px(prelude::px(ROW_INSET))),
			)
			.child(resources)
	}

	fn sidebar(&self) -> View {
		let base = stack().flex_none().gap(prelude::px(2.));
		let mut sidebar = if material::liquid_glass_class().is_some() {
			base.ml(prelude::px(6.))
				.my(prelude::px(6.))
				.w(prelude::px(140.))
				.pt(prelude::px(45.))
				.px(prelude::px(6.))
				.rounded(prelude::px(12.))
				.glass_effect(GlassEffect::Regular)
		} else {
			base.w(prelude::px(146.))
				.pt(prelude::px(51.))
				.px(prelude::px(8.))
				.border_r_1()
				.border_color(ink_for_theme(self.dark, 20))
				.bg(prelude::rgb(if self.dark { 0x1e2024 } else { 0xf2f3f5 }))
		};

		for pane in Pane::ALL {
			let selected = self.state.section == pane;
			let tint = if selected {
				accent(255)
			} else if self.dark {
				0xc3c5cbff
			} else {
				0x646872ff
			};
			let icon = self.icons.icon(pane.icon(), tint, 14.);

			sidebar = sidebar.child(
				self.interaction(pane.key(), line())
					.w_full()
					.h(prelude::px(28.))
					.px(prelude::px(9.))
					.gap(prelude::px(9.))
					.rounded(prelude::px(7.))
					.bind_background(
						&self.motion.selection(pane.key(), f32::from(selected)).interpolate_colors(
							&[0., 1.],
							&[
								prelude::rgba(accent(0)),
								prelude::rgba(accent(if self.dark { 52 } else { 30 })),
							],
						),
					)
					.child(icon)
					.child(
						text(
							pane.title(),
							BODY,
							if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
						)
						.text_color(prelude::rgb(if self.dark {
							0xe5e5e9
						} else {
							0x33333a
						})),
					)
					.focusable(true)
					.focus_visible(|s| {
						s.outline(prelude::px(2.)).outline_color(prelude::rgba(accent(164)))
					})
					.accessibility_state(AccessibilityState { selected, ..Default::default() })
					.label(pane.title())
					.on_press(self.send(Change::Select(pane))),
			);
		}

		sidebar
	}
}

impl Dashboard {
	fn render(&self) -> View {
		let section = self.state.section;
		let opacity = self.motion.page(section);
		let body = match section {
			Pane::Capture => self.capture(),
			Pane::Appearance => self.appearance(),
			Pane::Output => self.output(),
			Pane::General => self.general(),
			Pane::About => self.about(),
		};
		let mut header = line().justify_between().h(prelude::px(28.)).child(text(
			section.title(),
			TITLE,
			FontWeight::SEMIBOLD,
		));

		if matches!(section, Pane::Capture | Pane::Appearance | Pane::Output) {
			header = header.child(
				self.button("restore", t!("Restore defaults"), Change::Reset)
					.bg(prelude::rgba(0))
					.text_color(self.dim()),
			);
		}

		let content = stack()
			.max_w(prelude::px(720.))
			.w_full()
			.px(prelude::px(22.))
			.py(prelude::px(20.))
			.gap(prelude::px(14.))
			.child(header)
			.child(body.bind_opacity(&opacity))
			.when_some(self.state.message.clone().filter(|_| !self.state.recording), |d, s| {
				d.child(text(s, CAPTION, FontWeight::NORMAL).text_color(self.dim()))
			});
		#[cfg(debug_assertions)]
		let content = {
			let measured = self.actions.clone();

			content.on_layout(
				move |bounds: &nsh_core::prelude::Bounds<nsh_core::prelude::Points>| {
					let _ = measured.try_send(Change::Layout(section, bounds.size.height.0));
				},
			)
		};
		let page = prelude::scroll()
			.key(section.key())
			.min_w(prelude::px(0.))
			.min_h(prelude::px(0.))
			.flex_1()
			.child(content);

		prelude::view()
			.flex_row()
			.size_full()
			.bg(prelude::rgb(if self.dark { 0x25262a } else { 0xfdfdfe }))
			.text_color(prelude::rgb(if self.dark { 0xf2f2f5 } else { 0x222226 }))
			.child(self.sidebar())
			.child(page)
	}
}

pub(super) fn root(state: Signal<Snapshot>, actions: Sender<Change>) -> AnyElement {
	let icons = Rc::<Icons>::default();
	let swatches = Rc::<Swatches>::default();
	let motion = Rc::new(Motion::new());

	prelude::view()
		.size_full()
		.child(prelude::dynamic(move || {
			let state = state.get();
			let column = match state.section {
				Pane::General => 184.,
				Pane::Appearance => Label::paired_width(MATERIALS, 184.),
				Pane::Capture => Label::paired_width(DIRECTIONS, 144.),
				Pane::Output => files::column_width(),
				Pane::About => 0.,
			};
			let panel = Dashboard {
				column,
				actions: actions.clone(),
				dark: prelude::dark(),
				state,
				icons: icons.clone(),
				swatches: swatches.clone(),
				motion: motion.clone(),
			};

			panel.render()
		}))
		.into_element()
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

pub(super) fn bool_pref(key: &str, value: bool) {
	NSUserDefaults::standardUserDefaults().setBool_forKey(value, &NSString::from_str(key));
}

pub(super) fn ink_for_theme(dark: bool, alpha: u8) -> Rgba {
	prelude::rgba(if dark { 0xffffff00 } else { 0 } | u32::from(alpha))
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

fn groups() -> View {
	stack().w_full().gap(prelude::px(14.))
}

fn text(s: impl Into<String>, size: f32, weight: FontWeight) -> Text {
	prelude::text(s.into())
		.text_size(prelude::px(size))
		.line_height(prelude::px((size * 1.24).ceil()))
		.font_weight(weight)
}

fn stack() -> View {
	prelude::view().flex_col()
}

fn line() -> View {
	prelude::view().flex_row().items_center()
}
