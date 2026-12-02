//! Capture complete frames from a single window owned by the test process.
use std::sync::Mutex;

use async_channel::Receiver;
use block2::RcBlock;
use objc2::{
	AnyThread as _, DefinedClass as _,
	rc::Retained,
	runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_media::CMClock;
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::NSDictionary;
use objc2_foundation::NSError;
use objc2_foundation::NSNumber;
use objc2_foundation::NSString;
use objc2_screen_capture_kit::SCFrameStatus;
use objc2_screen_capture_kit::SCStreamFrameInfoDisplayTime;
use objc2_screen_capture_kit::SCStreamFrameInfoStatus;
use objc2_screen_capture_kit::{
	SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
	SCStreamOutputType,
};

use crate::macos::capture;
use crate::macos::capture::DesktopFrame;
use crate::macos::export::ScreenshotFormat;
use crate::macos::material::window_test::{HEIGHT, WIDTH};
use crate::macos::stream::ScreenPixels;
use rsnap_capture_core::MonitorRect;

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[name="RsnapGlassWindowOutput"]
	#[ivars=Mutex<Box<dyn Fn(f64, ScreenPixels) + Send>>]
	struct Output;
	unsafe impl NSObjectProtocol for Output {}
	unsafe impl SCStreamOutput for Output {
		#[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
		unsafe fn frame(&self, _stream: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
			if kind == SCStreamOutputType::Screen
				&& let Some(pts) = display_time(buffer)
				&& let Some(pixel) = unsafe { buffer.image_buffer() }
			{
				(self.ivars().lock().expect("window recorder"))(pts, ScreenPixels(pixel));
			}
		}
	}
);

pub(super) struct Recorder {
	pub(super) filter: Retained<SCContentFilter>,
	stream: Retained<SCStream>,
	_output: Retained<Output>,
	pub frames: Receiver<(f64, ScreenPixels)>,
}
impl Recorder {
	#[cfg(feature = "hud-bench")]
	pub fn observe(&self, receive: impl Fn(f64, ScreenPixels) + Send + 'static) {
		*self._output.ivars().lock().expect("window recorder") = Box::new(receive);

		while self.frames.try_recv().is_ok() {}
	}
	pub async fn snapshot(&self, monitor: MonitorRect) -> Result<DesktopFrame, String> {
		let config = capture::stream_configuration(ScreenshotFormat::Sdr);

		unsafe {
			config.setWidth((monitor.width as f32 * monitor.scale_factor()) as usize);
			config.setHeight((monitor.height as f32 * monitor.scale_factor()) as usize);
			config.setShowsCursor(false);
			config.setIgnoreShadowsSingleWindow(true);
		}

		capture::capture_snapshot(&self.filter, &config, monitor, ScreenshotFormat::Sdr)
			.recv()
			.await
			.map_err(|e| e.to_string())?
	}

	pub async fn start(id: u32, native_resolution: bool) -> Result<Self, String> {
		let (tx, rx) = async_channel::bounded(1);
		let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
			let filter = unsafe { content.as_ref() }
				.and_then(|c| unsafe { c.windows() }.iter().find(|w| unsafe { w.windowID() } == id))
				.map(|w| unsafe {
					SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &w)
				});
			let result = filter.ok_or_else(|| {
				unsafe { err.as_ref() }.map_or_else(
					|| "Test window is unavailable".to_owned(),
					|e| e.localizedDescription().to_string(),
				)
			});
			let _ = tx.try_send(result);
		});

		unsafe {
			SCShareableContent::getCurrentProcessShareableContentWithCompletionHandler(&block);
		}

		let filter = rx.recv().await.map_err(|e| e.to_string())??;

		unsafe {
			let config = SCStreamConfiguration::new();
			let scale = if native_resolution { filter.pointPixelScale() } else { 1. };

			config.setWidth((WIDTH as f32 * scale).round() as usize);
			config.setHeight((HEIGHT as f32 * scale).round() as usize);
			config.setIgnoreShadowsSingleWindow(true);
			config.setShowsCursor(false);

			Self::with_filter(filter, &config).await
		}
	}
	pub(super) async fn with_filter(
		filter: Retained<SCContentFilter>,
		config: &SCStreamConfiguration,
	) -> Result<Self, String> {
		let (tx, frames) = async_channel::unbounded();

		unsafe {
			config.setColorSpaceName(objc2_core_graphics::kCGColorSpaceSRGB);
			config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
			config.setMinimumFrameInterval(objc2_core_media::kCMTimeZero);
			config.setQueueDepth(5);

			let stream = SCStream::initWithFilter_configuration_delegate(
				SCStream::alloc(),
				&filter,
				config,
				None,
			);
			let output: Retained<Output> = objc2::msg_send![
				super(Output::alloc().set_ivars(Mutex::new(Box::new(move |pts, pixel| {
					let _ = tx.try_send((pts, pixel));
				})))),
				init
			];

			stream
				.addStreamOutput_type_sampleHandlerQueue_error(
					ProtocolObject::from_ref(&*output),
					SCStreamOutputType::Screen,
					None,
				)
				.map_err(|e| e.localizedDescription().to_string())?;

			let (started, ack) = async_channel::bounded(1);
			let done = RcBlock::new(move |e: *mut NSError| {
				let _ = started.try_send(
					e.as_ref().map_or(Ok(()), |e| Err(e.localizedDescription().to_string())),
				);
			});

			stream.startCaptureWithCompletionHandler(Some(&done));
			ack.recv().await.map_err(|e| e.to_string())??;

			Ok(Self { filter, stream, _output: output, frames })
		}
	}
}

impl Drop for Recorder {
	fn drop(&mut self) {
		unsafe {
			self.stream.stopCaptureWithCompletionHandler(None);
		}
	}
}

// ScreenCaptureKit reports WindowServer display time in Mach absolute units.
fn display_time(sample: &CMSampleBuffer) -> Option<f64> {
	unsafe {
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

		Some(CMClock::make_host_time_from_system_units(time.unsignedLongLongValue()).seconds())
	}
}
