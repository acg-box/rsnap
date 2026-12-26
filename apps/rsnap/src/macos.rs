//! AppKit handles the menu bar and system events. NSH hosts the Rust views.
#[macro_use]
mod localization;
mod capture;
mod center;
mod editor;
mod export;
mod foreground;
mod frame_effect;
mod hdr;
mod host;
mod hover;
mod identity;
mod login_item;
mod material;
mod ocr;
mod onboarding;
mod overlay;
mod platform;
mod scroll;
mod selection;
mod settings;
mod status;
mod stream;
mod surface;
mod updater;

pub(crate) use identity::production_launch;

use std::{cell::RefCell, env, rc::Rc};

use async_channel::{Receiver, Sender};
use color_eyre::eyre::{
	Error, {self},
};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use objc2::{
	DefinedClass as _, MainThreadMarker, MainThreadOnly,
	rc::Retained,
	runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSWorkspace};
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::{NSString, NSURL};

use host::Host;
use ocr::{ARGUMENT, paddle};
use overlay::{Overlay, Recovery};
use settings::{Pane, SelectionKeys, Settings, Shortcuts};
use status::StatusMenu;
use updater::Updater;

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind=MainThreadOnly]
	#[name = "RsnapAppDelegate"]
	#[ivars = Sender<Command>]
	struct AppDelegate;
	unsafe impl NSObjectProtocol for AppDelegate {}
	unsafe impl NSApplicationDelegate for AppDelegate {
		#[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
		fn reopen(&self, _: &NSApplication, has_visible_windows: bool) -> bool {
			handle_reopen(self.ivars(), has_visible_windows)
		}
	}
);

#[derive(Clone, Copy)]
enum Command {
	Hotkey(u32),
	Capture,
	Settings(Option<Pane>),
	GettingStarted,
	OpenFolder,
	ShortcutsChanged,
	LanguageChanged,
	ModelsChanged,
	WindowClosed,
	Update,
	Quit,
}

/// Runs the macOS menu-bar application on the main thread.
pub fn run() -> color_eyre::eyre::Result<()> {
	match env::args().nth(1).as_deref() {
		Some(ARGUMENT) => return ocr::worker(),
		Some("--paddle-ocr-models") => {
			return match env::args().nth(2).as_deref() {
				Some("install") => paddle::install(),
				Some("remove") => paddle::uninstall(),
				Some("status") => {
					println!("PaddleOCR installed: {}", paddle::installed());

					Ok(())
				},
				_ => Err(eyre::eyre!("Use install, remove, or status to manage PaddleOCR models.")),
			};
		},
		Some("--verify-local-install") => return identity::verify_local_install(),
		#[cfg(any(debug_assertions, feature = "hud-bench"))]
		Some("--verify-glass") => return material::verify::run(),
		#[cfg(feature = "hud-bench")]
		Some("--bench-hud-window") => return material::window_test::bench::run(),
		#[cfg(any(debug_assertions, feature = "hud-bench"))]
		Some("--verify-glass-window") => return material::window_test::run(),
		#[cfg(debug_assertions)]
		Some("--preview-settings") => return settings::preview::run(),
		Some("--verify-updater") => {
			let mtm = MainThreadMarker::new().expect("Application starts on the main thread");
			let _app = NSApplication::sharedApplication(mtm);

			Updater::load()
				.map_err(Error::msg)?
				.ok_or_else(|| eyre::eyre!("The application has no update feed."))?;

			return Ok(());
		},
		_ => {},
	}

	let new_installation = onboarding::new_installation();

	identity::migrate_preferences();
	// Check the first-launch defaults before AppKit and Sparkle store their own preferences.
	login_item::initialize();

	if new_installation {
		onboarding::set_pending(true);
	}

	let app = host::application();
	let (tx, rx) = async_channel::unbounded();
	let delegate: Retained<AppDelegate> = unsafe {
		objc2::msg_send![super(AppDelegate::alloc(host::main_thread()).set_ivars(tx.clone())), init]
	};

	app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

	status::install_app_menus();

	start(tx, rx)?;

	app.run();

	Ok(())
}

fn handle_reopen(commands: &Sender<Command>, has_visible_windows: bool) -> bool {
	// Let AppKit restore the front window, which can be Sparkle's update dialog.
	if has_visible_windows {
		return true;
	}

	let _ = commands.try_send(Command::Settings(None));

	false
}

fn start(tx: Sender<Command>, rx: Receiver<Command>) -> color_eyre::eyre::Result<()> {
	foreground::register_fonts()?;

	let updater = Updater::load().unwrap_or_else(|error| {
		tracing::warn!(%error, "Updater unavailable");

		None
	});
	let shortcuts = Rc::new(RefCell::new(Shortcuts::new()?));
	let tray = StatusMenu::new(tx.clone(), updater.is_some(), &shortcuts.borrow())?;

	listen_for_hotkeys(tx.clone());

	host::on_main(async move {
		let mut overlay: Option<Rc<Host<Overlay>>> = None;
		let mut preferences: Option<Rc<Host<Settings>>> = None;

		while let Ok(mut command) = rx.recv().await {
			if let Command::Hotkey(id) = command {
				if let Some(event) = SelectionKeys::event(id) {
					if let Some(w) = &overlay {
						let _ = w.call(|overlay, host| overlay.selection_key(event, host));
					}

					continue;
				}

				if preferences.as_ref().is_some_and(|w| {
					w.call(|settings, host| settings.record_registered(id, host)).unwrap_or(false)
				}) {
					continue;
				}

				let Some(action) = shortcuts.borrow().action(id) else {
					continue;
				};

				command = action;
			}

			if matches!(command, Command::Capture) {
				if overlay
					.as_ref()
					.is_some_and(|w| w.call(Overlay::resume_capture).unwrap_or(false))
				{
					continue;
				}
				if !CGPreflightScreenCaptureAccess() {
					command = Command::Settings(Some(Pane::General));
				}
			}

			match command {
				Command::Hotkey(_) => unreachable!(),
				Command::WindowClosed => {
					// A new capture may already have replaced the window that closed.
					overlay.take_if(|host| host.is_closed());
					preferences.take_if(|host| host.is_closed());
				},
				Command::Quit => {
					NSApplication::sharedApplication(host::main_thread()).terminate(None);

					break;
				},
				Command::ShortcutsChanged => tray.refresh(&shortcuts.borrow()),
				Command::LanguageChanged => tray.update_language(),
				Command::ModelsChanged =>
					if let Some(settings) = &preferences {
						let _ = settings.call(|_, h| h.changed());
					},
				Command::OpenFolder =>
					if let Ok(dir) = platform::output_directory() {
						NSWorkspace::sharedWorkspace().openURL(
							&NSURL::fileURLWithPath_isDirectory(
								&NSString::from_str(&dir.to_string_lossy()),
								true,
							),
						);
					},
				Command::Update =>
					if let Some(u) = &updater {
						u.check();
					},
				Command::Settings(_) | Command::GettingStarted => {
					let pane = if let Command::Settings(pane) = command { pane } else { None };

					settings::show(
						&mut preferences,
						pane,
						matches!(command, Command::GettingStarted),
						shortcuts.clone(),
						tx.clone(),
						updater.clone(),
					);
				},
				Command::Capture => match acquire_overlay(&shortcuts).await {
					Ok(w) => {
						tray.show_capture_error(None);
						w.notify_on_close(&tx);

						overlay = Some(w);
					},
					Err(e) => {
						tracing::warn!(error = %e, "Cannot open the capture overlay");

						tray.show_capture_error(Some(&e));
					},
				},
			}
		}
	})
	.detach();

	Ok(())
}

fn listen_for_hotkeys(tx: Sender<Command>) {
	GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
		if e.state == HotKeyState::Pressed {
			let _ = tx.try_send(Command::Hotkey(e.id));
		}
	}));

	if platform::capture_events_to_stdout() {
		println!("rsnap.capture_events.ready");
	}
}

async fn acquire_overlay(shortcuts: &Rc<RefCell<Shortcuts>>) -> Result<Rc<Host<Overlay>>, String> {
	let previous = NSWorkspace::sharedWorkspace().frontmostApplication();
	let capture_error = |e: String| {
		tracing::warn!(%e, "Screen capture failed");

		t!("Could not read the screen. Try taking another screenshot.").to_owned()
	};
	let (frame, prepare) = capture::begin_selection(
		MainThreadMarker::new().expect("capture starts on the main thread"),
	)
	.map_err(capture_error)?;
	let handle = overlay::open(frame, previous)?;
	// Leave the source app's keyboard and transient menus alone until the still is ready.
	let prepared = prepare.await.map_err(capture_error)?;

	if handle.window.screen().and_then(|screen| capture::display_id(&screen))
		!= Some(prepared.monitor.id)
	{
		return Err(t!("The selected display disconnected.").to_owned());
	}

	let keys = SelectionKeys::register(shortcuts)?;
	let recovery = Recovery::arm().map_err(|e| {
		tracing::warn!(%e, "Screenshot recovery unavailable");

		t!("Could not open the screenshot window. Try again.").to_owned()
	})?;

	handle
		.call(|overlay, host| {
			overlay.prepare_selection(prepared, Some((keys, recovery)));

			platform::configure_overlay(&host.window, &host.view);

			overlay.present(host)?;
			overlay.listen(host);

			Ok::<_, String>(())
		})
		.map_err(|_| t!("The capture window was closed.").to_owned())??;

	Ok(handle)
}

#[cfg(test)]
mod tests {
	use crate::macos::{self, Command};

	#[test]
	fn reopening_preserves_the_front_window_and_opens_settings_when_none_is_visible() {
		let (tx, rx) = async_channel::unbounded();

		assert!(macos::handle_reopen(&tx, true));
		assert!(rx.is_empty());
		assert!(!macos::handle_reopen(&tx, false));
		assert!(matches!(rx.try_recv(), Ok(Command::Settings(None))));
	}
}
