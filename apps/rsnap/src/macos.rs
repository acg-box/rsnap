//! GPUI owns the event loop. macOS delivers system events and capture frames.
#[macro_use]
mod localization;
mod capture;
mod center;
mod editor;
mod export;
mod foreground;
mod frame_effect;
mod hdr;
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
mod updater;

pub(crate) use identity::production_launch;

use std::cell::RefCell;
use std::env;
use std::rc::Rc;

use async_channel::Receiver;
use async_channel::Sender;
use color_eyre::eyre::Error;
use color_eyre::eyre::{self};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use gpui::AsyncApp;
use gpui::{
	App, AppContext as _, Bounds, WindowBackgroundAppearance, WindowBounds, WindowHandle,
	WindowKind, WindowOptions,
};
use objc2::MainThreadMarker;
use objc2::Message;
use objc2_app_kit::NSWorkspace;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::NSString;
use objc2_foundation::NSURL;

use capture::StreamPurpose;
use ocr::{ARGUMENT, paddle};
use overlay::Overlay;
use overlay::Recovery;
use settings::Settings;
use settings::{Pane, QuickEscape, Shortcuts};
use status::StatusMenu;
use updater::Updater;

#[derive(Clone, Copy)]
enum Command {
	Hotkey(u32),
	Capture,
	Quick,
	Settings(Option<Pane>),
	GettingStarted,
	OpenFolder,
	ShortcutsChanged,
	LanguageChanged,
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

	let app = gpui_platform::application();
	let (tx, rx) = async_channel::unbounded();
	let reopen = tx.clone();

	app.on_reopen(move |_| {
		let _ = reopen.try_send(Command::Settings(None));
	});
	app.run(move |cx| {
		let mtm = MainThreadMarker::new().expect("GPUI runs on the main thread");
		let app = NSApplication::sharedApplication(mtm);

		app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

		status::install_app_menus(cx);

		if let Err(error) = start(cx, tx, rx) {
			tracing::error!(%error, "Cannot start Rsnap");

			eprintln!("Cannot start Rsnap: {error}");

			cx.quit();
		}
	});

	Ok(())
}

fn start(cx: &mut App, tx: Sender<Command>, rx: Receiver<Command>) -> color_eyre::eyre::Result<()> {
	foreground::register_fonts()?;

	let updater = Updater::load().unwrap_or_else(|error| {
		tracing::warn!(%error,"Updater unavailable");

		None
	});
	let shortcuts = Rc::new(RefCell::new(Shortcuts::new()?));
	let tray = StatusMenu::new(tx.clone(), updater.is_some(), &shortcuts.borrow())?;

	listen_for_hotkeys(tx.clone());

	cx.spawn(async move |cx| {
		let mut overlay: Option<WindowHandle<Overlay>> = None;
		let mut preferences: Option<WindowHandle<Settings>> = None;

		while let Ok(mut command) = rx.recv().await {
			if let Command::Hotkey(id) = command {
				if QuickEscape::matches(id) {
					if let Some(w) = overlay {
						let _ = w.update(cx, |overlay, w, cx| overlay.cancel_quick(w, cx));
					}

					continue;
				}
				if preferences.is_some_and(|w| {
					w.update(cx, |settings, _, cx| settings.record_registered(id, cx))
						.unwrap_or(false)
				}) {
					continue;
				}

				let Some(action) = shortcuts.borrow().action(id) else {
					continue;
				};

				command = action;
			}

			if matches!(command, Command::Capture | Command::Quick) {
				if overlay.is_some_and(|w| {
					w.update(cx, |overlay, window, _| {
						if matches!(command, Command::Quick) {
							overlay.dismiss_quick(window);
						}
					})
					.is_ok()
				}) {
					continue;
				}
				if !CGPreflightScreenCaptureAccess() {
					command = Command::Settings(Some(Pane::General));
				}
			}

			match command {
				Command::Hotkey(_) => unreachable!(),
				Command::Quit => {
					cx.update(|cx| cx.quit());

					break;
				},
				Command::ShortcutsChanged => tray.refresh(&shortcuts.borrow()),
				Command::LanguageChanged => cx.update(|cx| tray.update_language(cx)),
				Command::OpenFolder => {
					if let Ok(dir) = platform::output_directory() {
						NSWorkspace::sharedWorkspace().openURL(
							&NSURL::fileURLWithPath_isDirectory(
								&NSString::from_str(&dir.to_string_lossy()),
								true,
							),
						);
					}
				},
				Command::Update => {
					if let Some(u) = &updater {
						u.check();
					}
				},
				Command::Settings(_) | Command::GettingStarted => {
					let pane = if let Command::Settings(pane) = command { pane } else { None };

					cx.update(|cx| {
						settings::show(
							cx,
							&mut preferences,
							pane,
							matches!(command, Command::GettingStarted),
							shortcuts.clone(),
							tx.clone(),
							updater.clone(),
						)
					});
				},
				Command::Capture | Command::Quick => {
					let quick = matches!(command, Command::Quick);
					let result = acquire_overlay(quick, &shortcuts, cx).await;

					match result {
						Ok(w) => {
							tray.show_capture_error(None);

							overlay = Some(w);
						},
						Err(e) => {
							tracing::warn!(error=%e,"Cannot open the capture overlay");

							tray.show_capture_error(Some(&e));
						},
					}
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

async fn acquire_overlay(
	quick: bool,
	shortcuts: &Rc<RefCell<Shortcuts>>,
	cx: &mut AsyncApp,
) -> std::result::Result<WindowHandle<Overlay>, String> {
	let window_error = |e| {
		tracing::warn!(%e, "Capture window unavailable");

		t!("Could not open the screenshot window. Try again.").to_owned()
	};
	let previous = NSWorkspace::sharedWorkspace().frontmostApplication();
	let capture_error = |e: String| {
		tracing::warn!(%e, "Screen capture failed");

		t!("Could not read the screen. Try taking another screenshot.").to_owned()
	};
	let (frame, prepare) = capture::begin_selection(
		quick,
		MainThreadMarker::new().expect("capture starts on the main thread"),
	)
	.map_err(capture_error)?;
	let handle = cx.update(|cx| {
		let display = cx
			.displays()
			.into_iter()
			.find(|d| u64::from(d.id()) == u64::from(frame.monitor.id))
			.ok_or_else(|| t!("The selected display disconnected.").to_owned())?;
		let bounds = Bounds::new(
			Default::default(),
			gpui::size(gpui::px(frame.monitor.width as f32), gpui::px(frame.monitor.height as f32)),
		);
		let options = WindowOptions {
			display_id: Some(display.id()),
			window_bounds: Some(WindowBounds::Windowed(bounds)),
			titlebar: None,
			kind: WindowKind::PopUp,
			is_movable: false,
			is_resizable: false,
			is_minimizable: false,
			focus: false,
			show: false,
			window_background: WindowBackgroundAppearance::Transparent,
			..Default::default()
		};

		cx.open_window(options, |w, cx| cx.new(|cx| Overlay::new(frame, quick, previous, w, cx)))
			.map_err(window_error)
	})?;
	let (native, surface) = handle
		.update(cx, |overlay, w, cx| {
			if !quick {
				overlay.start_live_samples(StreamPurpose::DirectPointer, w, cx);
			}

			let view = platform::native_view(w)?;

			Some((view.window()?, Message::retain(view)))
		})
		.map_err(window_error)?
		.ok_or_else(|| t!("The capture window was closed."))?;
	// Keep the window unordered and the global Escape key free until pixels and
	// targets are ready. This also leaves transient menus in the snapshot.
	let prepared = prepare.await.map_err(capture_error).and_then(|frame| {
		if native.screen().and_then(|s| capture::display_id(&s)) != Some(frame.monitor.id) {
			return Err(t!("The selected display disconnected.").to_owned());
		}

		let escape = quick.then(|| QuickEscape::register(shortcuts)).transpose().map_err(|e| {
			tracing::warn!(%e, "Quick selection Escape shortcut unavailable");

			t!("Quick Screenshot could not use Esc. Try New Screenshot.").to_owned()
		})?;
		let recovery = quick.then(Recovery::arm).transpose().map_err(|e| {
			tracing::warn!(%e, "Quick Screenshot recovery unavailable");

			t!("Could not start Quick Screenshot. Try again.").to_owned()
		})?;

		Ok((frame, escape.zip(recovery)))
	});
	let (frame, quick_session) = prepared.inspect_err(|_| {
		let _ = handle.update(cx, |_, window, _| window.remove_window());
	})?;

	handle
		.update(cx, |overlay, _, _| overlay.prepare_selection(frame, quick_session))
		.map_err(window_error)?;

	// AppKit reports a resize and move synchronously. GPUI must be able to receive both.
	platform::configure_overlay(&native, &surface, quick);

	handle
		.update(cx, |overlay, window, cx| {
			overlay.present(window, cx);

			overlay.listen(window, cx)
		})
		.map_err(window_error)?;

	Ok(handle)
}
