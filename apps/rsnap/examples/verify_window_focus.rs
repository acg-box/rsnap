//! Run with `cargo run --locked -p rsnap --example verify_window_focus` on macOS.
#[cfg(target_os = "macos")]
mod probe {
	use gpui::{
		App, AppContext as _, EmptyView, MouseMoveEvent, PlatformInput, WindowHandle,
		WindowOptions, point, px,
	};
	use objc2::{MainThreadMarker, rc::Retained};
	use objc2_app_kit::{
		NSApplication, NSApplicationActivationPolicy, NSView, NSWindow,
		NSWindowDidBecomeKeyNotification,
	};
	use objc2_foundation::NSNotification;
	use raw_window_handle::{HasWindowHandle, RawWindowHandle};
	use std::{
		io::{self, Write as _},
		process::{self, Command, ExitCode},
		thread,
		time::{Duration, Instant},
	};

	pub fn run() -> io::Result<ExitCode> {
		if std::env::args().nth(1).as_deref() == Some("--child") {
			child();
		}

		let mut app = Command::new(std::env::current_exe()?).arg("--child").spawn()?;
		let deadline = Instant::now() + Duration::from_secs(6);

		loop {
			if let Some(status) = app.try_wait()? {
				return Ok(if status.success() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
			}

			if Instant::now() >= deadline {
				app.kill()?;
				app.wait()?;

				eprintln!("The hidden GPUI process stopped responding.");

				return Ok(ExitCode::FAILURE);
			}

			thread::sleep(Duration::from_millis(20));
		}
	}

	fn open(cx: &mut App) -> (WindowHandle<EmptyView>, Retained<NSWindow>) {
		let options = WindowOptions { show: false, focus: false, ..Default::default() };
		let handle =
			cx.open_window(options, |_, cx| cx.new(|_| EmptyView)).expect("Open hidden window");
		let native = handle
			.update(cx, |_, window, _| {
				let raw = HasWindowHandle::window_handle(window).expect("Native handle").as_raw();
				let RawWindowHandle::AppKit(raw) = raw else { panic!("Expected an AppKit view") };
				// GPUI owns the view. Retain the native window while the callback runs.
				let view = unsafe { raw.ns_view.cast::<NSView>().as_ref() };

				view.window().expect("Attached native window")
			})
			.expect("GPUI window");

		(handle, native)
	}

	fn inactive(app: &NSApplication, windows: &[Retained<NSWindow>]) -> bool {
		!app.isActive() && windows.iter().all(|w| !w.isKeyWindow() && !w.isVisible())
	}

	fn exercise(cx: &mut App) {
		let app =
			NSApplication::sharedApplication(MainThreadMarker::new().expect("AppKit main thread"));

		app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);

		let (_, first) = open(cx);
		let (next, second) = open(cx);
		let windows = [first, second];

		assert!(inactive(&app, &windows));
		// AppKit can notify an inactive window when another window opens.
		// resignKeyWindow synchronously sends a second notification to GPUI.
		println!("Sending the key notification with both windows hidden.");

		io::stdout().flush().expect("Flush probe progress");

		let notification = unsafe {
			NSNotification::notificationWithName_object(
				NSWindowDidBecomeKeyNotification,
				Some(&windows[0]),
			)
		};
		let delegate = windows[0].delegate().expect("GPUI window delegate");
		let _: () = unsafe { objc2::msg_send![&*delegate,windowDidBecomeKey:&*notification] };

		cx.defer(move |cx| {
			next.update(cx, |_, window, cx| {
				let marker = point(px(13.), px(17.));

				window.dispatch_event(
					PlatformInput::MouseMove(MouseMoveEvent {
						position: marker,
						..Default::default()
					}),
					cx,
				);

				assert_eq!(window.mouse_position(), marker);
			})
			.expect("Dispatch to second window");

			assert!(inactive(&app, &windows));
			println!("Processed the next local mouse event with both windows hidden.");

			process::exit(0);
		});
	}

	fn child() {
		gpui_platform::application().run(exercise);

		panic!("Application exited before processing input");
	}
}
#[cfg(target_os = "macos")]
fn main() -> std::io::Result<std::process::ExitCode> {
	probe::run()
}
#[cfg(not(target_os = "macos"))]
fn main() {
	eprintln!("This window focus check requires macOS.");
}
