#[cfg(debug_assertions)]
pub(super) mod preview;

mod controls;
mod dashboard;
mod motion;
mod segments;
mod swatches;
mod widgets;

pub(super) use dashboard::Pane;

use std::{cell::RefCell, rc::Rc};

use async_channel::Sender;
use block2::RcBlock;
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
use crate::macos::{Command, platform};
use controls::Controls;
use motion::Motion;
use rsnap_capture_core::PngCompression;
use swatches::Swatches;

pub(super) const FORMAT_KEY: &str = "screenshotFormat";
pub(super) const PNG_COMPRESSION_KEY: &str = "pngCompression";
const BINDINGS: [(&str, &str, Command); 2] = [
	("captureHotkey", "Option-X", Command::Capture),
	("quickScreenshotHotkey", "Option-Shift-X", Command::Quick),
];

pub(super) struct Shortcuts {
	manager: GlobalHotKeyManager,
	keys: [Option<HotKey>; 2],
}
impl Shortcuts {
	pub fn new() -> color_eyre::eyre::Result<Self> {
		let mut shortcuts = Self { manager: GlobalHotKeyManager::new()?, keys: [None; 2] };

		for (index, (key, default, _)) in BINDINGS.iter().enumerate() {
			let value = platform::preference(key).unwrap_or_else(|| default.to_string());

			if let Err(error) = shortcuts.bind(index, &value) {
				tracing::warn!(%error, %value,"Cannot register global shortcut");
			}
		}

		Ok(shortcuts)
	}
	fn bind(&mut self, index: usize, value: &str) -> color_eyre::eyre::Result<()> {
		let key: HotKey = value.replace('-', "+").parse()?;

		if self.keys[index] == Some(key) {
			return Ok(());
		}

		self.manager.register(key)?;

		if let Some(old) = self.keys[index]
			&& let Err(e) = self.manager.unregister(old)
		{
			let _ = self.manager.unregister(key);

			return Err(e.into());
		}

		self.keys[index] = Some(key);

		Ok(())
	}
	pub fn action(&self, id: u32) -> Option<Command> {
		self.keys.iter().position(|key| key.is_some_and(|k| k.id() == id)).map(|i| BINDINGS[i].2)
	}
}

/// Quick selection keeps the front application active, so its NSWindow cannot receive Escape.
pub(super) struct QuickEscape(Rc<RefCell<Shortcuts>>);
impl QuickEscape {
	fn key() -> HotKey {
		HotKey::new(None, Code::Escape)
	}
	pub fn matches(id: u32) -> bool {
		Self::key().id() == id
	}
	pub fn register(shortcuts: &Rc<RefCell<Shortcuts>>) -> color_eyre::eyre::Result<Self> {
		shortcuts.borrow().manager.register(Self::key())?;

		Ok(Self(shortcuts.clone()))
	}
}

impl Drop for QuickEscape {
	fn drop(&mut self) {
		if let Err(error) = self.0.borrow().manager.unregister(Self::key()) {
			tracing::warn!(%error,"Cannot release the quick selection Escape shortcut");
		}
	}
}

pub(super) struct Settings {
	commands: Sender<Command>,
	updater: Option<Updater>,
	shortcuts: Rc<RefCell<Shortcuts>>,
	recording: Option<usize>,
	focus: FocusHandle,
	message: Option<String>,
	section: Pane,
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
	fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
		let k = &e.keystroke;
		let Some(index) = self.recording else {
			if k.modifiers.platform && k.key == "w" {
				w.remove_window();
			}

			return;
		};

		if k.key == "escape" {
			self.recording = None;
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

				self.message = Some("Include ⌘, ⌥, ⌃ or ⇧.".into());
			} else {
				parts.push(k.key.to_uppercase());

				let value = parts.join("-");

				match self.shortcuts.borrow_mut().bind(index, &value) {
					Ok(()) => {
						self.recording = None;

						set(BINDINGS[index].0, &value);

						let _ = self.commands.try_send(Command::ShortcutsChanged);

						self.message = None;
					},
					Err(e) => {
						tracing::warn!(%e, "Could not register screenshot shortcut");

						self.message = Some("This shortcut is unavailable. Choose another.".into());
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
			panel.setPrompt(Some(&NSString::from_str("Choose Folder")));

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

pub(super) fn show(
	cx: &mut App,
	existing: &mut Option<WindowHandle<Settings>>,
	pane: Option<Pane>,
	shortcuts: Rc<RefCell<Shortcuts>>,
	commands: Sender<Command>,
	updater: Option<Updater>,
) {
	if let Some(handle) = existing
		&& handle
			.update(cx, |settings, w, cx| {
				if let Some(pane) = pane {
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

	match open_settings(
		cx,
		shortcuts,
		commands,
		updater,
		pane.unwrap_or_else(Pane::last_selected),
		true,
	) {
		Ok(handle) => *existing = Some(handle),
		Err(e) => tracing::error!(%e,"Cannot open settings"),
	}

	cx.activate(true);
}

fn open_settings(
	cx: &mut App,
	shortcuts: Rc<RefCell<Shortcuts>>,
	commands: Sender<Command>,
	updater: Option<Updater>,
	section: Pane,
	front: bool,
) -> gpui::Result<WindowHandle<Settings>> {
	let bounds = Bounds::centered(None, gpui::size(gpui::px(690.), gpui::px(380.)), cx);

	cx.open_window(
		WindowOptions {
			focus: front,
			show: front,
			is_resizable: false,
			window_background: WindowBackgroundAppearance::Opaque,
			titlebar: Some(TitlebarOptions {
				title: Some("Settings".into()),
				appears_transparent: true,
				traffic_light_position: Some(gpui::point(gpui::px(13.), gpui::px(13.))),
			}),
			window_bounds: Some(WindowBounds::Windowed(bounds)),
			..Default::default()
		},
		|w, cx| {
			w.set_window_title("Settings");

			cx.new(|cx| {
				let focus = cx.focus_handle();
				let (tx, rx) = async_channel::unbounded();

				cx.spawn(async move |this, cx| {
					while let Ok(change) = rx.recv().await {
						if this
							.update(cx, |s: &mut Settings, cx| s.apply_control(change, cx))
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
							settings.screen_access = dashboard::ScreenAccess::read();
						}

						matches!(settings.section, Pane::General | Pane::About)
					} else if settings.recording.take().is_some() {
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
					recording: None,
					focus,
					message: None,
					section,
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
