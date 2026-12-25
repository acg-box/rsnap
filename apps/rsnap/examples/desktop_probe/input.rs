use std::{
	env,
	error::Error,
	f64::consts::TAU,
	fs, io,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	thread,
	time::{Duration, Instant},
};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSWindow};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
	CGDisplayBounds, CGEvent, CGEventFilterMask, CGEventSource, CGEventSourceStateID,
	CGEventSuppressionState, CGEventTapLocation, CGEventType, CGMainDisplayID, CGMouseButton,
	CGScrollEventUnit, CGWarpMouseCursorPosition, kCGEventFilterMaskPermitAllEvents,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const SUPPRESSION_STATES: [CGEventSuppressionState; 2] = [
	CGEventSuppressionState::EventSuppressionStateSuppressionInterval,
	CGEventSuppressionState::EventSuppressionStateRemoteMouseDrag,
];

pub(super) fn mouse() -> Result<()> {
	let points = env::var("PATH_POINTS")?.split(';').map(point).collect::<Result<Vec<_>>>()?;
	let first = *points.first().ok_or("Missing point")?;
	let hz = number("PATH_RATE_HZ", 120);
	let source = input_source()?;
	let post = |kind, point| post(Some(&source), kind, point);

	post(CGEventType::MouseMoved, first)?;

	match env::var("PATH_MODE").as_deref() {
		Ok("drag-region") => {
			let end = *points.get(1).ok_or("Missing drag end")?;

			phase("pre")?;
			wait(80);
			post(CGEventType::LeftMouseDown, first)?;
			wait(16);
			phase("dragging")?;
			path(number("PATH_DURATION_MS", 260), hz, |t| {
				post(CGEventType::LeftMouseDragged, lerp(first, end, t))
			})?;

			let hold = number("PATH_HOLD_BEFORE_RELEASE_MS", 0);

			if hold > 0 {
				phase("holding")?;
				wait(hold);
			}

			wait(16);
			post(CGEventType::LeftMouseUp, end)?;
			phase("released")?;
		},
		Ok("click-point") => {
			wait(20);
			post(CGEventType::LeftMouseDown, first)?;
			wait(20);
			post(CGEventType::LeftMouseUp, first)?;
		},
		Ok("release-primary") => post(CGEventType::LeftMouseUp, first)?,
		Ok("waypoints") =>
			for _ in 0..number("PATH_CYCLES", 2) {
				for pair in points.windows(2) {
					let n = number("PATH_SEGMENT_STEPS", 18).max(1);

					for i in 1..=n {
						post(CGEventType::MouseMoved, lerp(pair[0], pair[1], i as f64 / n as f64))?;
						wait(number("PATH_STEP_DELAY_MS", 10));
					}
				}
			},
		_ => {
			let (mut lo, mut hi) = (first, first);

			for p in points {
				lo.x = lo.x.min(p.x);
				lo.y = lo.y.min(p.y);
				hi.x = hi.x.max(p.x);
				hi.y = hi.y.max(p.y);
			}

			path(number("PATH_DURATION_MS", 2_500), hz, |t| {
				let angle = t * number("PATH_CYCLES", 3) as f64 * TAU;

				post(
					CGEventType::MouseMoved,
					CGPoint::new(
						(hi.x + lo.x) * 0.5 + (hi.x - lo.x) * 0.48 * (2. * angle).sin(),
						(hi.y + lo.y) * 0.5 + (hi.y - lo.y) * 0.48 * (3. * angle).cos(),
					),
				)
			})?;
		},
	}

	Ok(())
}

pub(super) fn wheel() -> Result<()> {
	let p = point(&env::var("SCROLL_POINT")?)?;
	let delta = env::var("SCROLL_DELTA_Y").ok().and_then(|s| s.parse().ok()).unwrap_or(-120);
	let source = input_source()?;

	post(Some(&source), CGEventType::MouseMoved, p)?;
	wait(30);

	for _ in 0..number("SCROLL_COUNT", 28) {
		let e = CGEvent::new_scroll_wheel_event2(
			Some(&source),
			CGScrollEventUnit::Pixel,
			1,
			delta,
			0,
			0,
		)
		.ok_or("Cannot create a wheel event")?;

		CGEvent::set_location(Some(&e), p);
		CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&e));

		wait(number("SCROLL_INTERVAL_MS", 28));
	}

	Ok(())
}

pub(super) fn watch_hit() -> Result<()> {
	let p = point(&env::args().nth(2).ok_or("Expected x,y")?)?;
	let p = CGPoint::new(p.x, CGDisplayBounds(CGMainDisplayID()).size.height - p.y);
	let mtm = MainThreadMarker::new().ok_or("Expected the main thread")?;

	NSApplication::sharedApplication(mtm)
		.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);

	if env::args().nth(3).as_deref() == Some("--once") {
		println!("{}", NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(p, 0, mtm));

		return Ok(());
	}

	let done = Arc::new(AtomicBool::new(false));
	let stop = done.clone();

	thread::spawn(move || {
		// The driver closes stdin when the transition has finished.
		let _ = io::stdin().read_line(&mut String::new());

		stop.store(true, Ordering::Relaxed);
	});

	let mut previous = None;

	while !done.load(Ordering::Relaxed) {
		let window = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(p, 0, mtm);

		if previous != Some(window) {
			println!("{window}");

			previous = Some(window);
		}

		wait(5);
	}

	Ok(())
}

fn input_source() -> Result<CFRetained<CGEventSource>> {
	let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
		.ok_or("Cannot create test input source")?;

	CGEventSource::set_local_events_suppression_interval(Some(&source), 0.);

	// Keep real input available to the user and the desktop handoff observer, even mid-drag.
	for state in SUPPRESSION_STATES {
		CGEventSource::set_local_events_filter_during_suppression_state(
			Some(&source),
			CGEventFilterMask(kCGEventFilterMaskPermitAllEvents),
			state,
		);
	}

	Ok(source)
}

fn number(key: &str, default: u64) -> u64 {
	env::var(key).ok().and_then(|s| s.parse().ok()).unwrap_or(default)
}

fn point(s: &str) -> Result<CGPoint> {
	let (x, y) = s.split_once(',').ok_or("Expected x,y")?;

	Ok(CGPoint::new(x.parse()?, y.parse()?))
}

fn lerp(a: CGPoint, b: CGPoint, t: f64) -> CGPoint {
	CGPoint::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

fn wait(ms: u64) {
	thread::sleep(Duration::from_millis(ms));
}

fn post(source: Option<&CGEventSource>, kind: CGEventType, p: CGPoint) -> Result<()> {
	if kind == CGEventType::MouseMoved && env::var("PATH_DRIVER").as_deref() == Ok("warp") {
		CGWarpMouseCursorPosition(p);
	} else {
		let event = CGEvent::new_mouse_event(source, kind, p, CGMouseButton::Left)
			.ok_or("Cannot create a mouse event")?;

		CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));

		// Posting is asynchronous. Keep the probe alive until Quartz receives
		// the release that completes the click or drag.
		if kind == CGEventType::LeftMouseUp {
			let start = Instant::now();

			while CGEventSource::button_state(
				CGEventSourceStateID::CombinedSessionState,
				CGMouseButton::Left,
			) {
				if start.elapsed() > Duration::from_millis(500) {
					return Err("Quartz did not receive the primary button release.".into());
				}

				wait(1);
			}
		}
	}

	Ok(())
}

fn phase(s: &str) -> Result<()> {
	if let Ok(path) = env::var("MASK_PROBE_PHASE_PATH") {
		fs::write(path, s)?;
	}

	Ok(())
}

fn path(ms: u64, hz: u64, mut sample: impl FnMut(f64) -> Result<()>) -> Result<()> {
	let start = Instant::now();
	let count = (ms * hz / 1_000).max(2);

	for i in 1..=count {
		let t = i as f64 / count as f64;

		thread::sleep(
			(start + Duration::from_secs_f64(ms as f64 / 1_000. * t))
				.saturating_duration_since(Instant::now()),
		);

		sample(t)?;
	}

	Ok(())
}

#[cfg(test)]
mod tests {
	use crate::input::{
		self, CGEventSource, Result, SUPPRESSION_STATES, kCGEventFilterMaskPermitAllEvents,
	};

	#[test]
	fn permits_local_input_after_events_and_during_drag() -> Result<()> {
		let source = input::input_source()?;

		assert_eq!(CGEventSource::local_events_suppression_interval(Some(&source)), 0.);

		for state in SUPPRESSION_STATES {
			assert_eq!(
				CGEventSource::local_events_filter_during_suppression_state(Some(&source), state).0,
				kCGEventFilterMaskPermitAllEvents
			);
		}

		Ok(())
	}
}
