//! Present the latest native hover position at AppKit run-loop boundaries.
use std::{cell::Cell, rc::Rc};

use block2::RcBlock;
use nsh_core::element::{self, Point, Points};
use objc2::rc::Retained;
use objc2_app_kit::NSWindow;
use objc2_core_foundation::{
	CFRetained, CFRunLoop, CFRunLoopActivity, CFRunLoopObserver, kCFRunLoopCommonModes,
};
use objc2_quartz_core::{CACurrentMediaTime, CATransaction};

use crate::macos::overlay::Phase;
use rsnap_capture_core::MonitorRect;

pub(in crate::macos) struct Sampler {
	observer: CFRetained<CFRunLoopObserver>,
	motion_timeout: f64,
	cursor: Rc<Cursor>,
}
impl Sampler {
	pub(super) fn new(
		window: Retained<NSWindow>,
		monitor: MonitorRect,
		initial: Point<Points>,
		submit: impl Fn(Point<Points>, Phase) + 'static,
	) -> Option<Self> {
		let hz = window.screen()?.maximumFramesPerSecond();

		Self::from_device(hz, monitor, initial, move || position(&window, monitor), submit)
	}

	pub(in crate::macos) fn from_device(
		hz: isize,
		monitor: MonitorRect,
		initial: Point<Points>,
		position: impl Fn() -> Point<Points> + 'static,
		submit: impl Fn(Point<Points>, Phase) + 'static,
	) -> Option<Self> {
		if hz <= 0 {
			return None;
		}

		let cursor = Rc::new(Cursor {
			position: Box::new(position),
			monitor,
			active_until: Cell::new(0.),
			submitted: Cell::new(None),
			device: Cell::new(initial),
			sampled_at: Cell::new(0.),
		});
		let sample = cursor.clone();
		let block = RcBlock::new(move |_: *mut CFRunLoopObserver, _: CFRunLoopActivity| {
			let now = CACurrentMediaTime();

			if now > sample.active_until.get() {
				return;
			}

			let Some(point) = sample.changed_position(now) else { return };

			if sample.submitted.replace(Some(point)) != Some(point) {
				#[cfg(feature = "hud-bench")]
				crate::macos::overlay::display_clock::record_delivery(
					f32::from(point.x),
					"device",
					None,
				);

				submit(point, Phase::Move);
			}

			// The AppKit event may already have prepared this point in the current transaction.
			#[cfg(feature = "hud-bench")]
			let began = CACurrentMediaTime();

			CATransaction::flush();
			#[cfg(feature = "hud-bench")]
			crate::macos::overlay::display_clock::record_hover_flush(
				f32::from(point.x).floor() as i32,
				began,
			);
		});
		// Read the device immediately on wake and once more before AppKit goes to sleep.
		let phases = CFRunLoopActivity::BeforeWaiting | CFRunLoopActivity::AfterWaiting;
		let observer =
			unsafe { CFRunLoopObserver::with_handler(None, phases.0, true, 0, Some(&block)) }?;

		CFRunLoop::main()?.add_observer(Some(&observer), unsafe { kCFRunLoopCommonModes });

		Some(Self { observer, motion_timeout: 2. / hz as f64, cursor })
	}

	pub(super) fn event_point(
		&self,
		point: Point<Points>,
		phase: Phase,
		timestamp: f64,
	) -> Option<Point<Points>> {
		self.cursor.event_point(point, phase, timestamp, CACurrentMediaTime(), self.motion_timeout)
	}
}

impl Drop for Sampler {
	fn drop(&mut self) {
		self.observer.invalidate();
	}
}

struct Cursor {
	position: Box<dyn Fn() -> Point<Points>>,
	monitor: MonitorRect,
	active_until: Cell<f64>,
	submitted: Cell<Option<Point<Points>>>,
	device: Cell<Point<Points>>,
	sampled_at: Cell<f64>,
}
impl Cursor {
	fn event_point(
		&self,
		point: Point<Points>,
		phase: Phase,
		timestamp: f64,
		now: f64,
		timeout: f64,
	) -> Option<Point<Points>> {
		if phase != Phase::Move {
			self.active_until.set(0.);
			self.submitted.set(None);
			self.sampled_at.set(0.);

			return Some(point);
		}

		let idle = now > self.active_until.replace(now + timeout);
		let mut latest = point;

		if idle
			&& timestamp > 0.
			&& timestamp <= now
			&& let Some(device) = self.motion_since((self.position)(), self.device.get())
		{
			// AppKit can deliver the first move after the device has crossed several pixels.
			// The observer will flush this position at the next run-loop boundary.
			self.sampled_at.set(now);

			latest = device;
		} else if timestamp > 0. && timestamp <= self.sampled_at.get() {
			return None;
		}

		(self.submitted.replace(Some(latest)) != Some(latest)).then_some(latest)
	}

	fn motion_since(&self, point: Point<Points>, previous: Point<Points>) -> Option<Point<Points>> {
		(point != previous
			&& (0. ..=self.monitor.width as f32).contains(&f32::from(point.x))
			&& (0. ..=self.monitor.height as f32).contains(&f32::from(point.y)))
		.then_some(point)
	}

	fn changed_position(&self, began: f64) -> Option<Point<Points>> {
		let point = (self.position)();

		self.motion_since(point, self.device.replace(point))?;
		// A move that arrived during the device read can already be newer than this sample.
		self.sampled_at.set(began);

		Some(point)
	}
}

pub(in crate::macos) fn position(window: &NSWindow, monitor: MonitorRect) -> Point<Points> {
	let point = window.mouseLocationOutsideOfEventStream();

	element::point(element::px(point.x as f32), element::px(monitor.height as f32 - point.y as f32))
}

#[cfg(test)]
mod tests {
	use nsh_core::element;

	use crate::macos::platform::hover::{Cell, Cursor, MonitorRect, Phase, Point, Points, Rc};

	fn point(x: f32) -> Point<Points> {
		element::point(element::px(x), element::px(50.5))
	}

	fn cursor(device: Rc<Cell<Point<Points>>>) -> Cursor {
		Cursor {
			device: Cell::new(device.get()),
			position: Box::new(move || device.get()),
			monitor: MonitorRect {
				id: 1,
				origin: Default::default(),
				width: 480,
				height: 292,
				scale_factor_x1000: 2_000,
			},
			active_until: Cell::new(0.),
			submitted: Cell::new(None),
			sampled_at: Cell::new(0.),
		}
	}

	#[test]
	fn delayed_first_batch_starts_at_the_current_device_position() {
		let device = Rc::new(Cell::new(point(14.5)));
		let cursor = cursor(device.clone());
		let event = |x, phase, at, now| cursor.event_point(point(x), phase, at, now, 2. / 165.);

		device.set(point(25.5));

		assert_eq!(event(16.5, Phase::Move, 1., 1.030), Some(point(25.5)));

		for x in 17..=25 {
			assert_eq!(event(x as f32 + 0.5, Phase::Move, 1.020, 1.031), None);
		}

		// Exactly one observer flush for the prepared position.
		assert_eq!(cursor.changed_position(1.032), Some(point(25.5)));
		assert_eq!(cursor.changed_position(1.033), None);
		assert_eq!(event(21.5, Phase::Down, 1.022, 1.034), Some(point(21.5)));
		assert_eq!(event(23.5, Phase::Drag, 1.025, 1.035), Some(point(23.5)));
		assert_eq!(event(22.5, Phase::Up, 1.026, 1.036), Some(point(22.5)));

		device.set(point(18.5));

		assert_eq!(event(20.5, Phase::Move, 1.038, 1.040), Some(point(18.5)));
	}

	#[test]
	fn stationary_device_and_other_displays_do_not_replace_event_positions() {
		let device = Rc::new(Cell::new(point(15.5)));
		let cursor = cursor(device.clone());
		let event = |x, at, now| cursor.event_point(point(x), Phase::Move, at, now, 2. / 240.);

		assert_eq!(event(40.5, 1., 1.01), Some(point(40.5)));
		assert_eq!(cursor.changed_position(1.011), None);
		assert_eq!(event(41.5, 1.012, 1.013), Some(point(41.5)));

		device.set(point(510.5));

		assert_eq!(event(46.5, 1.029, 1.030), Some(point(46.5)));
		assert_eq!(cursor.changed_position(1.031), None);

		device.set(point(15.5));

		assert_eq!(cursor.changed_position(1.032), Some(point(15.5)));
		assert_eq!(event(47.5, 1.028, 1.034), None);
		assert_eq!(event(48.5, 0., 1.035), Some(point(48.5)));
	}
}
