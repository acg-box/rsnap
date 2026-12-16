//! Coalesce pointer and sample changes at the capture display's refresh rate.
#[cfg(all(test, feature = "hud-bench"))]
mod tests {
	use crate::macos::overlay::display_clock::Change;

	#[test]
	fn hidden_samples_do_not_wake_the_clock_or_block_pointer_updates() {
		for (busy, dragging) in [(false, true), (true, false), (true, true)] {
			assert!(!Change::Sample.needs_frame(busy, dragging));
			assert!(Change::Pointer.needs_frame(busy, dragging));
		}

		assert!(Change::Sample.needs_frame(false, false));
		assert!(Change::Pointer.needs_frame(false, false));
	}
}

use std::cell::{Cell, RefCell};
#[cfg(feature = "hud-bench")]
use std::io::{BufWriter, Write as _};

use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use objc2::{
	DefinedClass as _, MainThreadMarker, MainThreadOnly as _, rc::Retained, runtime::NSObject,
};
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::{CADisplayLink, CATransaction};

use crate::macos::overlay::Overlay;
use crate::macos::platform;
use rsnap_capture_core::CaptureMode;

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind = objc2::MainThreadOnly]
	#[name = "RsnapLiveDisplayTarget"]
	#[ivars = Frame]
	struct Target;
	impl Target {
		#[unsafe(method(displayTick:))]
		fn display_tick(&self, link: &CADisplayLink) {
			let state = self.ivars();
			let Some(mut change) = state.pending.take() else {
				link.setPaused(true);
				return;
			};
			#[cfg(feature = "hud-bench")]
			let began = objc2_quartz_core::CACurrentMediaTime();
			#[cfg(feature = "hud-bench")]
			let mut ready = began;
			#[cfg(feature = "hud-bench")]
			let mut x = -1;

			let _ = state.overlay.update_in(&mut *state.app.borrow_mut(), |overlay, window, cx| {
				if overlay.drain_native_pointer(window, cx) { change = Change::Pointer; }
				if overlay.core.scene_model().mode == CaptureMode::Live && !overlay.busy {
					match change {
						Change::Pointer if overlay.material.is_none() => cx.notify(),
						Change::Pointer => overlay.update_live(window),
						#[cfg(feature = "hud-bench")]
						Change::Sample => overlay.refresh_sample(cx),
					}
					#[cfg(feature = "hud-bench")]
					{
						ready = objc2_quartz_core::CACurrentMediaTime();
						x = f32::from(overlay.pointer.x).floor() as i32;
					}
					// Coalesce selection drags until the next display tick.
					if overlay.shows_sampler() {
						CATransaction::flush();
					}
				}
			});
			#[cfg(feature = "hud-bench")]
			record_frame(began, Some(link.targetTimestamp()), ready, x, change == Change::Pointer);
		}
	}
);

#[cfg(feature = "hud-bench")]
thread_local! { static TRACE: RefCell<Option<Vec<TickTimes>>> = const { RefCell::new(None) }; }

#[cfg(feature = "hud-bench")]
thread_local! {
	static LAST_DELIVERY: Cell<Option<(f32, Delivery)>> = const { Cell::new(None) };
	static LAST_INPUT: Cell<(Option<Delivery>, f64)> = const { Cell::new((None, 0.)) };
}

#[cfg(feature = "hud-bench")]
pub(in crate::macos) struct TickTimes {
	pub began: f64,
	pub target: Option<f64>,
	pub ready: f64,
	pub completed: f64,
	flush: Option<(f64, f64)>,
	pub pointer_x: i32,
	pub received: f64,
	pub input_source: &'static str,
	pub event_at: Option<f64>,
	pub applied: f64,
	pub moved: bool,
}

pub(super) struct DisplayClock {
	target: Retained<Target>,
	link: Retained<CADisplayLink>,
}
impl DisplayClock {
	pub fn new(screen: &NSScreen, window: &Window, cx: &Context<Overlay>) -> Self {
		let frame = Frame {
			pending: Cell::new(None),

			overlay: cx.weak_entity(),
			app: RefCell::new(window.to_async(cx)),
		};
		let alloc = Target::alloc(MainThreadMarker::from(screen)).set_ivars(frame);
		let target: Retained<Target> = unsafe { objc2::msg_send![super(alloc), init] };
		let link =
			unsafe { screen.displayLinkWithTarget_selector(&target, objc2::sel!(displayTick:)) };

		if let Some(mut range) = platform::frame_rate_range(screen) {
			range.preferred = range.maximum;

			link.setPreferredFrameRateRange(range);
		}

		link.setPaused(true);
		unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };

		Self { target, link }
	}
	pub fn request(&self, change: Change) {
		let pending = &self.target.ivars().pending;

		pending.set(pending.get().max(Some(change)));

		if self.link.isPaused() {
			self.link.setPaused(false);
		}
	}
}

impl Drop for DisplayClock {
	fn drop(&mut self) {
		self.link.invalidate();
	}
}

#[cfg(feature = "hud-bench")]
#[derive(Clone, Copy)]
struct Delivery {
	received: f64,
	source: &'static str,
	// Device reads at run-loop boundaries have no corresponding NSEvent.
	event_at: Option<f64>,
}

struct Frame {
	pending: Cell<Option<Change>>,

	overlay: WeakEntity<Overlay>,
	app: RefCell<AsyncWindowContext>,
}

// Each change includes the work of all preceding variants.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Change {
	#[cfg(feature = "hud-bench")]
	Sample,
	Pointer,
}
impl Change {
	pub(super) fn needs_frame(self, busy: bool, dragging: bool) -> bool {
		self == Self::Pointer || (!busy && !dragging)
	}
}

#[cfg(feature = "hud-bench")]
pub(super) fn record_frame(
	began: f64,
	target: Option<f64>,
	ready: f64,
	pointer_x: i32,
	moved: bool,
) {
	let (delivery, applied) = LAST_INPUT.get();
	let completed = objc2_quartz_core::CACurrentMediaTime();

	TRACE.with_borrow_mut(|trace| {
		if let Some(trace) = trace {
			trace.push(TickTimes {
				began,
				target,
				ready,
				completed,
				flush: None,
				pointer_x,
				received: delivery.map_or(0., |v| v.received),
				input_source: delivery.map_or("", |v| v.source),
				event_at: delivery.and_then(|v| v.event_at),
				applied,
				moved,
			});
		}
	});
}

#[cfg(feature = "hud-bench")]
pub(super) fn record_input(x: f32) {
	let delivery = LAST_DELIVERY.take().filter(|(point, _)| *point == x).map(|(_, v)| v);

	LAST_INPUT.set((delivery, objc2_quartz_core::CACurrentMediaTime()));
}

#[cfg(feature = "hud-bench")]
pub(in crate::macos) fn write_trace(path: &std::ffi::OsStr) -> std::io::Result<()> {
	let mut out = BufWriter::new(std::fs::File::create(path)?);

	writeln!(
		out,
		"x,received,began,ready,completed,flush_began,flush_ended,target,input_source,event_timestamp"
	)?;

	for t in finish_trace().into_iter().filter(|t| t.moved && t.received > 0.) {
		let (begin, end) = t.flush.unwrap_or_default();

		writeln!(
			out,
			"{},{:.9},{:.9},{:.9},{:.9},{begin:.9},{end:.9},{:.9},{},{}",
			t.pointer_x,
			t.received,
			t.began,
			t.ready,
			t.completed,
			t.target.unwrap_or_default(),
			t.input_source,
			t.event_at.map(|t| format!("{t:.9}")).unwrap_or_default()
		)?;
	}

	out.flush()
}

#[cfg(feature = "hud-bench")]
pub(in crate::macos) fn record_hover_flush(x: i32, began: f64) {
	let end = objc2_quartz_core::CACurrentMediaTime();

	TRACE.with_borrow_mut(|trace| {
		if let Some(frame) = trace.as_mut().and_then(|frames| frames.last_mut())
			&& frame.moved
			&& frame.pointer_x == x
		{
			frame.flush = Some((began, end));
		}
	});
}

#[cfg(feature = "hud-bench")]
pub(in crate::macos) fn record_delivery(x: f32, source: &'static str, event_at: Option<f64>) {
	let received = objc2_quartz_core::CACurrentMediaTime();

	LAST_DELIVERY
		.set(Some((x, Delivery { received, source, event_at: event_at.filter(|t| *t > 0.) })));
}

#[cfg(feature = "hud-bench")]
pub(in crate::macos) fn start_trace() {
	TRACE.set(Some(Vec::new()));
}

#[cfg(feature = "hud-bench")]
pub(in crate::macos) fn finish_trace() -> Vec<TickTimes> {
	TRACE.take().unwrap_or_default()
}
