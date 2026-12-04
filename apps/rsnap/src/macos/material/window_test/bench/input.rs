//! Replay mouse events through this process's AppKit queue. Only tagged events enter the overlay.
use std::env;
use std::process;
use std::ptr::{self, NonNull};
use std::sync::{
	Arc,
	atomic::{AtomicI32, Ordering},
};

use block2::RcBlock;
use color_eyre::eyre::{Error, OptionExt as _, Result};
use gpui::{AsyncApp, WindowHandle};
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{CGEvent, CGEventField, CGEventType, CGMouseButton};
use objc2_quartz_core::CACurrentMediaTime;

use crate::macos::material::window_test::bench::compare::TRACE_Y;
use crate::macos::{
	overlay::Overlay,
	platform::{self, hover::Sampler},
};
use rsnap_capture_core::MonitorRect;

const TAG: i64 = 0x52534e4150;

pub(super) struct Replay {
	monitor: MonitorRect,
	device_x: Arc<AtomicI32>,
	token: Retained<AnyObject>,
	_mouse_delivery: platform::UncoalescedMouse,
}
impl Replay {
	pub fn new(
		cx: &mut AsyncApp,
		overlay: WindowHandle<Overlay>,
		monitor: MonitorRect,
	) -> Result<Self> {
		let (submit, hz) = overlay
			.update(cx, |v, w, cx| {
				(
					v.native_pointer(w, cx),
					platform::native_view(w)
						.and_then(|v| v.window())
						.and_then(|w| w.screen())
						.map(|s| s.maximumFramesPerSecond())
						.unwrap_or(0),
				)
			})
			.map_err(Error::msg)?;

		const INITIAL_X: i32 = 14;

		let point = |x: i32| gpui::point(gpui::px(x as f32 + 0.5), gpui::px(TRACE_Y));
		let device_x = Arc::new(AtomicI32::new(INITIAL_X));
		let device = device_x.clone();
		let sampler = (env::args().nth(2).as_deref() == Some("startup")
			|| env::args().any(|a| a == "--independent-input"))
		.then(|| {
			Sampler::from_device(
				hz,
				monitor,
				point(INITIAL_X),
				move || point(device.load(Ordering::Acquire)),
				submit.clone(),
			)
		})
		.flatten();
		let callback = RcBlock::new(move |p: NonNull<NSEvent>| {
			let event = unsafe { p.as_ref() };

			if event.CGEvent().is_some_and(|cg| {
				CGEvent::integer_value_field(Some(&cg), CGEventField::EventSourceUserData) == TAG
			}) && platform::forward_pointer(event, monitor, sampler.as_ref(), "local", &submit)
			{
				return ptr::null_mut();
			}

			p.as_ptr()
		});
		let token = unsafe {
			NSEvent::addLocalMonitorForEventsMatchingMask_handler(
				NSEventMask::MouseMoved,
				&callback,
			)
		}
		.ok_or_eyre("Cannot install the benchmark event monitor")?;

		Ok(Self { monitor, device_x, token, _mouse_delivery: platform::UncoalescedMouse::new() })
	}
	pub fn post(&self, x: f64, y: f64) -> Result<()> {
		let cg = Self::event(self.monitor, x, y)?;

		stamp(&cg, x.floor() as i32, &self.device_x);

		let event = NSEvent::eventWithCGEvent(&cg).ok_or_eyre("Cannot create AppKit input")?;

		NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"))
			.postEvent_atStart(&event, false);

		Ok(())
	}
	/// Post from a worker without moving the system mouse or waking the main loop with its timer.
	pub fn independent_sender(&self) -> impl Fn(i32) -> Result<f64> + Send + 'static {
		let monitor = self.monitor;
		let device = self.device_x.clone();

		move |x| {
			let cg = Self::event(monitor, f64::from(x) + 0.5, f64::from(TRACE_Y))?;
			let sent = stamp(&cg, x, &device);

			CGEvent::post_to_pid(process::id() as i32, Some(&cg));

			Ok(sent)
		}
	}
	fn event(monitor: MonitorRect, x: f64, y: f64) -> Result<CFRetained<CGEvent>> {
		let point = CGPoint::new(f64::from(monitor.origin.x) + x, f64::from(monitor.origin.y) + y);
		let cg =
			CGEvent::new_mouse_event(None, CGEventType::MouseMoved, point, CGMouseButton::Left)
				.ok_or_eyre("Cannot create replay input")?;

		CGEvent::set_integer_value_field(Some(&cg), CGEventField::EventSourceUserData, TAG);

		Ok(cg)
	}
}
impl Drop for Replay {
	fn drop(&mut self) {
		unsafe { NSEvent::removeMonitor(&self.token) };
	}
}

// AppKit must be able to reject a queued event older than the latest device sample.
fn stamp(event: &CGEvent, x: i32, device: &AtomicI32) -> f64 {
	let sent = CACurrentMediaTime();

	CGEvent::set_timestamp(Some(event), (sent * 1e9) as u64);

	device.store(x, Ordering::Release);

	sent
}
