//! Capture the actual preferences window without registering shortcuts or taking focus.
use std::time::Instant;
use std::{
	cell::RefCell,
	env, fs,
	path::PathBuf,
	process::{self, Command},
	rc::Rc,
	time::Duration,
};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use global_hotkey::GlobalHotKeyManager;
use gpui::AsyncApp;
use gpui::WindowHandle;
use objc2::MainThreadMarker;
use objc2_app_kit::{
	NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
	NSApplication, NSApplicationActivationPolicy, NSView, NSWindowStyleMask,
};

use crate::macos::updater::Updater;
use crate::macos::{
	platform,
	settings::{self, BINDINGS, Pane, Settings, Shortcuts},
};

pub(in crate::macos) fn run() -> Result<()> {
	let dir = env::args_os().nth(2).map(PathBuf::from).ok_or_eyre("Pass an output directory")?;

	fs::create_dir_all(&dir)?;

	gpui_platform::application().run(move |cx| {
		let app = NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"));

		app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

		cx.spawn(async move |cx| {
			let result: Result<()> = async {
				let keys = Rc::new(RefCell::new(Shortcuts {
					manager: GlobalHotKeyManager::new()?,
					keys: BINDINGS.map(|(name, default, _)| {
						Shortcuts::parse(&settings::stored(name, default))
					}),
				}));
				let (tx, _rx) = async_channel::unbounded();
				let updater = Updater::load().map_err(Error::msg)?;
				let h = cx
					.update(|cx| {
						settings::open_settings(cx, keys, tx, updater, Pane::Capture, false)
					})
					.map_err(Error::msg)?;
				let native = h
					.update(cx, |_, w, _| platform::native_view(w).and_then(NSView::window))
					.map_err(Error::msg)?
					.ok_or_eyre("Missing settings window")?;

				eyre::ensure!(
					native.isOpaque() && !native.styleMask().contains(NSWindowStyleMask::Resizable),
					"Settings must be opaque and have a fixed size"
				);
				eyre::ensure!(
					native
						.standardWindowButton(objc2_app_kit::NSWindowButton::ZoomButton)
						.is_none_or(|b| !b.isEnabled()),
					"Settings has an enabled zoom button"
				);

				let frame = native.frame().size;

				println!("Settings window: {} x {} pt", frame.width, frame.height);

				native.setIgnoresMouseEvents(true);
				native.orderBack(None);

				for (theme, name) in [
					("light", unsafe { NSAppearanceNameAqua }),
					("dark", unsafe { NSAppearanceNameDarkAqua }),
				] {
					let appearance = NSAppearance::appearanceNamed(name);

					native.setAppearance(appearance.as_deref());

					for pane in Pane::ALL {
						h.update(cx, |view, _, cx| {
							view.select_pane(pane, cx);
						})
						.map_err(Error::msg)?;

						settle(h, cx, pane).await?;

						let path =
							dir.join(format!("{theme}-{}.png", pane.title().to_ascii_lowercase()));
						let status = Command::new("/usr/sbin/screencapture")
							.args(["-x", "-o", "-l", &native.windowNumber().to_string()])
							.arg(path)
							.status()?;

						eyre::ensure!(
							status.success() && !native.isKeyWindow(),
							"Could not record the background settings window"
						);
					}
				}

				Ok(())
			}
			.await;

			if let Err(e) = result {
				eprintln!("{e:#}");

				process::exit(1);
			}

			cx.update(|cx| cx.quit());
		})
		.detach();
	});

	Ok(())
}

async fn settle(h: WindowHandle<Settings>, cx: &mut AsyncApp, pane: Pane) -> Result<()> {
	let exec = cx.background_executor().clone();
	let layer = h
		.update(cx, |_, w, _| platform::native_view(w).and_then(NSView::layer))
		.map_err(Error::msg)?
		.ok_or_eyre("Missing window surface")?;

	layer.setNeedsDisplay();
	layer.displayIfNeeded();

	let deadline = Instant::now() + Duration::from_secs(4);
	let mut presented = false;

	loop {
		exec.timer(Duration::from_millis(20)).await;

		let settled = h
			.update(cx, |s, _, cx| {
				let ready = !s.motion.moving();

				cx.notify();

				ready
			})
			.map_err(Error::msg)?;

		layer.setNeedsDisplay();
		layer.displayIfNeeded();

		if settled && presented {
			break;
		}

		presented = settled;

		eyre::ensure!(
			std::time::Instant::now() < deadline,
			"Settings preview did not settle on {}",
			pane.title()
		);
	}

	Ok(())
}
