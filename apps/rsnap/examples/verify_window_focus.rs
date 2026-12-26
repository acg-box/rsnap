//! Run with `cargo run --locked -p rsnap --example verify_window_focus` on macOS.
#[cfg(target_os = "macos")]
mod probe {
	use nsh_core::prelude::{
		Component, Interactive, IntoElement, MouseEvent, NoEvent, Scope, Styled, view,
	};
	use nsh_platform_macos::{AppOptions, AppView, Root};
	use objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained};
	use objc2_app_kit::{
		NSAccessibility as _, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
		NSEvent, NSEventModifierFlags, NSEventType, NSTrackingAreaOptions, NSView, NSWindow,
		NSWindowDidBecomeKeyNotification, NSWindowStyleMask,
	};
	use objc2_foundation::{
		NSDate, NSNotificationCenter, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize,
	};
	use std::{
		io::{self, Write as _},
		process::{Command, ExitCode},
		rc::Rc,
		sync::atomic::{AtomicBool, Ordering},
		thread,
		time::{Duration, Instant},
	};

	static RECEIVED: AtomicBool = AtomicBool::new(false);

	struct Target;
	impl Component for Target {
		type Event = NoEvent;
		type Props = ();

		fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
			view().test_id("probe-target").size_full().on_mouse_move(|event: &MouseEvent| {
				if event.position.x.0 == 13. && event.position.y.0 == 17. {
					RECEIVED.store(true, Ordering::Release);
				}
			})
		}
	}

	pub fn run() -> io::Result<ExitCode> {
		if std::env::args().nth(1).as_deref() == Some("--child") {
			child();

			return Ok(ExitCode::SUCCESS);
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

				eprintln!("The hidden NSH process stopped responding.");

				return Ok(ExitCode::FAILURE);
			}

			thread::sleep(Duration::from_millis(20));
		}
	}

	fn open(mtm: MainThreadMarker) -> (Rc<AppView>, Retained<NSWindow>) {
		let frame = NSRect::new(NSPoint::ZERO, NSSize::new(240., 160.));
		let window = unsafe {
			NSWindow::initWithContentRect_styleMask_backing_defer(
				NSWindow::alloc(mtm),
				frame,
				NSWindowStyleMask::Titled,
				NSBackingStoreType::Buffered,
				false,
			)
		};

		unsafe { window.setReleasedWhenClosed(false) };

		let app = AppView::new(mtm, AppOptions { size: (240, 160), ..Default::default() });

		window.setContentView(Some(&app.view()));
		app.load(Root::of::<Target>().into());

		(app, window)
	}

	fn tracking_view(view: &NSView) -> Option<Retained<NSView>> {
		if view.accessibilityIdentifier().is_some_and(|v| v.to_string() == "probe-target") {
			let mut view: Retained<NSView> = Retained::from(view);

			loop {
				if view.trackingAreas().iter().any(|area| {
					area.options().contains(
						NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::MouseMoved,
					)
				}) {
					return Some(view);
				}

				view = unsafe { view.superview() }?;
			}
		}

		view.subviews().iter().find_map(|child| tracking_view(&child))
	}

	fn pump() {
		NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
	}

	fn inactive(app: &NSApplication, windows: &[Retained<NSWindow>]) -> bool {
		!app.isActive() && windows.iter().all(|w| !w.isKeyWindow() && !w.isVisible())
	}

	fn child() {
		let mtm = MainThreadMarker::new().expect("AppKit main thread");
		let app = NSApplication::sharedApplication(mtm);

		app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
		app.finishLaunching();

		let (one, first) = open(mtm);
		let (two, second) = open(mtm);
		let windows = [first, second];
		let root = loop {
			pump();

			if let Some(root) = tracking_view(&two.view()) {
				break root;
			}
		};

		assert!(inactive(&app, &windows));
		println!("Sending the key notification with both windows hidden.");

		io::stdout().flush().expect("Flush probe progress");

		// The notification and input stay local to this child process.
		unsafe {
			NSNotificationCenter::defaultCenter()
				.postNotificationName_object(NSWindowDidBecomeKeyNotification, Some(&windows[0]));
		}

		let point = root.convertPoint_toView(NSPoint::new(13., 17.), None);
		let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
			NSEventType::MouseMoved,
			point,
			NSEventModifierFlags::empty(),
			NSProcessInfo::processInfo().systemUptime(),
			windows[1].windowNumber(),
			None,
			0,
			0,
			0.,
		).expect("Create local event");

		root.mouseMoved(&event);

		while !RECEIVED.load(Ordering::Acquire) {
			pump();
		}

		assert!(inactive(&app, &windows));
		println!("Processed the next local mouse event with both windows hidden.");

		one.stop();
		two.stop();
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
