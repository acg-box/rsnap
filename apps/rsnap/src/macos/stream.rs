mod direct;
#[cfg(feature = "hud-bench")]
mod region;

use std::ops::Deref;
use std::ptr;
use std::ptr::NonNull;
use std::slice;
use std::sync::{Arc, Mutex};

use async_channel::Receiver;
use async_channel::Sender;
use block2::RcBlock;
use image::RgbaImage;
use objc2::{
	AnyThread as _, DefinedClass as _,
	rc::Retained,
	runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_foundation::CFDictionary;
use objc2_core_foundation::CFRetained;
#[cfg(feature = "hud-bench")]
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_core_graphics::CGImage;
#[cfg(any(debug_assertions, feature = "hud-bench"))]
use objc2_core_media::CMClock;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
	CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
	CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
	CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::NSError;
use objc2_foundation::{NSDictionary, NSNumber, NSString};
use objc2_screen_capture_kit::{
	SCContentFilter, SCStream, SCStreamConfiguration, SCStreamOutput, SCStreamOutputType,
};
use objc2_screen_capture_kit::{
	SCFrameStatus, SCStreamFrameInfoDisplayTime, SCStreamFrameInfoStatus,
};

use crate::macos::capture::HdrRegion;
use rsnap_capture_core::RectPoints;
use rsnap_capture_core::RgbaExportImage;
use rsnap_capture_core::{BgraFrameView, DisplayPointRect, MonitorRect, Rgb};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[name = "RsnapScreenOutput"]
	#[ivars = Arc<Latest>]
	struct Output;
	unsafe impl NSObjectProtocol for Output {}
	unsafe impl SCStreamOutput for Output {
		#[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
		unsafe fn receive(&self,_stream:&SCStream, sample:&CMSampleBuffer,kind:SCStreamOutputType) {
			if kind==SCStreamOutputType::Screen && let Some(image)=unsafe{sample.image_buffer()} {
				let frame = match &self.ivars().source {
					Source::Desktop => {
						let Some(tick) = display_tick(sample) else { return };

						StreamFrame::Desktop(ScreenPixels(image), tick)
					},
					Source::Direct(format) => {
						let Some(frame) = format.read(sample, ScreenPixels(image)) else { return };
						frame
					}
					#[cfg(feature = "hud-bench")]
					Source::Pointer { mapping, .. } => {
						let Some(rect) = mapping.read(sample, &image) else { return };
						let Some(mut pixels) = ReadPixels::new(ScreenPixels(image)) else { return };
						if self.ivars().timed_frames.get().is_some() {
							pixels.display_time = display_time(sample);
						}
						StreamFrame::Pointer(Arc::new(pixels), rect)
					}
				};
				self.ivars().publish(frame);
			}
		}
	}
);

enum Source {
	Desktop,
	Direct(direct::Format),
	#[cfg(feature = "hud-bench")]
	Pointer {
		mapping: region::FrameRegion,
		region: Arc<region::PointerRegion>,
	},
}

#[derive(Clone)]
enum StreamFrame {
	Desktop(ScreenPixels, u64),
	Direct(Arc<ReadPixels>, u64),
	#[cfg(feature = "hud-bench")]
	Pointer(Arc<ReadPixels>, CGRect),
}
#[cfg(feature = "hud-bench")]
impl StreamFrame {
	fn sample(
		&self,
		monitor: MonitorRect,
		point: CGPoint,
		loupe: Option<u32>,
	) -> (Option<Rgb>, Option<RgbaImage>) {
		match self {
			Self::Pointer(pixels, rect)
				if region::covers(*rect, monitor, point, loupe.unwrap_or(1)) =>
			{
				let Some(frame) = pixels.view() else { return (None, None) };

				sample(
					frame,
					DisplayPointRect::new(0., 0., rect.size.width, rect.size.height),
					point.x - rect.origin.x,
					point.y - rect.origin.y,
					loupe,
				)
			},
			Self::Desktop(pixels, _) => {
				pixels.pointer_sample(monitor, point.x as f32, point.y as f32, loupe)
			},
			_ => (None, None),
		}
	}
}

pub(super) struct Latest {
	#[cfg(feature = "hud-bench")]
	timed_frames: std::sync::OnceLock<Sender<()>>,
	#[cfg(feature = "hud-bench")]
	received: std::sync::atomic::AtomicU64,
	frames: Mutex<Frames>,
	source: Source,
	wake: Sender<()>,
}
impl Latest {
	fn publish(&self, frame: StreamFrame) {
		#[cfg(feature = "hud-bench")]
		let comparison = frame.clone();
		let previous = {
			let mut frames = self.frames.lock().expect("frame mutex poisoned");

			// Retain the displayed generation when callbacks arrive out of order.
			if let (
				Some(StreamFrame::Direct(_, previous) | StreamFrame::Desktop(_, previous)),
				StreamFrame::Direct(_, tick) | StreamFrame::Desktop(_, tick),
			) = (&frames.current, &frame)
				&& tick <= previous
			{
				return;
			}

			let previous = frames.current.replace(frame);
			#[cfg(feature = "hud-bench")]
			let previous = (previous, frames.interest);

			previous
		};

		#[cfg(not(feature = "hud-bench"))]
		drop(previous);

		#[cfg(feature = "hud-bench")]
		self.received.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

		#[cfg(feature = "hud-bench")]
		if let Some(wake) = self.timed_frames.get() {
			let _ = wake.try_send(());
		}

		#[cfg(feature = "hud-bench")]
		if same_pointer_patch(previous.0.as_ref(), &comparison, previous.1) {
			return;
		}

		let _ = self.wake.try_send(());
	}

	#[cfg(feature = "hud-bench")]
	pub fn received(&self) -> u64 {
		self.received.load(std::sync::atomic::Ordering::Relaxed)
	}
	pub fn snapshot(&self) -> Option<ScreenPixels> {
		match &self.frames.lock().ok()?.current {
			Some(StreamFrame::Desktop(pixels, _)) => Some(pixels.clone()),
			_ => None,
		}
	}
}

/// ScreenCaptureKit publishes immutable pixel buffers. Each reader retains the
/// buffer and balances its Core Video read lock before releasing the reference.
#[derive(Clone)]
pub(super) struct ScreenPixels(pub CFRetained<CVPixelBuffer>);
impl ScreenPixels {
	pub fn pointer_sample(
		&self,
		m: MonitorRect,
		x: f32,
		y: f32,
		loupe: Option<u32>,
	) -> (Option<Rgb>, Option<RgbaImage>) {
		self.with_pixels(|frame| sample(frame, local_rect(m), x.into(), y.into(), loupe))
			.unwrap_or_default()
	}
	pub fn native_image(&self) -> Option<CFRetained<CGImage>> {
		#[link(name = "VideoToolbox", kind = "framework")]
		unsafe extern "C" {
			fn VTCreateCGImageFromCVPixelBuffer(
				buffer: &CVPixelBuffer,
				options: *const CFDictionary,
				out: *mut *mut CGImage,
			) -> i32;
		}

		let mut image = ptr::null_mut();
		let status = unsafe { VTCreateCGImageFromCVPixelBuffer(&self.0, ptr::null(), &mut image) };

		if status != 0 {
			return None;
		}

		NonNull::new(image).map(|p| unsafe { CFRetained::from_raw(p) })
	}
	pub fn crop(&self, rect: RectPoints) -> Option<RgbaExportImage> {
		self.with_pixels(|frame| frame.crop_rgba(rect))?
	}
	pub(super) fn with_pixels<T>(&self, read: impl FnOnce(BgraFrameView<'_>) -> T) -> Option<T> {
		let pixels = ReadPixels::new(self.clone())?;

		Some(read(pixels.view()?))
	}
}

unsafe impl Send for ScreenPixels {}

unsafe impl Sync for ScreenPixels {}

pub(super) struct LiveFeed {
	pub hdr_region: Option<HdrRegion>,
	stream: Retained<SCStream>,
	output: Retained<Output>,
	pub wake: Receiver<()>,
	started: Receiver<Result<(), String>>,
}
// The stream is constructed on the ScreenCaptureKit callback queue and moved once
// to the GPUI owner. Only that owner reads its output and initiates stop.
unsafe impl Send for LiveFeed {}

impl LiveFeed {
	pub fn start(filter: &SCContentFilter, config: &SCStreamConfiguration) -> Result<Self, String> {
		Self::open(filter, config, Source::Desktop)
	}
	pub fn start_direct(
		filter: &SCContentFilter,
		config: &SCStreamConfiguration,
		monitor: MonitorRect,
	) -> Result<Self, String> {
		unsafe { config.setMinimumFrameInterval(objc2_core_media::kCMTimeZero) };

		Self::open(filter, config, Source::Direct(direct::Format::new(monitor)))
	}
	#[cfg(feature = "hud-bench")]
	pub fn start_pointer(
		filter: &SCContentFilter,
		config: &SCStreamConfiguration,
		monitor: MonitorRect,
		point: CGPoint,
	) -> Result<Self, String> {
		let (region, rect) = region::PointerRegion::new(monitor, point);

		region.configure(config, rect);

		Self::open(
			filter,
			config,
			Source::Pointer {
				mapping: region::FrameRegion::new(rect, monitor.scale_factor()),
				region: Arc::new(region),
			},
		)
	}
	fn open(
		filter: &SCContentFilter,
		config: &SCStreamConfiguration,
		source: Source,
	) -> Result<Self, String> {
		unsafe {
			config.setQueueDepth(3);

			let stream = SCStream::initWithFilter_configuration_delegate(
				SCStream::alloc(),
				filter,
				config,
				None,
			);
			let (tx, wake) = async_channel::bounded(1);
			let alloc = Output::alloc().set_ivars(Arc::new(Latest {
				frames: Mutex::default(),
				source,
				wake: tx,
				#[cfg(feature = "hud-bench")]
				received: Default::default(),
				#[cfg(feature = "hud-bench")]
				timed_frames: Default::default(),
			}));
			let output: Retained<Output> = objc2::msg_send![super(alloc), init];

			stream
				.addStreamOutput_type_sampleHandlerQueue_error(
					ProtocolObject::from_ref(&*output),
					SCStreamOutputType::Screen,
					None,
				)
				.map_err(|e| e.localizedDescription().to_string())?;

			let (ack, started) = async_channel::bounded(1);
			let completion = RcBlock::new(move |error: *mut NSError| {
				let result =
					error.as_ref().map_or(Ok(()), |e| Err(e.localizedDescription().to_string()));
				let _ = ack.try_send(result);
			});

			stream.startCaptureWithCompletionHandler(Some(&completion));

			Ok(Self { stream, output, wake, started, hdr_region: None })
		}
	}

	/// Expose only a borrowed view of the exact unfiltered generation being verified.
	pub fn direct_frame<T>(
		&self,
		read: impl FnOnce(BgraFrameView<'_>, u64) -> Option<T>,
	) -> Option<T> {
		let StreamFrame::Direct(pixels, display_tick) = self.frames.lock().ok()?.current.clone()?
		else {
			return None;
		};

		read(pixels.view()?, display_tick)
	}

	#[cfg(feature = "hud-bench")]
	pub fn pointer_sample(
		&self,
		monitor: MonitorRect,
		x: f32,
		y: f32,
		loupe: Option<u32>,
	) -> (Option<Rgb>, Option<RgbaImage>) {
		let point = CGPoint::new(f64::from(x), f64::from(y));

		self.frame_at(point, loupe)
			.map_or((None, None), |frame| frame.sample(monitor, point, loupe))
	}

	#[cfg(feature = "hud-bench")]
	pub fn observe_frame_times(&self) -> Receiver<()> {
		let (tx, rx) = async_channel::bounded(1);

		self.timed_frames.set(tx).expect("one observer per regional stream");

		rx
	}

	#[cfg(feature = "hud-bench")]
	pub fn timed_pointer_patch(
		&self,
		monitor: MonitorRect,
		point: CGPoint,
		side: u32,
	) -> Option<(f64, RgbaImage)> {
		let frame = self.frame_at(point, Some(side))?;
		let StreamFrame::Pointer(pixels, _) = &frame else { return None };
		let time = pixels.display_time?;

		Some((time, frame.sample(monitor, point, Some(side)).1?))
	}

	#[cfg(feature = "hud-bench")]
	fn frame_at(&self, point: CGPoint, loupe: Option<u32>) -> Option<StreamFrame> {
		if let Source::Pointer { region, .. } = &self.output.ivars().source {
			region.track(point, &self.stream, &self.output.ivars().wake);
		}

		let mut state = self.frames.lock().expect("frame mutex poisoned");

		// Preserve the live capsule's input cadence while the magnifier is closed.
		state.interest = loupe.map(|side| (point, side));

		state.current.clone()
	}

	pub async fn first_frame(&mut self) -> Result<(), String> {
		self.started.recv().await.map_err(|_| "Screen capture stopped during startup.")??;

		self.wake
			.recv()
			.await
			.map_err(|_| "Screen capture closed before its first frame.".to_owned())
	}
	pub fn latest(&self) -> Arc<Latest> {
		self.output.ivars().clone()
	}
}

impl Deref for LiveFeed {
	type Target = Latest;
	fn deref(&self) -> &Latest {
		self.output.ivars()
	}
}

impl Drop for LiveFeed {
	fn drop(&mut self) {
		unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
	}
}

#[derive(Default)]
struct Frames {
	current: Option<StreamFrame>,
	#[cfg(feature = "hud-bench")]
	interest: Option<(CGPoint, u32)>,
}

// Hold the Core Video read lock for exactly as long as readers can see this native frame.
// For live pointer frames the capture callback takes the lock before publishing the frame.
struct ReadPixels {
	pixels: ScreenPixels,
	#[cfg(feature = "hud-bench")]
	display_time: Option<f64>,
}
impl ReadPixels {
	fn new(pixels: ScreenPixels) -> Option<Self> {
		if unsafe { CVPixelBufferLockBaseAddress(&pixels.0, CVPixelBufferLockFlags::ReadOnly) } != 0
		{
			return None;
		}

		Some(Self {
			pixels,
			#[cfg(feature = "hud-bench")]
			display_time: None,
		})
	}
	fn view(&self) -> Option<BgraFrameView<'_>> {
		let image = &self.pixels.0;

		unsafe {
			let base = NonNull::new(CVPixelBufferGetBaseAddress(image).cast::<u8>())?;
			let height = CVPixelBufferGetHeight(image);
			let stride = CVPixelBufferGetBytesPerRow(image);

			Some(BgraFrameView {
				width: CVPixelBufferGetWidth(image) as u32,
				height: height as u32,
				bytes_per_row: stride,
				bytes: slice::from_raw_parts(base.as_ptr(), stride.checked_mul(height)?),
			})
		}
	}
}

impl Drop for ReadPixels {
	fn drop(&mut self) {
		unsafe { CVPixelBufferUnlockBaseAddress(&self.pixels.0, CVPixelBufferLockFlags::ReadOnly) };
	}
}

// ScreenCaptureKit reports WindowServer display time in Mach absolute units.
#[cfg(any(debug_assertions, feature = "hud-bench"))]
pub(super) fn display_time(sample: &CMSampleBuffer) -> Option<f64> {
	Some(unsafe { CMClock::make_host_time_from_system_units(display_tick(sample)?).seconds() })
}

// The sampling core measures y from the bottom. Keep the top row inside its bounds.
pub(super) fn core_y(height: f64, top: f64) -> f64 {
	(height - top).min(height.next_down())
}

fn display_tick(sample: &CMSampleBuffer) -> Option<u64> {
	unsafe {
		if !sample.is_valid() || !sample.data_is_ready() {
			return None;
		}

		let attachments = sample.sample_attachments_array(false)?;

		if attachments.count() == 0 {
			return None;
		}

		let dict =
			attachments.value_at_index(0).cast::<NSDictionary<NSString, NSNumber>>().as_ref()?;
		let status = dict.objectForKey(SCStreamFrameInfoStatus)?;

		if status.integerValue() != SCFrameStatus::Complete.0 {
			return None;
		}

		let time = dict.objectForKey(SCStreamFrameInfoDisplayTime)?;

		Some(time.unsignedLongLongValue())
	}
}

// Always publish the newest buffer for pointer motion. A stationary HUD needs a
// wake only when the displayed pixels change. A new crop always wakes its reader.
#[cfg(feature = "hud-bench")]
fn same_pointer_patch(
	previous: Option<&StreamFrame>,
	new: &StreamFrame,
	interest: Option<(CGPoint, u32)>,
) -> bool {
	let (Some(StreamFrame::Pointer(a, old)), StreamFrame::Pointer(b, new), Some((point, side))) =
		(previous, new, interest)
	else {
		return false;
	};

	if old != new {
		return false;
	}

	let (Some(a), Some(b)) = (a.view(), b.view()) else {
		return false;
	};

	if a.width != b.width || a.height != b.height {
		return false;
	}

	let bounds = DisplayPointRect::new(0., 0., new.size.width, new.size.height);
	let local_y = core_y(bounds.height, point.y - new.origin.y);
	let Some((x, y, _)) = a.sample_at(bounds, point.x - new.origin.x, local_y) else {
		return false;
	};

	same_patch(a, b, x, y, side)
}

#[cfg(any(test, feature = "hud-bench"))]
fn same_patch(a: BgraFrameView<'_>, b: BgraFrameView<'_>, x: usize, y: usize, side: u32) -> bool {
	let half = (side.max(1) / 2) as usize;
	let after = side.max(1) as usize - half;
	let left = 4 * x.saturating_sub(half);
	let right = 4 * (x + after).min(a.width as usize);

	(y.saturating_sub(half)..(y + after).min(a.height as usize)).all(|row| {
		let first = row * a.bytes_per_row;
		let other = row * b.bytes_per_row;

		a.bytes
			.get(first + left..first + right)
			.is_some_and(|p| b.bytes.get(other + left..other + right) == Some(p))
	})
}

fn sample(
	frame: BgraFrameView<'_>,
	bounds: DisplayPointRect,
	x: f64,
	y: f64,
	loupe: Option<u32>,
) -> (Option<Rgb>, Option<RgbaImage>) {
	let y = core_y(bounds.height, y);

	if let Some(side) = loupe {
		let patch = rsnap_capture_core::loupe_patch_rgba_from_bgra_frame(frame, bounds, x, y, side);
		let rgb = patch.as_ref().map(|p| {
			let c = p.get_pixel(p.width() / 2, p.height() / 2);

			Rgb::new(c[0], c[1], c[2])
		});

		(rgb, patch)
	} else {
		(rsnap_capture_core::sample_rgb_from_bgra_frame(frame, bounds, x, y), None)
	}
}

fn local_rect(m: MonitorRect) -> DisplayPointRect {
	DisplayPointRect::new(0., 0., m.width.into(), m.height.into())
}

#[cfg(test)]
mod sample_changes {

	use crate::macos::stream::{self, BgraFrameView, DisplayPointRect};

	#[test]
	fn detects_changes_in_the_loupe_and_ignores_padding_and_other_pixels() {
		let first = [0; 84];
		let src = BgraFrameView { width: 6, height: 3, bytes_per_row: 28, bytes: &first };

		for changed in 0..84 {
			let mut altered = [0; 84];

			altered[changed] = 1;

			let next = BgraFrameView { bytes: &altered, ..src };

			for (x, y, side) in [(0, 0, 9), (1, 1, 1), (3, 1, 3), (5, 2, 1)] {
				let bounds = DisplayPointRect::new(0., 0., 6., 3.);
				let read = |frame| {
					rsnap_capture_core::loupe_patch_rgba_from_bgra_frame(
						frame,
						bounds,
						x as f64 + 0.5,
						2.5 - y as f64,
						side,
					)
				};

				assert_eq!(stream::same_patch(src, next, x, y, side), read(src) == read(next));
			}
		}
	}
}
