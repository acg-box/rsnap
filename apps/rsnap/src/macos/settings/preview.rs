//! Capture the actual preferences window without registering shortcuts or taking focus.
use std::{
	cell::RefCell,
	env, fs,
	path::{Path, PathBuf},
	process::Command,
	rc::Rc,
	time::{Duration, Instant},
};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use global_hotkey::GlobalHotKeyManager;
use nsh_core::platform::Appearance;
use objc2_app_kit::{
	NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
	NSWindowStyleMask,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use smol::Timer;

use crate::macos::{
	host::{self, Host},
	settings::{
		self, CAPTURE_KEY, DEFAULT_HOTKEY, Pane, Settings, Shortcuts, dashboard::ScreenAccess,
	},
	updater::Updater,
};

pub(super) struct Layout {
	pub(super) measured: Option<(Pane, f32)>,
}

pub(in crate::macos) fn run() -> Result<()> {
	let dir = env::args_os().nth(2).map(PathBuf::from).ok_or_eyre("Pass an output directory")?;
	let guide = env::args_os().skip(3).any(|arg| arg == "--getting-started");
	let login_status = env::args_os()
		.skip(3)
		.any(|arg| arg == "--login-approval")
		.then_some(SMAppServiceStatus::RequiresApproval);

	fs::create_dir_all(&dir)?;

	host::run_probe(async move {
		let keys = Rc::new(RefCell::new(Shortcuts {
			manager: GlobalHotKeyManager::new()?,
			capture: Shortcuts::parse(&settings::stored(CAPTURE_KEY, DEFAULT_HOTKEY)),
		}));
		let (tx, _rx) = async_channel::unbounded();
		let updater = Updater::load().map_err(Error::msg)?;
		let login = match login_status {
			Some(status) => status,
			None => smol::unblock(|| unsafe { SMAppService::mainAppService().status() }).await,
		};
		let handle = settings::open_settings(keys, tx, updater, Pane::Capture, false);
		let native = &handle.window;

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

		handle
			.call(|view, h| {
				view.preview_layout = Some(Layout { measured: None });
				view.state.login = Some(login);

				h.changed();
			})
			.map_err(Error::msg)?;

		println!("Settings window: {} x {} pt", frame.width, frame.height);

		native.setIgnoresMouseEvents(true);
		native.orderBack(None);

		capture_pages(&handle, &dir, guide).await
	})
}

async fn capture_pages(h: &Host<Settings>, dir: &Path, guide: bool) -> Result<()> {
	let native = &h.window;
	let captures = if guide {
		vec![
			(
				Pane::General,
				Some(ScreenAccess::Required),
				"getting-started-needs-permission".into(),
			),
			(Pane::General, Some(ScreenAccess::Allowed), "getting-started-access-ready".into()),
		]
	} else {
		Pane::ALL.into_iter().map(|pane| (pane, None, pane.key().to_ascii_lowercase())).collect()
	};

	for (theme, name, scheme) in [
		("light", unsafe { NSAppearanceNameAqua }, Appearance::Light),
		("dark", unsafe { NSAppearanceNameDarkAqua }, Appearance::Dark),
	] {
		let appearance = NSAppearance::appearanceNamed(name);

		native.setAppearance(appearance.as_deref());

		for (pane, access, name) in &captures {
			h.call(|view, h| {
				view.ui.app.set_appearance(scheme);

				if let Some(access) = access {
					view.show_getting_started(h);

					view.state.screen_access = *access;
				} else {
					view.select_pane(*pane, h);
				}
			})
			.map_err(Error::msg)?;

			let height = settle(h, *pane).await?;
			let viewport = h.view.bounds().size.height as f32;

			println!("{theme}-{name}: {height} / {viewport} available");

			eyre::ensure!(height <= viewport, "{theme}-{name} can scroll by {}", height - viewport);

			let status = Command::new("/usr/sbin/screencapture")
				.args(["-x", "-o", "-l", &native.windowNumber().to_string()])
				.arg(dir.join(format!("{theme}-{name}.png")))
				.status()?;

			eyre::ensure!(
				status.success() && !native.isKeyWindow(),
				"Could not record the background settings window (capture {status}, key={})",
				native.isKeyWindow()
			);
		}
	}

	Ok(())
}

async fn settle(h: &Host<Settings>, pane: Pane) -> Result<f32> {
	// Wait for a layout on the engine and the 160 ms page transition on AppKit.
	let deadline = Instant::now() + Duration::from_secs(4);

	loop {
		if let Some((actual, height)) =
			h.call(|s, _| s.preview_layout.as_ref()?.measured).map_err(Error::msg)?
			&& actual == pane
			&& height > 0.
		{
			// The engine can spend the first few frames preparing fonts and icons.
			// The transition starts when the new page reaches the window.
			Timer::after(Duration::from_millis(270)).await;

			// An in-place change (for example, a permission grant) can reflow this pane.
			if let Some((current, settled)) =
				h.call(|s, _| s.preview_layout.as_ref()?.measured).map_err(Error::msg)?
				&& current == pane
				&& settled > 0.
			{
				return Ok(settled);
			}
		}

		eyre::ensure!(
			Instant::now() < deadline,
			"Settings preview did not settle on {}",
			pane.key()
		);

		Timer::after(Duration::from_millis(20)).await;
	}
}
