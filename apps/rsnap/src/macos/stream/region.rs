//! Track a native-resolution patch around the pointer. A configuration acknowledgment
//! can precede its pixels, so each buffer carries its own ScreenCaptureKit rectangle.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_channel::Sender;
use block2::RcBlock;
use objc2::Message;
use objc2::rc::{self, Retained};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_core_foundation::{CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::CGRectContainsPoint;
use objc2_core_graphics::CGRectIntersectsRect;
use objc2_core_graphics::{CGRectMakeWithDictionaryRepresentation, CGRectUnion};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
	SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamFrameInfoScreenRect,
	SCStreamFrameInfoStatus,
};

use super::Output;
use crate::macos::{capture, export::ScreenshotFormat};
use rsnap_capture_core::MonitorRect;

const TILE_POINTS: f64 = 256.;
const CROP_INSET: f64 = TILE_POINTS / 4.;
const MAX_CROP_AREA: f64 = 3. * TILE_POINTS * TILE_POINTS;
// A new native crop normally delivers its first complete frame in 30–40 ms.
const CROP_LEAD: Duration = Duration::from_millis(40);

pub(super) struct FrameRegion {
	initial: CGRect,
	scale: f64,
	offset: OnceLock<CGPoint>,
}
impl FrameRegion {
	pub(super) fn new(initial: CGRect, scale: f32) -> Self {
		Self { initial, scale: scale.into(), offset: OnceLock::new() }
	}
	pub(super) fn read(&self, sample: &CMSampleBuffer, pixels: &CVPixelBuffer) -> Option<CGRect> {
		unsafe {
			let attachments = sample.sample_attachments_array(false)?;

			if attachments.count() == 0 {
				return None;
			}

			let dict =
				attachments.value_at_index(0).cast::<CFDictionary<CFString, CFType>>().as_ref()?;
			let status = dict.get(SCStreamFrameInfoStatus.as_ref())?.downcast::<CFNumber>().ok()?;

			if status.as_i64()? != SCFrameStatus::Complete.0 as i64 {
				return None;
			}

			let value =
				dict.get(SCStreamFrameInfoScreenRect.as_ref())?.downcast::<CFDictionary>().ok()?;
			let mut rect = CGRect::ZERO;

			if !CGRectMakeWithDictionaryRepresentation(Some(&value), &mut rect)
				|| (rect.size.width * self.scale).round() as usize != CVPixelBufferGetWidth(pixels)
				|| (rect.size.height * self.scale).round() as usize
					!= CVPixelBufferGetHeight(pixels)
			{
				return None;
			}

			Some(self.local_rect(rect))
		}
	}

	fn local_rect(&self, rect: CGRect) -> CGRect {
		// The first frame establishes the translation from screen to display coordinates.
		let offset = self.offset.get_or_init(|| {
			CGPoint::new(
				rect.origin.x - self.initial.origin.x,
				rect.origin.y - self.initial.origin.y,
			)
		});
		// ScreenCaptureKit can report a pixel boundary one ULP past its actual position.
		let align = |points: f64| (points * self.scale).round() / self.scale;

		CGRect::new(
			CGPoint::new(align(rect.origin.x - offset.x), align(rect.origin.y - offset.y)),
			CGSize::new(align(rect.size.width), align(rect.size.height)),
		)
	}
}

pub(super) struct PointerRegion {
	pub(super) monitor: MonitorRect,
	request: Mutex<Request>,
	operation: Mutex<()>,
	stopped: AtomicBool,
}
impl PointerRegion {
	pub(super) fn new(monitor: MonitorRect, point: CGPoint) -> (Self, CGRect) {
		let rect = centered(monitor, point);
		let now = Instant::now();

		(
			Self {
				monitor,
				request: Mutex::new(Request {
					applied: rect,
					preceding: rect,
					pending: None,
					last_move: (point, now),
					anchor: (point, now),
				}),
				operation: Mutex::new(()),
				stopped: AtomicBool::new(false),
			},
			rect,
		)
	}
	pub(super) fn configure(&self, config: &SCStreamConfiguration, rect: CGRect) {
		let scale = f64::from(self.monitor.scale_factor());

		unsafe {
			config.setSourceRect(rect);
			config.setWidth((rect.size.width * scale).round() as usize);
			config.setHeight((rect.size.height * scale).round() as usize);
			config.setMinimumFrameInterval(objc2_core_media::kCMTimeZero);
			config.setQueueDepth(3);
			config.setShowsCursor(false);
		}
	}
	pub(super) fn track(self: &Arc<Self>, point: CGPoint, stream: &SCStream, wake: &Sender<()>) {
		let mut request = self.request.lock().expect("pointer region");
		let Some(next) = request.next_crop(self.monitor, point) else { return };

		if CGRectIntersectsRect(request.applied, next) {
			drop(request);

			self.submit(next, stream, wake);

			return;
		}

		// AppKit can deliver several distant pointer positions in one event batch.
		// Submit only its latest destination before ScreenCaptureKit starts moving the crop.
		request.pending = Some(PendingCrop::Queued(point));

		drop(request);

		let owner = Arc::downgrade(self);
		let stream = stream.retain();
		let wake = wake.clone();
		let send = RcBlock::new(move || {
			let Some(region) = owner.upgrade() else { return };

			if region.stopped.load(Ordering::Acquire) {
				return;
			}

			let next = region.request.lock().expect("pointer region").take_queued(
				region.monitor,
				point,
				next,
			);

			if let Some(next) = next {
				region.submit(next, &stream, &wake);
			}
		});
		let main = CFRunLoop::main().expect("AppKit has a main run loop");

		unsafe { main.perform_block(kCFRunLoopCommonModes.map(|s| s.as_ref()), Some(&send)) };
		main.wake_up();
	}
	fn submit(self: &Arc<Self>, next: CGRect, stream: &SCStream, wake: &Sender<()>) {
		let owner = Arc::downgrade(self);
		let stream = StreamTransfer { stream: stream.retain(), _output: None };
		let wake = wake.clone();

		smol::unblock(move || {
			let Some(region) = owner.upgrade() else { return };
			let _operation = region.operation.lock().expect("pointer stream operation");

			if !region.stopped.load(Ordering::Acquire) {
				stream.update(&region, next, wake);
			}
		})
		.detach();
	}

	pub(super) fn stop(self: Arc<Self>, stream: &SCStream, output: Retained<Output>) {
		self.stopped.store(true, Ordering::Release);

		let stream = StreamTransfer { stream: stream.retain(), _output: Some(output) };

		smol::unblock(move || {
			let _operation = self.operation.lock().expect("pointer stream operation");

			stream.stop();
		})
		.detach();
	}
}

struct StreamTransfer {
	stream: Retained<SCStream>,
	// Keep the sample receiver alive until the worker initiates stop.
	_output: Option<Retained<Output>>,
}

// ScreenCaptureKit creates the stream before it reaches the UI owner. The UI
// only retains it for these tasks. The region serializes every update and stop.
unsafe impl Send for StreamTransfer {}

impl StreamTransfer {
	fn update(self, region: &Arc<PointerRegion>, next: CGRect, wake: Sender<()>) {
		rc::autoreleasepool(|_| {
			let config = capture::stream_configuration(ScreenshotFormat::Sdr);

			region.configure(&config, next);

			let owner = Arc::downgrade(region);
			let completion = RcBlock::new(move |error: *mut NSError| {
				let Some(region) = owner.upgrade() else { return };

				if region.stopped.load(Ordering::Acquire) {
					return;
				}
				if let Some(error) = unsafe { error.as_ref() } {
					tracing::warn!(message = %error.localizedDescription(), "Cannot move live sampling region");
				}

				finish_crop(&region.request, error.is_null().then_some(next), &wake);
			});

			unsafe {
				self.stream.updateConfiguration_completionHandler(&config, Some(&completion))
			};
		});
	}

	fn stop(self) {
		rc::autoreleasepool(|_| unsafe { self.stream.stopCaptureWithCompletionHandler(None) });
	}
}

struct Request {
	applied: CGRect,
	preceding: CGRect,
	pending: Option<PendingCrop>,
	last_move: (CGPoint, Instant),
	anchor: (CGPoint, Instant),
}
impl Request {
	fn ahead(&mut self, point: CGPoint) -> CGPoint {
		let (previous, at) = self.last_move;

		if previous == point {
			return point;
		}

		let now = Instant::now();

		self.last_move = (point, now);

		if let Some(pending) = &mut self.pending {
			*pending = PendingCrop::PointerMoved;
		}

		let elapsed = now.duration_since(at);
		let step = (point.x - previous.x).hypot(point.y - previous.y);

		if elapsed >= CROP_LEAD || step > CROP_INSET {
			self.anchor = (point, now);

			return point;
		}

		// Estimate motion over elapsed time because AppKit can deliver moves in bursts.
		let window = CROP_LEAD / 4;
		let (origin, from) = self.anchor;
		let observed = now.duration_since(from).max(window);
		let vx = (point.x - origin.x) / observed.as_secs_f64();
		let vy = (point.y - origin.y) / observed.as_secs_f64();

		if now.duration_since(from) > window {
			self.anchor = (
				CGPoint::new(
					point.x - vx * window.as_secs_f64(),
					point.y - vy * window.as_secs_f64(),
				),
				now - window,
			);
		}

		let travel = vx.hypot(vy) * CROP_LEAD.as_secs_f64();

		if travel <= CROP_INSET {
			return point;
		}

		let lead = CROP_LEAD.as_secs_f64() * (TILE_POINTS / travel).min(1.);

		CGPoint::new(point.x + vx * lead, point.y + vy * lead)
	}
	fn next_crop(&mut self, monitor: MonitorRect, point: CGPoint) -> Option<CGRect> {
		if let Some(PendingCrop::Queued(latest)) = &mut self.pending {
			*latest = point;

			return None;
		}

		let previous = self.last_move.0;
		let ahead = self.ahead(point);

		if self.pending.is_some() {
			return None;
		}

		let rect = self.applied;
		let outside = |p, origin, size: f64, extent| {
			let margin = (size * 0.25_f64).min(CROP_INSET);

			(origin > 0. && p < origin + margin)
				|| (origin + size < extent && p >= origin + size - margin)
		};
		let needs_crop = |p: CGPoint| {
			outside(p.x, rect.origin.x, rect.size.width, f64::from(monitor.width))
				|| outside(p.y, rect.origin.y, rect.size.height, f64::from(monitor.height))
		};

		if !needs_crop(point) && !needs_crop(ahead) {
			return None;
		}

		let target = CGRectUnion(centered(monitor, point), centered(monitor, ahead));
		let span = CGRectUnion(rect, target);
		let next = if span.size.width * span.size.height <= MAX_CROP_AREA {
			span
		} else if CGRectContainsPoint(self.preceding, point)
			&& CGRectContainsPoint(rect, previous)
			&& !CGRectIntersectsRect(rect, target)
		{
			// A return to the preceding crop can keep both visited endpoints live.
			jump_span(monitor, previous, point).unwrap_or(target)
		} else {
			target
		};

		if next == rect {
			return None;
		}

		self.pending = Some(PendingCrop::Unchanged);

		Some(next)
	}

	fn take_queued(
		&mut self,
		monitor: MonitorRect,
		first: CGPoint,
		rect: CGRect,
	) -> Option<CGRect> {
		let Some(PendingCrop::Queued(latest)) = self.pending.take() else { return None };

		if latest == first {
			self.pending = Some(PendingCrop::Unchanged);

			Some(rect)
		} else {
			self.next_crop(monitor, latest)
		}
	}
}

enum PendingCrop {
	Queued(CGPoint),
	Unchanged,
	PointerMoved,
}

/// The core repeats pixels at real display edges. Never extend an interior tile edge.
pub(super) fn covers(rect: CGRect, monitor: MonitorRect, point: CGPoint, side: u32) -> bool {
	let scale = f64::from(monitor.scale_factor());
	let half = f64::from(side / 2);
	let covers_axis = |p: f64, origin: f64, length: f64, extent: u32| {
		let last = (f64::from(extent) * scale).round() - 1.;
		let pixel = (p * scale).floor().min(last);

		(pixel - half).max(0.) >= (origin * scale).round()
			&& (pixel + half).min(last) < ((origin + length) * scale).round()
	};

	covers_axis(point.x, rect.origin.x, rect.size.width, monitor.width)
		&& covers_axis(point.y, rect.origin.y, rect.size.height, monitor.height)
}

fn finish_crop(state: &Mutex<Request>, applied: Option<CGRect>, wake: &Sender<()>) {
	let mut request = state.lock().expect("pointer region");
	let moved = matches!(request.pending.take(), Some(PendingCrop::PointerMoved));

	if let Some(rect) = applied {
		request.preceding = request.applied;
		request.applied = rect;
	}

	drop(request);

	// A failed request can still have deferred a pointer move on a static display.
	if applied.is_some() || moved {
		let _ = wake.try_send(());
	}
}

// Leave room for motion at both endpoints within the planner's tracking inset.
fn jump_span(monitor: MonitorRect, a: CGPoint, b: CGPoint) -> Option<CGRect> {
	let axis = |a: f64, b: f64, bound: u32| {
		let distance = (a - b).abs();
		let jitter = CROP_INSET / 4.;
		let pad = (distance / 2. + 2. * jitter).min(CROP_INSET + jitter);
		let low = (a.min(b) - pad).floor().max(0.);
		let high = ((a.max(b) + pad).ceil() + 1.).min(f64::from(bound));

		(low, high - low)
	};
	let (x, width) = axis(a.x, b.x, monitor.width);
	let (y, height) = axis(a.y, b.y, monitor.height);

	(width * height <= MAX_CROP_AREA)
		.then(|| CGRect::new(CGPoint::new(x, y), CGSize::new(width, height)))
}

fn centered(monitor: MonitorRect, point: CGPoint) -> CGRect {
	let size = CGSize::new(
		f64::from(monitor.width).min(TILE_POINTS),
		f64::from(monitor.height).min(TILE_POINTS),
	);
	let origin = |p: f64, size: f64, extent: u32| {
		(p - size / 2.).round().clamp(0., f64::from(extent) - size)
	};

	CGRect::new(
		CGPoint::new(
			origin(point.x, size.width, monitor.width),
			origin(point.y, size.height, monitor.height),
		),
		size,
	)
}

#[cfg(test)]
mod tests {
	use crate::macos::stream::region::{
		self, CGPoint, CGRect, CGSize, FrameRegion, MAX_CROP_AREA, MonitorRect, PendingCrop,
		PointerRegion,
	};
	use rsnap_capture_core::GlobalPoint;

	impl PointerRegion {
		fn next_crop(&self, point: CGPoint) -> Option<CGRect> {
			self.request.lock().unwrap().next_crop(self.monitor, point)
		}
	}

	#[test]
	fn aligns_reported_crop_geometry_to_the_native_pixel_grid() {
		let first = CGRect::new(CGPoint::new(933., 302.), CGSize::new(256., 256.));
		let geometry = FrameRegion::new(first, 2.);

		assert_eq!(geometry.local_rect(first), first);

		let reported = CGRect::new(
			CGPoint::new(1_372., 265.0_f64.next_up()),
			CGSize::new(312.0_f64.next_down(), 592.0_f64.next_up()),
		);
		let local = geometry.local_rect(reported);

		assert_eq!(local, CGRect::new(CGPoint::new(1_372., 265.), CGSize::new(312., 592.)));
		assert_eq!(((429.5 - local.origin.y) * 2.).floor(), 329.);

		let half_point = CGRect::new(CGPoint::new(12.5, 9.5), CGSize::new(72.5, 26.5));

		assert_eq!(geometry.local_rect(half_point), half_point);
	}

	#[test]
	fn a_queued_jump_uses_the_last_point_even_if_it_returns_home() {
		let monitor = MonitorRect {
			id: 1,
			origin: GlobalPoint::new(0, 0),
			width: 2_560,
			height: 1_080,
			scale_factor_x1000: 2_000,
		};
		let home = CGPoint::new(20., 20.);
		let via = CGPoint::new(1_650., 1_000.);
		let far = CGPoint::new(2_450., 200.);

		for end in [home, via, far] {
			let (region, initial) = PointerRegion::new(monitor, home);
			let mut r = region.request.lock().unwrap();
			let first = r.next_crop(monitor, via).unwrap();

			assert!(!objc2_core_graphics::CGRectIntersectsRect(initial, first));

			r.pending = Some(PendingCrop::Queued(via));

			for point in [far, via, end] {
				assert!(r.next_crop(monitor, point).is_none());
			}

			let next = r.take_queued(monitor, via, first);

			if end == home {
				assert!(next.is_none() && r.pending.is_none());
			} else {
				assert!(region::covers(next.unwrap(), monitor, end, 9));
				assert!(matches!(r.pending, Some(PendingCrop::Unchanged)));
			}
		}
	}

	#[test]
	fn a_far_return_keeps_both_endpoints_live_within_the_crop_budget() {
		let monitor = MonitorRect {
			id: 1,
			origin: GlobalPoint::new(0, 0),
			width: 2_560,
			height: 1_080,
			scale_factor_x1000: 2_000,
		};
		let a = CGPoint::new(80.5, 230.5);
		let b = CGPoint::new(1_480.5, 230.5);
		let (region, _) = PointerRegion::new(monitor, a);
		let (wake, _receiver) = async_channel::bounded(1);
		let first = region.next_crop(b).unwrap();

		assert_eq!(first, region::centered(monitor, b));

		region::finish_crop(&region.request, Some(first), &wake);

		let returning = region.next_crop(a).unwrap();

		assert!(returning.size.width * returning.size.height <= MAX_CROP_AREA);

		for p in [a, b] {
			assert!(region::covers(returning, monitor, p, 9));
		}

		region::finish_crop(&region.request, Some(returning), &wake);

		assert!(region.next_crop(CGPoint::new(b.x + 8., b.y - 8.)).is_none());

		let far = CGPoint::new(2_440.5, 1_000.5);

		assert_eq!(region.next_crop(far), Some(region::centered(monitor, far)));
	}

	#[test]
	fn failed_crop_reconsiders_deferred_moves_without_retrying_a_parked_pointer() {
		let monitor = MonitorRect {
			id: 1,
			origin: GlobalPoint::new(0, 0),
			width: 2_560,
			height: 1_080,
			scale_factor_x1000: 2_000,
		};
		let start = CGPoint::new(12.5, 12.5);
		let via = CGPoint::new(2_547.5, 1_067.5);
		let end = CGPoint::new(2_547.5, 12.5);

		// Include a redirect back to the originally requested location.
		for moves in [vec![end], vec![end, via], vec![via]] {
			let (region, initial) = PointerRegion::new(monitor, start);
			let (wake, receiver) = async_channel::bounded(1);

			assert!(region.next_crop(via).is_some());

			for &point in &moves {
				assert!(region.next_crop(point).is_none());
			}

			region::finish_crop(&region.request, None, &wake);

			assert_eq!(region.request.lock().unwrap().applied, initial);

			if moves == [via] {
				assert!(receiver.try_recv().is_err());

				continue;
			}

			receiver.try_recv().expect("The deferred move must wake its reader on a static screen");

			let latest = *moves.last().unwrap();
			let retry = region.next_crop(latest).expect("The reader must request the latest point");

			assert!(region::covers(retry, monitor, latest, 9));
			assert!(region.next_crop(latest).is_none());

			region::finish_crop(&region.request, None, &wake);

			assert!(receiver.try_recv().is_err());

			let retry = region.next_crop(latest).unwrap();

			region::finish_crop(&region.request, Some(retry), &wake);

			receiver.try_recv().expect("Successful configuration must continue to wake the reader");

			assert_eq!(region.request.lock().unwrap().applied, retry);
		}
	}
}
