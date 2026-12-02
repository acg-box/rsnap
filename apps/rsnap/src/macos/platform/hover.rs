//! Present the latest Quick Screenshot hover position at AppKit run-loop boundaries.
use std::{cell::Cell, rc::Rc};

use block2::RcBlock;
use gpui::{Pixels, Point};
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSWindow};
use objc2_core_foundation::{
	CFRetained, CFRunLoop, CFRunLoopActivity, CFRunLoopObserver, kCFRunLoopCommonModes,
};
use objc2_quartz_core::CACurrentMediaTime;
use objc2_quartz_core::CATransaction;

use crate::macos::overlay::Phase;
use rsnap_capture_core::MonitorRect;

pub(super) struct Sampler {
	observer: CFRetained<CFRunLoopObserver>,
	motion_timeout: f64,
	cursor: Rc<Cursor>,
}
impl Sampler {
	pub(super) fn new(
		window: Retained<NSWindow>,
		monitor: MonitorRect,
		submit: impl Fn(Point<Pixels>, Phase) + 'static,
	) -> Option<Self> {
		let hz = window.screen()?.maximumFramesPerSecond();

		if hz <= 0 {
			return None;
		}

		let cursor = Rc::new(Cursor {
			window,
			monitor,
			active_until: Cell::new(0.),
			submitted: Cell::new(None),
			device: Cell::new(None),
			sampled_at: Cell::new(0.),
		});
		let sample = cursor.clone();
		let block = RcBlock::new(move |_: *mut CFRunLoopObserver, _: CFRunLoopActivity| {
			if CACurrentMediaTime() > sample.active_until.get() {
				return;
			}

			let Some(point) = sample.changed_position() else { return };

			if sample.submitted.replace(Some(point)) != Some(point) {
				#[cfg(feature = "hud-bench")]
				crate::macos::overlay::display_clock::record_delivery(f32::from(point.x));

				submit(point, Phase::Move);
			}

			// The AppKit event may already have prepared this point in the current transaction.
			#[cfg(feature = "hud-bench")]
			let began = CACurrentMediaTime();

			CATransaction::flush();
			#[cfg(feature = "hud-bench")]
			crate::macos::overlay::display_clock::record_quick_flush(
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

	pub(super) fn superseded(&self, event: &NSEvent, point: Point<Pixels>, phase: Phase) -> bool {
		if phase != Phase::Move {
			self.cursor.active_until.set(0.);
			self.cursor.submitted.set(None);
			self.cursor.device.set(None);
			self.cursor.sampled_at.set(0.);

			return false;
		}
		if self.cursor.device.get().is_none() {
			self.cursor.device.set(Some(self.cursor.position()));
		}

		self.cursor.active_until.set(CACurrentMediaTime() + self.motion_timeout);

		event.timestamp() <= self.cursor.sampled_at.get()
			|| self.cursor.submitted.replace(Some(point)) == Some(point)
	}
}

impl Drop for Sampler {
	fn drop(&mut self) {
		self.observer.invalidate();
	}
}

struct Cursor {
	window: Retained<NSWindow>,
	monitor: MonitorRect,
	active_until: Cell<f64>,
	submitted: Cell<Option<Point<Pixels>>>,
	device: Cell<Option<Point<Pixels>>>,
	sampled_at: Cell<f64>,
}
impl Cursor {
	fn position(&self) -> Point<Pixels> {
		let p = self.window.mouseLocationOutsideOfEventStream();

		gpui::point(gpui::px(p.x as f32), gpui::px(self.monitor.height as f32 - p.y as f32))
	}
	fn changed_position(&self) -> Option<Point<Pixels>> {
		let previous = self.device.get()?;
		let point = self.position();

		self.device.set(Some(point));

		if point == previous
			|| !(0. ..=self.monitor.width as f32).contains(&f32::from(point.x))
			|| !(0. ..=self.monitor.height as f32).contains(&f32::from(point.y))
		{
			return None;
		}

		self.sampled_at.set(CACurrentMediaTime());

		Some(point)
	}
}
