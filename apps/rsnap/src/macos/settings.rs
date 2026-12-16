#[cfg(debug_assertions)]
pub(super) mod preview;

mod controls;
mod dashboard;
mod motion;
mod segments;
mod swatches;
mod widgets;

pub(super) use dashboard::Pane;

use std::mem;
use std::{cell::RefCell, rc::Rc};

use async_channel::Sender;
use block2::RcBlock;
use global_hotkey::Error;
use global_hotkey::{
	GlobalHotKeyManager,
	hotkey::{Code, HotKey},
};
use gpui::TitlebarOptions;
use gpui::WindowBackgroundAppearance;
use gpui::{
	App, AppContext as _, Bounds, Context, FocusHandle, KeyDownEvent, Window, WindowBounds,
	WindowHandle, WindowOptions,
};
use objc2::MainThreadMarker;
use objc2_app_kit::{
	NSApplication, NSApplicationActivationPolicy, NSBeep, NSModalResponseOK, NSOpenPanel, NSView,
};
use objc2_foundation::{NSString, NSURL, NSUserDefaults};

use crate::macos::export::ScreenshotFormat;
use crate::macos::updater::Updater;
use crate::macos::{Command, material, onboarding, platform};
use controls::Controls;
use dashboard::text_recognition;
use motion::Motion;
use rsnap_capture_core::HostEvent;
use rsnap_capture_core::PngCompression;
use swatches::Swatches;

type Binding = Result<HotKey, ShortcutError>;

pub(super) const FORMAT_KEY: &str = "screenshotFormat";
pub(super) const PNG_COMPRESSION_KEY: &str = "pngCompression";

const CAPTURE_KEY: &str = "captureHotkey";
const CUT_MARKER_KEY: &str = "showCutMarker";
const DEFAULT_HOTKEY: &str = "Option-X";

// A binding error can outlive the language in which it first occurred.
#[derive(Clone, Copy, Eq, PartialEq)]
enum ShortcutError {
	Invalid,
	InUse,
	Unavailable,
}
impl ShortcutError {
	fn message(self) -> &'static str {
		match self {
			Self::Invalid => t!("Invalid shortcut. Choose another."),
			Self::InUse => t!("Shortcut already in use. Choose another."),
			Self::Unavailable => t!("Shortcut unavailable. Choose another."),
		}
	}
}

pub(super) struct Shortcuts {
	manager: GlobalHotKeyManager,
	capture: Binding,
}
impl Shortcuts {
	pub fn new() -> color_eyre::eyre::Result<Self> {
		let manager = GlobalHotKeyManager::new()?;
		let capture = Self::parse(&stored(CAPTURE_KEY, DEFAULT_HOTKEY)).and_then(|key| {
			manager.register(key).map_err(shortcut_error)?;

			Ok(key)
		});

		Ok(Self { manager, capture })
	}
	fn parse(value: &str) -> Binding {
		value.replace('-', "+").parse().map_err(|_| ShortcutError::Invalid)
	}
	fn bind(&mut self, value: &str) -> Result<(), ShortcutError> {
		let next = Self::parse(value)?;

		if self.capture == Ok(next) {
			return Ok(());
		}

		// Keep the current shortcut if the new one is unavailable.
		self.manager.register(next).map_err(shortcut_error)?;

		if let Ok(previous) = self.capture
			&& let Err(error) = self.manager.unregister(previous)
		{
			tracing::warn!(%error, "Could not release the previous shortcut");
		}

		self.capture = Ok(next);

		Ok(())
	}
	pub fn active_chord(&self) -> Option<String> {
		self.capture.ok().map(|_| stored(CAPTURE_KEY, DEFAULT_HOTKEY))
	}
	pub fn action(&self, id: u32) -> Option<Command> {
		self.capture.is_ok_and(|key| key.id() == id).then_some(Command::Capture)
	}
}

/// The source app keeps keyboard focus until the editor opens.
pub(super) struct SelectionKeys {
	release: Box<dyn Fn(Code)>,
	loupe: bool,
}
impl SelectionKeys {
	pub fn event(id: u32) -> Option<HostEvent> {
		if id == HotKey::new(None, Code::Escape).id() {
			Some(HostEvent::CancelRequested)
		} else if id == HotKey::new(None, Code::Tab).id() {
			Some(HostEvent::ToggleLoupe)
		} else {
			None
		}
	}

	pub fn register(shortcuts: &Rc<RefCell<Shortcuts>>) -> Result<Self, String> {
		let register = |key| {
			shortcuts.borrow().manager.register(HotKey::new(None, key)).map_err(|error| {
				tracing::warn!(%error, ?key, "Cannot register the selection shortcut");
			})
		};
		let shortcuts = shortcuts.clone();

		Self::acquire(register, move |key| {
			if let Err(error) = shortcuts.borrow().manager.unregister(HotKey::new(None, key)) {
				tracing::warn!(%error, ?key, "Cannot release the selection shortcut");
			}
		})
		.map_err(|()| t!("Esc is unavailable for screenshots. Try again.").to_owned())
	}
	fn acquire(
		register: impl Fn(Code) -> Result<(), ()>,
		release: impl Fn(Code) + 'static,
	) -> Result<Self, ()> {
		register(Code::Escape)?;

		// A conflict with the magnifier shortcut must not prevent capture.
		Ok(Self { release: Box::new(release), loupe: register(Code::Tab).is_ok() })
	}

	pub fn release_loupe(&mut self) {
		if mem::take(&mut self.loupe) {
			(self.release)(Code::Tab);
		}
	}
}
impl Drop for SelectionKeys {
	fn drop(&mut self) {
		self.release_loupe();

		(self.release)(Code::Escape);
	}
}

pub(super) struct Settings {
	commands: Sender<Command>,
	updater: Option<Updater>,
	shortcuts: Rc<RefCell<Shortcuts>>,
	recording: bool,
	focus: FocusHandle,
	message: Option<String>,
	section: Pane,
	getting_started: bool,
	#[cfg(debug_assertions)]
	preview_layout: Option<preview::Layout>,
	screen_access: dashboard::ScreenAccess,
	controls: Controls,
	widgets: widgets::Widgets,
	swatches: Swatches,
	example_timestamp: String,
	motion: Motion,
	hovered: Option<&'static str>,
	pressed: Option<&'static str>,
	dark: bool,
}
impl Settings {
	fn show_getting_started(&mut self, cx: &mut Context<Self>) {
		self.getting_started = true;

		self.select_pane(Pane::General, cx);
	}
	fn dismiss_getting_started(&mut self) {
		if self.getting_started {
			self.getting_started = false;

			onboarding::set_pending(false);
		}
	}
	// macOS sends a registered chord to the global handler before the recorder.
	pub fn record_registered(&mut self, id: u32, cx: &mut Context<Self>) -> bool {
		if !self.recording || self.shortcuts.borrow().action(id).is_none() {
			return false;
		}

		self.recording = false;
		self.message = None;

		cx.notify();

		true
	}
	fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
		let k = &e.keystroke;

		if !self.recording {
			if k.modifiers.platform && k.key == "w" {
				self.dismiss_getting_started();
				w.remove_window();
			}

			return;
		}
		if k.key == "escape" {
			self.recording = false;
			self.message = None;
		} else {
			let mut parts = Vec::new();

			for (active, label) in [
				(k.modifiers.control, "Control"),
				(k.modifiers.alt, "Option"),
				(k.modifiers.shift, "Shift"),
				(k.modifiers.platform, "Command"),
			] {
				if active {
					parts.push(label.to_owned());
				}
			}

			if parts.is_empty() {
				NSBeep();

				self.message = Some(t!("Include ⌘, ⌥, ⌃ or ⇧.").into());
			} else {
				parts.push(k.key.to_uppercase());

				let value = parts.join("-");

				match self.shortcuts.borrow_mut().bind(&value) {
					Ok(()) => {
						self.recording = false;

						set(CAPTURE_KEY, &value);

						let _ = self.commands.try_send(Command::ShortcutsChanged);

						self.message = None;
					},
					Err(error) => {
						self.message = Some(error.message().into());
					},
				}
			}
		}

		cx.notify();
	}
	fn choose_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		let Some(parent) = platform::native_view(window).and_then(NSView::window) else { return };

		cx.spawn(async move |this, cx| {
			let panel =
				NSOpenPanel::openPanel(MainThreadMarker::new().expect("settings on main thread"));

			panel.setCanChooseDirectories(true);
			panel.setCanChooseFiles(false);
			panel.setAllowsMultipleSelection(false);
			panel.setPrompt(Some(&NSString::from_str(t!("Choose Folder"))));

			if let Ok(path) = platform::output_directory() {
				let url = NSURL::fileURLWithPath_isDirectory(
					&NSString::from_str(&path.to_string_lossy()),
					true,
				);

				panel.setDirectoryURL(Some(&url));
			}

			let (tx, rx) = async_channel::bounded(1);

			panel.beginSheetModalForWindow_completionHandler(
				&parent,
				&RcBlock::new(move |response| {
					let _ = tx.try_send(response);
				}),
			);

			if rx.recv().await == Ok(NSModalResponseOK)
				&& let Some(url) = panel.URL()
			{
				NSUserDefaults::standardUserDefaults()
					.setURL_forKey(Some(&url), &NSString::from_str("outputDirectory"));

				let _ = this.update(cx, |_, cx| cx.notify());
			}
		})
		.detach();
	}
}

impl Drop for Settings {
	fn drop(&mut self) {
		if let Some(m) = MainThreadMarker::new() {
			NSApplication::sharedApplication(m)
				.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
		}
	}
}

pub(super) fn screenshot_format() -> ScreenshotFormat {
	if ScreenshotFormat::hdr_available()
		&& platform::preference(FORMAT_KEY).as_deref() == Some("heic")
	{
		ScreenshotFormat::Hdr
	} else {
		ScreenshotFormat::Sdr
	}
}

pub(super) fn png_compression() -> PngCompression {
	match platform::preference(PNG_COMPRESSION_KEY).as_deref() {
		Some("original") => PngCompression::Original,
		Some("compact") => PngCompression::Compact,
		_ => PngCompression::Fast,
	}
}

pub(super) fn show_cut_marker() -> bool {
	material::flag(CUT_MARKER_KEY, false)
}

pub(super) fn show(
	cx: &mut App,
	existing: &mut Option<WindowHandle<Settings>>,
	pane: Option<Pane>,
	force_guide: bool,
	shortcuts: Rc<RefCell<Shortcuts>>,
	commands: Sender<Command>,
	updater: Option<Updater>,
) {
	let guide =
		force_guide || pane.is_none_or(|pane| pane == Pane::General) && onboarding::pending();

	if let Some(handle) = existing
		&& handle
			.update(cx, |settings, w, cx| {
				if guide {
					settings.show_getting_started(cx);
				} else if let Some(pane) = pane {
					settings.select_pane(pane, cx);
				}

				w.activate_window();
			})
			.is_ok()
	{
		cx.activate(true);

		return;
	}
	if let Some(m) = MainThreadMarker::new() {
		NSApplication::sharedApplication(m)
			.setActivationPolicy(NSApplicationActivationPolicy::Regular);
	}

	let section = if guide { Pane::General } else { pane.unwrap_or_else(Pane::last_selected) };

	match open_settings(cx, shortcuts, commands, updater, section, true) {
		Ok(handle) => {
			if guide {
				let _ = handle.update(cx, |settings, _, cx| settings.show_getting_started(cx));
			}

			*existing = Some(handle);
		},
		Err(e) => tracing::error!(%e,"Cannot open settings"),
	}

	cx.activate(true);
}

fn shortcut_error(error: Error) -> ShortcutError {
	tracing::warn!(%error, "Could not register screenshot shortcut");

	if matches!(error, global_hotkey::Error::AlreadyRegistered(_)) {
		ShortcutError::InUse
	} else {
		ShortcutError::Unavailable
	}
}

fn open_settings(
	cx: &mut App,
	shortcuts: Rc<RefCell<Shortcuts>>,
	commands: Sender<Command>,
	updater: Option<Updater>,
	section: Pane,
	front: bool,
) -> gpui::Result<WindowHandle<Settings>> {
	let bounds = Bounds::centered(None, gpui::size(gpui::px(690.), gpui::px(430.)), cx);

	cx.open_window(
		WindowOptions {
			focus: front,
			show: front,
			is_resizable: false,
			window_background: WindowBackgroundAppearance::Opaque,
			titlebar: Some(TitlebarOptions {
				title: Some(t!("Settings").into()),
				appears_transparent: true,
				traffic_light_position: Some(gpui::point(gpui::px(13.), gpui::px(13.))),
			}),
			window_bounds: Some(WindowBounds::Windowed(bounds)),
			..Default::default()
		},
		|w, cx| {
			w.set_window_title(t!("Settings"));

			cx.new(|cx| {
				let focus = cx.focus_handle();
				let (tx, rx) = async_channel::unbounded();
				let settings = cx.weak_entity();

				w.on_window_should_close(cx, move |_, cx| {
					let _ = settings.update(cx, |settings: &mut Settings, _| {
						settings.dismiss_getting_started();
					});

					true
				});

				text_recognition::observe(cx);

				cx.spawn(async move |this, cx| {
					while let Ok(change) = rx.recv().await {
						if this
							.update_in(cx, |s: &mut Settings, w, cx| s.apply_control(change, w, cx))
							.is_err()
						{
							break;
						}
					}
				})
				.detach();
				cx.observe_window_activation(w, |settings: &mut Settings, w, cx| {
					let refresh = if w.is_window_active() {
						if settings.section == Pane::General {
							// The user may have fixed the login item in System Settings.
							settings.message = None;
							settings.screen_access = dashboard::ScreenAccess::read();
						}

						matches!(settings.section, Pane::General | Pane::About)
					} else if mem::take(&mut settings.recording) {
						settings.message = None;

						true
					} else {
						false
					};

					if refresh {
						cx.notify();
					}
				})
				.detach();

				w.focus(&focus, cx);
				Settings {
					updater,
					commands,
					shortcuts,
					recording: false,
					focus,
					message: None,
					section,
					getting_started: false,
					#[cfg(debug_assertions)]
					preview_layout: None,
					screen_access: dashboard::ScreenAccess::read(),
					controls: Controls::new(tx.clone()),
					example_timestamp: platform::filename_timestamp(),
					widgets: widgets::Widgets::new(tx),
					swatches: Default::default(),
					motion: Default::default(),
					hovered: None,
					pressed: None,
					dark: false,
				}
			})
		},
	)
}

fn set(key: &str, value: &str) {
	unsafe {
		NSUserDefaults::standardUserDefaults()
			.setObject_forKey(Some(&NSString::from_str(value)), &NSString::from_str(key))
	};
}

fn stored(key: &str, default: &str) -> String {
	platform::preference(key).unwrap_or_else(|| default.into())
}

#[cfg(test)]
mod tests {
	use std::sync::mpsc;

	use global_hotkey::hotkey::{Code, HotKey, Modifiers};

	use crate::macos::settings::{DEFAULT_HOTKEY, SelectionKeys, Shortcuts};
	use rsnap_capture_core::HostEvent;

	#[test]
	fn selection_shortcuts_only_handle_plain_escape_and_tab() {
		let action = |mods, key| SelectionKeys::event(HotKey::new(mods, key).id());

		assert_eq!(action(None, Code::Escape), Some(HostEvent::CancelRequested));
		assert_eq!(action(None, Code::Tab), Some(HostEvent::ToggleLoupe));
		assert_eq!(action(Some(Modifiers::META), Code::Tab), None);
		assert_eq!(action(Some(Modifiers::SHIFT), Code::Tab), None);
		assert_eq!(action(Some(Modifiers::ALT), Code::Escape), None);
		assert_eq!(action(None, Code::Space), None);
	}

	#[test]
	fn default_and_custom_capture_shortcuts_leave_selection_keys_available() {
		for (binding, modifiers, code) in [
			(DEFAULT_HOTKEY, Modifiers::ALT, Code::KeyX),
			("Control-Shift-K", Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyK),
		] {
			let key = Shortcuts::parse(binding).ok().expect("capture shortcut");

			assert_eq!(key, HotKey::new(Some(modifiers), code));
			assert_eq!(SelectionKeys::event(key.id()), None);
		}
	}

	#[test]
	fn releasing_the_magnifier_keeps_escape_until_selection_ends() {
		let (tx, rx) = mpsc::channel();
		let mut keys = SelectionKeys::acquire(|_| Ok(()), move |key| tx.send(key).unwrap())
			.expect("selection shortcuts");

		keys.release_loupe();

		assert_eq!(rx.try_recv(), Ok(Code::Tab));
		assert!(rx.try_recv().is_err());

		drop(keys);

		assert_eq!(rx.into_iter().collect::<Vec<_>>(), [Code::Escape]);
	}

	#[test]
	fn unavailable_tab_keeps_capture_and_escape_available() {
		let (tx, rx) = mpsc::channel();
		let keys = SelectionKeys::acquire(
			|key| if key == Code::Tab { Err(()) } else { Ok(()) },
			move |key| tx.send(key).unwrap(),
		)
		.expect("capture without magnifier shortcut");

		assert!(rx.try_recv().is_err());

		drop(keys);

		assert_eq!(rx.try_recv(), Ok(Code::Escape));
		assert!(rx.try_recv().is_err());
	}

	#[test]
	fn unavailable_escape_aborts_capture_without_registering_tab() {
		let keys = SelectionKeys::acquire(
			|key| {
				assert_eq!(key, Code::Escape);

				Err(())
			},
			|_| panic!("no key was registered"),
		);

		assert!(keys.is_err());
	}
}
