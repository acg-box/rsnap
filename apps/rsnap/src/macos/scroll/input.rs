use std::cell::OnceCell;
use std::ffi::c_void;
use std::mem;
use std::ptr::{self, NonNull};
use std::rc::Rc;

use gpui::Window;
use libc::RTLD_DEFAULT;
use libc::pid_t;
use objc2::MainThreadOnly as _;
use objc2::rc::Retained;
use objc2_app_kit::NSWindow;
use objc2_core_foundation::{
	CFArray, CFDictionary, CFMachPort, CFNumber, CFRetained, CFRunLoop, CFRunLoopSource, CFString,
	CFType, CGPoint, CGRect, CGSize, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
	CGDisplayBounds, CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions,
	CGEventTapPlacement, CGEventTapProxy, CGEventType, CGMainDisplayID, CGRectContainsRect,
	CGRectMakeWithDictionaryRepresentation, CGRequestPostEventAccess, CGWindowListCopyWindowInfo,
	CGWindowListOption, kCGWindowBounds, kCGWindowOwnerPID,
};

use crate::macos::platform;
use rsnap_capture_core::GlobalRect;

type SetWindowLocation = unsafe extern "C" fn(*const CGEvent, CGPoint);

const CANNOT_ROUTE: &str = "Cannot receive scrolling input.";
const NO_TARGET: &str = "Select an area inside the window you want to scroll.";
// The public window-under-pointer fields are annotations. This field carries
// the delivery window in the Core Graphics event record.
const DELIVERY_WINDOW: CGEventField = CGEventField(51);

#[derive(Clone, Copy)]
pub(in crate::macos) struct ManualSource {
	pub id: u32,
	bounds: CGRect,
}
impl ManualSource {
	pub fn find(window: &Window, selection: GlobalRect) -> Result<Self, &'static str> {
		let (_, _, id) = source_window(window, selection)?;
		let (_, bounds) = window_info(id).ok_or(NO_TARGET)?;
		let rect = CGRect::new(
			CGPoint::new(selection.x.into(), selection.y.into()),
			CGSize::new(selection.width.into(), selection.height.into()),
		);

		if !CGRectContainsRect(bounds, rect) {
			return Err(NO_TARGET);
		}

		Ok(Self { id, bounds })
	}
	pub(super) fn aligned(self) -> bool {
		window_info(self.id).is_some_and(|(_, bounds)| bounds == self.bounds)
	}
}

pub(super) struct WheelInput {
	source: CFRetained<CFRunLoopSource>,
	route: Rc<Route>,
}
impl WheelInput {
	pub(super) fn begin(window: &Window, selection: GlobalRect) -> Result<Self, &'static str> {
		let (overlay, screen_point, number) = source_window(window, selection)?;
		let (pid, bounds) = window_info(number).ok_or(NO_TARGET)?;
		let window_point =
			CGPoint::new(screen_point.x - bounds.origin.x, screen_point.y - bounds.origin.y);
		let set_window_location = window_location_setter()
			.ok_or("Scroll capture is unavailable on this macOS version.")?;

		if !CGRequestPostEventAccess() {
			return Err("Allow event posting, or scroll in the original window.");
		}

		let route = Rc::new(Route {
			overlay,
			screen_point,
			window_point,
			number: i64::from(number),
			pid,
			set_window_location,
			tap: OnceCell::new(),
		});
		let main = CFRunLoop::main().ok_or(CANNOT_ROUTE)?;
		// The callback borrows the route on the main run loop. Drop invalidates
		// the source and tap before releasing the route.
		let tap = unsafe {
			CGEvent::tap_create(
				CGEventTapLocation::SessionEventTap,
				CGEventTapPlacement::HeadInsertEventTap,
				CGEventTapOptions::Default,
				1 << CGEventType::ScrollWheel.0,
				Some(route_wheel),
				Rc::as_ptr(&route).cast_mut().cast(),
			)
		}
		.ok_or(CANNOT_ROUTE)?;
		let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0).ok_or(CANNOT_ROUTE)?;

		route.tap.get_or_init(|| tap);
		main.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });

		Ok(Self { source, route })
	}
}

impl Drop for WheelInput {
	fn drop(&mut self) {
		self.source.invalidate();

		if let Some(tap) = self.route.tap.get() {
			tap.invalidate();
		}
	}
}

struct Route {
	overlay: Retained<NSWindow>,
	screen_point: CGPoint,
	window_point: CGPoint,
	number: i64,
	pid: pid_t,
	set_window_location: SetWindowLocation,
	tap: OnceCell<CFRetained<CFMachPort>>,
}

unsafe extern "C-unwind" fn route_wheel(
	_: CGEventTapProxy,
	kind: CGEventType,
	event: NonNull<CGEvent>,
	context: *mut c_void,
) -> *mut CGEvent {
	let route = unsafe { &*context.cast::<Route>() };

	if kind == CGEventType::TapDisabledByTimeout
		&& let Some(tap) = route.tap.get()
	{
		CGEvent::tap_enable(tap, true);
	}
	if kind != CGEventType::ScrollWheel
		|| !route.overlay.isKeyWindow()
		|| !route.overlay.isVisible()
	{
		return event.as_ptr();
	}

	// Preserve the original wheel deltas and gesture phases. Posting directly
	// to the source window leaves the physical pointer and overlay hit region in place.
	if let Some(wheel) = CGEvent::new_copy(Some(unsafe { event.as_ref() })) {
		CGEvent::set_location(Some(&wheel), route.screen_point);

		unsafe { (route.set_window_location)(&*wheel, route.window_point) };

		CGEvent::set_integer_value_field(Some(&wheel), DELIVERY_WINDOW, route.number);
		CGEvent::post_to_pid(route.pid, Some(&wheel));
	}

	ptr::null_mut()
}

fn window_info(number: u32) -> Option<(pid_t, CGRect)> {
	let windows = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, number)?;
	// Quartz returns an array of window dictionaries with CFString keys.
	let windows =
		unsafe { CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFType>>>(windows) };
	let window = windows.iter().next()?;
	let pid = window.get(unsafe { kCGWindowOwnerPID })?.downcast::<CFNumber>().ok()?.as_i64()?;
	let pid = pid_t::try_from(pid).ok()?;
	let dict = window.get(unsafe { kCGWindowBounds })?.downcast::<CFDictionary>().ok()?;
	let mut bounds = CGRect::ZERO;

	unsafe { CGRectMakeWithDictionaryRepresentation(Some(&dict), &mut bounds) }
		.then_some((pid, bounds))
}

fn source_window(
	window: &Window,
	selection: GlobalRect,
) -> Result<(Retained<NSWindow>, CGPoint, u32), &'static str> {
	let overlay =
		platform::native_view(window).and_then(|view| view.window()).ok_or(CANNOT_ROUTE)?;
	let point = CGPoint::new(
		f64::from(selection.x) + f64::from(selection.width) / 2.,
		f64::from(selection.y) + f64::from(selection.height) / 2.,
	);
	let appkit_point =
		CGPoint::new(point.x, CGDisplayBounds(CGMainDisplayID()).size.height - point.y);
	let number = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
		appkit_point,
		overlay.windowNumber(),
		overlay.mtm(),
	);

	Ok((overlay, point, u32::try_from(number).map_err(|_| NO_TARGET)?))
}

fn window_location_setter() -> Option<SetWindowLocation> {
	// AppKit uses a window-relative event location to find the scroll view.
	// Core Graphics exposes its setter as a private symbol.
	let symbol = unsafe { libc::dlsym(RTLD_DEFAULT, c"CGEventSetWindowLocation".as_ptr()) };

	NonNull::new(symbol)
		.map(|symbol| unsafe { mem::transmute::<*mut c_void, SetWindowLocation>(symbol.as_ptr()) })
}
