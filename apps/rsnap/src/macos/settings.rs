#[cfg(debug_assertions)] pub(super) mod preview;

mod controls;
mod dashboard;
mod motion;
mod sample;
mod segments;
mod swatches;
mod widgets;
mod window;

pub(super) use dashboard::Pane;

use std::{cell::RefCell, mem, rc::Rc};

use async_channel::Sender;
use block2::RcBlock;
use global_hotkey::{
	Error, GlobalHotKeyManager,
	hotkey::{Code, HotKey},
};
use objc2::{MainThreadMarker, rc};
use objc2_app_kit::{
	NSApplication, NSApplicationActivationPolicy, NSBeep, NSEventModifierFlags, NSModalResponseOK,
	NSOpenPanel, NSWorkspace,
};
use objc2_core_graphics::CGRequestScreenCaptureAccess;
use objc2_foundation::{NSString, NSURL, NSUserDefaults};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::macos::{
	Command,
	export::ScreenshotFormat,
	host::{self, Content, Host, Shortcut},
	localization, login_item,
	material::{self, ClassicStyle},
	ocr::paddle::PREFERENCE,
	onboarding, platform,
	surface::Surface,
	updater::Updater,
};
use dashboard::{
	Dashboard, ScreenAccess,
	text_recognition::{self, Action, Operation},
};
use rsnap_capture_core::{HostEvent, PngCompression};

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

#[derive(Clone, Copy)]
enum Change {
	Refresh,
	Choice(&'static str, &'static str),
	Language(usize),
	Switch(&'static str, bool),
	Number(&'static str, f64),
	Select(Pane),
	Reset,
	Record,
	RequestAccess,
	LoginItems,
	CheckUpdates,
	Directory,
	TryCapture,
	DismissGuide,
	Frame(&'static str),
	Open(&'static str),
	Models(Action),
	#[cfg(debug_assertions)]
	Layout(Pane, f32),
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
	state: Snapshot,
	ui: Surface<Snapshot>,
	login_pending: bool,
	_events: window::Events,
	#[cfg(debug_assertions)]
	preview_layout: Option<preview::Layout>,
}
impl Settings {
	// Service Management can block on a system process. Only read it when
	// the window becomes active or when the user changes the login item.
	fn sync_login(&mut self, host: &Host<Self>, choice: Option<bool>) {
		if self.login_pending {
			return;
		}

		self.login_pending = true;

		if let Some(on) = choice {
			self.state.login = Some(if on {
				SMAppServiceStatus::Enabled
			} else {
				SMAppServiceStatus::NotRegistered
			});
			self.state.message = None;
		}

		host.run(async move |listener| {
			let (status, error) = smol::unblock(move || {
				rc::autoreleasepool(|_| {
					let error = choice
						.and_then(|on| login_item::set_enabled(on).err())
						.map(|e| e.localizedDescription().to_string());
					let status = unsafe { SMAppService::mainAppService().status() };

					(status, error)
				})
			})
			.await;
			let _ = listener.call(|s, h| {
				s.login_pending = false;

				let changed = s.state.login.replace(status) != Some(status);

				if let Some(error) = error {
					tracing::warn!(%error, "Could not change login item");

					if s.state.section == Pane::General {
						s.state.message = Some(
							t!(
								"Could not change the login item. Check Login Items in System Settings."
							)
							.into(),
						);
					}
				}

				if s.state.section == Pane::General && (changed || choice.is_some()) {
					h.changed();
				}
			});
		})
		.detach();
	}

	fn show_getting_started(&mut self, host: &Host<Self>) {
		self.state.getting_started = true;

		self.select_pane(Pane::General, host);
	}

	fn dismiss_getting_started(&mut self) {
		if self.state.getting_started {
			self.state.getting_started = false;

			onboarding::set_pending(false);
		}
	}

	// macOS sends a registered chord to the global handler before the recorder.
	pub fn record_registered(&mut self, id: u32, host: &Host<Self>) -> bool {
		if !self.state.recording || self.shortcuts.borrow().action(id).is_none() {
			return false;
		}

		self.state.recording = false;
		self.state.message = None;

		host.changed();

		true
	}

	fn key(&mut self, k: &Shortcut, host: &Host<Self>) {
		if !self.state.recording {
			if k.command() && k.key == "w" {
				self.dismiss_getting_started();
				host.close();
			}

			return;
		}
		if k.key == "escape" {
			self.state.recording = false;
			self.state.message = None;
		} else {
			let mut parts = Vec::new();

			for (active, label) in [
				(k.flags.contains(NSEventModifierFlags::Control), "Control"),
				(k.flags.contains(NSEventModifierFlags::Option), "Option"),
				(k.flags.contains(NSEventModifierFlags::Shift), "Shift"),
				(k.flags.contains(NSEventModifierFlags::Command), "Command"),
			] {
				if active {
					parts.push(label.to_owned());
				}
			}

			if parts.is_empty() {
				NSBeep();

				self.state.message = Some(t!("Include ⌘, ⌥, ⌃ or ⇧.").into());
			} else {
				parts.push(k.key.to_uppercase());

				let value = parts.join("-");

				match self.shortcuts.borrow_mut().bind(&value) {
					Ok(()) => {
						self.state.recording = false;

						set(CAPTURE_KEY, &value);

						let _ = self.commands.try_send(Command::ShortcutsChanged);

						self.state.message = None;
					},
					Err(error) => {
						self.state.message = Some(error.message().into());
					},
				}
			}
		}

		host.changed();
	}

	fn choose_directory(&mut self, host: &Host<Self>) {
		let parent = host.window.clone();

		host.run(async move |this| {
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

				let _ = this.call(|_, host| host.changed());
			}
		})
		.detach();
	}
}

impl Settings {
	fn apply_control(&mut self, change: Change, h: &Host<Self>) {
		match change {
			Change::Select(pane) => {
				set("lastSettingsPane", pane.key());

				self.select_pane(pane, h);
			},
			Change::Reset => self.reset(h),
			Change::Record => {
				self.state.recording = true;
				self.state.message = None;
			},
			Change::RequestAccess => {
				CGRequestScreenCaptureAccess();

				self.state.screen_access = ScreenAccess::read();
			},
			Change::LoginItems => unsafe { SMAppService::openSystemSettingsLoginItems() },
			Change::CheckUpdates => {
				let _ = self.commands.try_send(Command::Update);
			},
			Change::Directory => self.choose_directory(h),
			Change::Frame(key) => Dashboard::set_frame(key),
			Change::Open(url) =>
				if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
					NSWorkspace::sharedWorkspace().openURL(&url);
				},
			Change::Models(action) => text_recognition::change(action, self.commands.clone()),
			Change::TryCapture =>
				if self.commands.try_send(Command::Capture).is_ok() {
					self.dismiss_getting_started();
					h.close();
				},
			Change::DismissGuide => self.dismiss_getting_started(),
			#[cfg(debug_assertions)]
			Change::Layout(pane, height) => {
				if let Some(layout) = &mut self.preview_layout {
					layout.measured = Some((pane, height));
				}

				return;
			},
			Change::Language(index) => {
				if index == localization::selected() {
					return;
				}

				localization::select(index);

				self.state.message = None;

				h.window.setTitle(&NSString::from_str(t!("Settings")));

				let _ = self.commands.try_send(Command::LanguageChanged);
			},
			Change::Choice("updateMode", v) =>
				if let Some(u) = &self.updater {
					u.set_mode(match v {
						"off" => 0,
						"check" => 1,
						_ => 2,
					});
				},
			Change::Choice(PREFERENCE, engine) => {
				dashboard::bool_pref(PREFERENCE, engine == "paddle");
			},
			Change::Choice(key, v) => set(key, v),
			Change::Refresh => {},
			Change::Switch("login", on) => self.sync_login(h, Some(on)),
			Change::Switch(key, on) => dashboard::bool_pref(key, on),
			Change::Number(key, v) =>
				NSUserDefaults::standardUserDefaults().setDouble_forKey(v, &NSString::from_str(key)),
		}

		h.changed();
	}

	fn select_pane(&mut self, pane: Pane, h: &Host<Self>) {
		if pane == Pane::General {
			self.state.screen_access = ScreenAccess::read();
		}

		self.state.section = pane;
		self.state.recording = false;
		self.state.message = None;

		h.changed();
	}

	fn reset(&mut self, host: &Host<Self>) {
		let prefs = NSUserDefaults::standardUserDefaults();

		if self.state.section == Pane::Capture
			&& self.shortcuts.borrow_mut().bind(DEFAULT_HOTKEY).is_err()
		{
			self.state.message =
				Some(t!("The default shortcut is unavailable. Your shortcut is unchanged.").into());

			host.changed();

			return;
		}

		let keys: &[&str] = match self.state.section {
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

		if self.state.section == Pane::Capture {
			let _ = self.commands.try_send(Command::ShortcutsChanged);
		}

		self.state.message = None;

		host.changed();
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

impl Content for Settings {
	fn sync(&mut self, host: &Host<Self>) {
		if self.state.section == Pane::Output {
			self.state.wallpaper.load_if_selected(host);
		}

		self.state.revision += 1;
		self.state.chord = self.shortcuts.borrow().active_chord();
		self.state.shortcut_error = self.shortcuts.borrow().capture.err();
		self.state.updates = self.updater.as_ref().map(Updater::mode);
		self.state.operation = text_recognition::operation();

		self.ui.publish(self.state.clone());
	}
}

#[derive(Clone, PartialEq)]
struct Snapshot {
	revision: u64,
	section: Pane,
	getting_started: bool,
	screen_access: ScreenAccess,
	recording: bool,
	message: Option<String>,
	shortcut_error: Option<ShortcutError>,
	chord: Option<String>,
	example_timestamp: String,
	wallpaper: swatches::Wallpaper,
	updates: Option<&'static str>,
	login: Option<SMAppServiceStatus>,
	operation: Operation,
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
	existing: &mut Option<Rc<Host<Settings>>>,
	pane: Option<Pane>,
	force_guide: bool,
	shortcuts: Rc<RefCell<Shortcuts>>,
	commands: Sender<Command>,
	updater: Option<Updater>,
) {
	let guide =
		force_guide || pane.is_none_or(|pane| pane == Pane::General) && onboarding::pending();
	let focus = |host: &Host<Settings>| {
		let app = NSApplication::sharedApplication(host::main_thread());

		app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
		// Match NativeShell's focus() for an explicit Settings request. AppKit
		// can decline activate() while another window has the keyboard.
		#[allow(deprecated)]
		app.activateIgnoringOtherApps(true);
		host.window.makeKeyAndOrderFront(None);
	};

	if let Some(handle) = existing
		&& handle
			.call(|settings, h| {
				if guide {
					settings.show_getting_started(h);
				} else if let Some(pane) = pane {
					settings.select_pane(pane, h);
				}
			})
			.is_ok()
	{
		focus(handle);

		return;
	}

	let section = if guide { Pane::General } else { pane.unwrap_or_else(Pane::last_selected) };
	let handle = open_settings(shortcuts, commands.clone(), updater, section, guide);

	handle.notify_on_close(&commands);

	focus(&handle);

	*existing = Some(handle);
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
	shortcuts: Rc<RefCell<Shortcuts>>,
	commands: Sender<Command>,
	updater: Option<Updater>,
	section: Pane,
	guide: bool,
) -> Rc<Host<Settings>> {
	let native = window::create();
	let state = Snapshot {
		revision: 0,
		section,
		getting_started: guide,
		screen_access: ScreenAccess::read(),
		recording: false,
		message: None,
		shortcut_error: shortcuts.borrow().capture.err(),
		chord: shortcuts.borrow().active_chord(),
		example_timestamp: platform::filename_timestamp(),
		wallpaper: swatches::Wallpaper::default(),
		updates: updater.as_ref().map(Updater::mode),
		login: None,
		operation: text_recognition::operation(),
	};
	let (tx, rx) = async_channel::unbounded();
	let ui = Surface::new(
		(690, 430),
		false,
		state.clone(),
		|app| {
			widgets::register(app);
			sample::register(app);
			controls::register(app, tx.clone());
		},
		{
			let tx = tx.clone();

			move |state| dashboard::root(state, tx.clone())
		},
	);
	let view = ui.view();

	native.setContentView(Some(&view));

	window::place_buttons(&native);

	let host = Host::new(native, view, |h| Settings {
		commands,
		updater,
		shortcuts,
		state,
		ui,
		login_pending: false,
		_events: window::Events::install(h),
		#[cfg(debug_assertions)]
		preview_layout: None,
	});

	if section == Pane::Output {
		let _ = host.call(|_, h| h.changed());
	}

	host.run(async move |listener| {
		while let Ok(change) = rx.recv().await {
			if listener.call(|s, h| s.apply_control(change, h)).is_err() {
				break;
			}
		}
	})
	.detach();

	host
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
