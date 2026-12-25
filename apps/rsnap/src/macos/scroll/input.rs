use std::{
	cell::{Cell, OnceCell},
	ffi::c_void,
	mem,
	ptr::{self, NonNull},
	rc::Rc,
	time::{Duration, Instant},
};

use block2::RcBlock;
use gpui::Window;
use libc::{RTLD_DEFAULT, pid_t};
use objc2::{MainThreadOnly as _, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSWindow};
use objc2_core_foundation::{
	CFArray, CFDictionary, CFMachPort, CFNumber, CFRetained, CFRunLoop, CFRunLoopSource, CFString,
	CFType, CGPoint, CGRect, CGSize, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
	CGDisplayBounds, CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions,
	CGEventTapPlacement, CGEventTapProxy, CGEventType, CGMainDisplayID, CGPreflightPostEventAccess,
	CGRectContainsPoint, CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo,
	CGWindowListOption, kCGWindowBounds, kCGWindowOwnerPID,
};

use crate::macos::{material::Frame, platform};
use rsnap_capture_core::{GlobalRect, MonitorRect};

type SetWindowLocation = unsafe extern "C" fn(*const CGEvent, CGPoint);

const CANNOT_ROUTE: &str = "Cannot receive scrolling input.";
// The public window-under-pointer fields are annotations. This field carries
// the delivery window in the Core Graphics event record.
const DELIVERY_WINDOW: CGEventField = CGEventField(51);

#[derive(Clone, Copy)]
pub(in crate::macos) struct Source {
	id: u32,
	pid: pid_t,
	bounds: CGRect,
}
impl Source {
	fn find(overlay: &NSWindow, point: CGPoint) -> Option<Self> {
		let appkit =
			CGPoint::new(point.x, CGDisplayBounds(CGMainDisplayID()).size.height - point.y);
		let number = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
			appkit,
			overlay.windowNumber(),
			overlay.mtm(),
		);
		let id = u32::try_from(number).ok().filter(|id| *id != 0)?;
		let (pid, bounds) = window_info(id)?;

		Some(Self { id, pid, bounds })
	}

	pub(super) fn aligned(self) -> bool {
		window_info(self.id) == Some((self.pid, self.bounds))
	}
}

pub(in crate::macos) struct WheelInput {
	source: Option<Source>,
	delivery: Option<Delivery>,
	last_wheel: Rc<Cell<Option<Instant>>>,
}
impl WheelInput {
	pub(super) fn begin(
		window: &Window,
		selection: GlobalRect,
		toolbar: Frame,
		monitor: MonitorRect,
	) -> Result<Self, &'static str> {
		let overlay = platform::native_view(window).and_then(|v| v.window()).ok_or(CANNOT_ROUTE)?;
		let area = CGRect::new(
			CGPoint::new(selection.x.into(), selection.y.into()),
			CGSize::new(selection.width.into(), selection.height.into()),
		);
		let center = area.mid();
		let source = Source::find(&overlay, center);
		let last_wheel = Rc::new(Cell::new(None));
		// Never prompt for event-posting access. With only Screen Recording,
		// let macOS deliver gestures directly through the selected area.
		let delivery = if let Some(target) = source
			&& overlay.isKeyWindow()
			&& CGPreflightPostEventAccess()
			&& let Some(forward) =
				Forward::begin(overlay.clone(), center, target, last_wheel.clone())
		{
			Delivery::Forward { _tap: forward }
		} else {
			Delivery::Direct(Direct::begin(overlay, area, toolbar, monitor, last_wheel.clone())?)
		};

		Ok(Self { source, delivery: Some(delivery), last_wheel })
	}

	pub fn recently_scrolled(&self) -> bool {
		self.last_wheel.get().is_some_and(|last| last.elapsed() < Duration::from_secs(1))
	}

	pub fn name(&self) -> &'static str {
		match self.delivery {
			Some(Delivery::Forward { .. }) => "anywhere",
			_ => "manual",
		}
	}

	pub fn source(&self) -> Option<Source> {
		self.source
	}

	pub fn set_drawing(&self, drawing: bool, toolbar: Frame) {
		if let Some(Delivery::Direct(direct)) = &self.delivery {
			direct.controls.set((drawing, toolbar));

			(direct.update)(false);
		}
	}

	pub fn needs_scroll_modifier(&self) -> bool {
		matches!(&self.delivery, Some(Delivery::Direct(direct)) if direct.controls.get().0)
	}

	pub fn stop(&mut self) {
		self.delivery.take();
	}
}

enum Delivery {
	Forward { _tap: Forward },
	Direct(Direct),
}

struct Direct {
	overlay: Retained<NSWindow>,
	monitors: Vec<Retained<AnyObject>>,
	controls: Rc<Cell<(bool, Frame)>>,
	update: Rc<dyn Fn(bool)>,
}
impl Direct {
	fn begin(
		overlay: Retained<NSWindow>,
		area: CGRect,
		toolbar: Frame,
		monitor: MonitorRect,
		last_wheel: Rc<Cell<Option<Instant>>>,
	) -> Result<Self, &'static str> {
		let window = overlay.clone();
		let top = CGDisplayBounds(CGMainDisplayID()).size.height;
		let controls = Rc::new(Cell::new((false, toolbar)));
		let state = controls.clone();
		let update = Rc::new(move |wheel: bool| {
			let mouse = NSEvent::mouseLocation();
			let point = CGPoint::new(mouse.x, top - mouse.y);
			let (drawing, (x, y, w, h)) = state.get();
			let toolbar = CGRect::new(
				CGPoint::new(
					f64::from(monitor.origin.x) + f64::from(x),
					f64::from(monitor.origin.y) + f64::from(y),
				),
				CGSize::new(w.into(), h.into()),
			);
			// Direct mode cannot forward a wheel separately from a click. Keep
			// drawing gestures inside Rsnap. Option briefly gives the page input.
			let scrolling = !drawing
				|| (NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Option)
					&& NSEvent::pressedMouseButtons() == 0);
			let pass = scrolling
				&& CGRectContainsPoint(area, point)
				&& !CGRectContainsPoint(toolbar, point);

			if pass && wheel {
				last_wheel.set(Some(Instant::now()));
			}
			if window.ignoresMouseEvents() != pass {
				window.setIgnoresMouseEvents(pass);
			}
		});
		let moved = update.clone();
		let observe = move |e: NonNull<NSEvent>| {
			let event = unsafe { e.as_ref() };

			moved(event.r#type() == NSEventType::ScrollWheel && event.scrollingDeltaY() != 0.);
		};
		let local_event = observe.clone();
		let local = RcBlock::new(move |e: NonNull<NSEvent>| {
			local_event(e);

			e.as_ptr()
		});
		let global = RcBlock::new(observe);
		let mut direct = Self { overlay, monitors: Vec::new(), controls, update };
		let mask = NSEventMask::MouseMoved | NSEventMask::ScrollWheel;

		// Local motion enters the selection. Global motion returns to the toolbar.
		direct.monitors.push(
			unsafe {
				NSEvent::addLocalMonitorForEventsMatchingMask_handler(
					mask | NSEventMask::FlagsChanged,
					&local,
				)
			}
			.ok_or(CANNOT_ROUTE)?,
		);
		direct.monitors.push(
			NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global)
				.ok_or(CANNOT_ROUTE)?,
		);
		direct.overlay.setHidesOnDeactivate(false);

		(direct.update)(false);

		Ok(direct)
	}
}
impl Drop for Direct {
	fn drop(&mut self) {
		for monitor in &self.monitors {
			unsafe { NSEvent::removeMonitor(monitor) };
		}

		self.overlay.setIgnoresMouseEvents(false);
	}
}

struct Forward {
	source: CFRetained<CFRunLoopSource>,
	route: Rc<Route>,
}
impl Forward {
	fn begin(
		overlay: Retained<NSWindow>,
		screen_point: CGPoint,
		target: Source,
		last_wheel: Rc<Cell<Option<Instant>>>,
	) -> Option<Self> {
		let Source { id, pid, bounds } = target;
		let window_point =
			CGPoint::new(screen_point.x - bounds.origin.x, screen_point.y - bounds.origin.y);
		let set_window_location = window_location_setter()?;
		let route = Rc::new(Route {
			overlay,
			screen_point,
			window_point,
			number: i64::from(id),
			last_wheel,
			pid,
			set_window_location,
			tap: OnceCell::new(),
		});
		let main = CFRunLoop::main()?;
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
		}?;
		let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0)?;

		route.tap.get_or_init(|| tap);
		main.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });

		Some(Self { source, route })
	}
}

impl Drop for Forward {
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
	last_wheel: Rc<Cell<Option<Instant>>>,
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

	// Keep vertical deltas and gesture phases. Posting directly
	// to the source window leaves the physical pointer and overlay hit region in place.
	if let Some(wheel) = CGEvent::new_copy(Some(unsafe { event.as_ref() })) {
		route.last_wheel.set(Some(Instant::now()));

		// Lateral drift on a trackpad can move a table out of vertical alignment.
		for field in [
			CGEventField::ScrollWheelEventDeltaAxis2,
			CGEventField::ScrollWheelEventPointDeltaAxis2,
			CGEventField::ScrollWheelEventFixedPtDeltaAxis2,
		] {
			CGEvent::set_integer_value_field(Some(&wheel), field, 0);
		}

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

fn window_location_setter() -> Option<SetWindowLocation> {
	// AppKit uses a window-relative event location to find the scroll view.
	// Core Graphics exposes its setter as a private symbol.
	let symbol = unsafe { libc::dlsym(RTLD_DEFAULT, c"CGEventSetWindowLocation".as_ptr()) };

	NonNull::new(symbol)
		.map(|symbol| unsafe { mem::transmute::<*mut c_void, SetWindowLocation>(symbol.as_ptr()) })
}
