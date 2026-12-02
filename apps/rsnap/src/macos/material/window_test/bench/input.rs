//! Replay mouse events through this process's AppKit queue. Only tagged events enter the overlay.
use std::ptr::{self, NonNull};

use block2::RcBlock;
use color_eyre::eyre::{Error, OptionExt as _, Result};
use gpui::{AsyncApp, WindowHandle};
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGEventField, CGEventType, CGMouseButton};

use crate::macos::{
	overlay::{Overlay, display_clock},
	platform,
};
use rsnap_capture_core::MonitorRect;

const TAG: i64 = 0x52534e4150;

pub(super) struct Replay {
	monitor: MonitorRect,
	token: Retained<AnyObject>,
}
impl Replay {
	pub fn new(
		cx: &mut AsyncApp,
		overlay: WindowHandle<Overlay>,
		monitor: MonitorRect,
	) -> Result<Self> {
		let submit = overlay.update(cx, |v, w, cx| v.native_pointer(w, cx)).map_err(Error::msg)?;
		let callback = RcBlock::new(move |p: NonNull<NSEvent>| {
			let event = unsafe { p.as_ref() };

			if event.CGEvent().is_some_and(|cg| {
				CGEvent::integer_value_field(Some(&cg), CGEventField::EventSourceUserData) == TAG
			}) && let Some(input) = platform::display_pointer(event, monitor)
			{
				display_clock::record_delivery(f32::from(input.0.x));

				submit(input.0, input.1);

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

		Ok(Self { monitor, token })
	}
	pub fn post(&self, x: f64, y: f64) -> Result<()> {
		let point = CGPoint::new(
			f64::from(self.monitor.origin.x) + x,
			f64::from(self.monitor.origin.y) + y,
		);
		let cg =
			CGEvent::new_mouse_event(None, CGEventType::MouseMoved, point, CGMouseButton::Left)
				.ok_or_eyre("Cannot create replay input")?;

		CGEvent::set_integer_value_field(Some(&cg), CGEventField::EventSourceUserData, TAG);

		let event = NSEvent::eventWithCGEvent(&cg).ok_or_eyre("Cannot create AppKit input")?;

		NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"))
			.postEvent_atStart(&event, false);

		Ok(())
	}
}
impl Drop for Replay {
	fn drop(&mut self) {
		unsafe { NSEvent::removeMonitor(&self.token) };
	}
}
