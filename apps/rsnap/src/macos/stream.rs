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
use objc2_core_graphics::CGImage;
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
	CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
	CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
	CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
	SCContentFilter, SCStream, SCStreamConfiguration, SCStreamOutput, SCStreamOutputType,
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
				*self.ivars().frame.lock().expect("frame mutex poisoned")=Some(ScreenPixels(image));
				#[cfg(feature = "hud-bench")]
				self.ivars().received.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
				let _=self.ivars().wake.try_send(());
			}
		}
	}
);

pub(super) struct Latest {
	#[cfg(feature = "hud-bench")]
	received: std::sync::atomic::AtomicU64,
	frame: Mutex<Option<ScreenPixels>>,
	wake: Sender<()>,
}
impl Latest {
	#[cfg(feature = "hud-bench")]
	pub fn received(&self) -> u64 {
		self.received.load(std::sync::atomic::Ordering::Relaxed)
	}
	pub fn snapshot(&self) -> Option<ScreenPixels> {
		self.frame.lock().ok()?.clone()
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
		let bounds = local_rect(m);
		let x = f64::from(x);
		let y = (f64::from(m.height) - f64::from(y)).min(f64::from(m.height).next_down());

		self.with_pixels(|frame| {
			if let Some(side) = loupe {
				let patch =
					rsnap_capture_core::loupe_patch_rgba_from_bgra_frame(frame, bounds, x, y, side);
				let rgb = patch.as_ref().map(|p| {
					let c = p.get_pixel(p.width() / 2, p.height() / 2);

					Rgb::new(c[0], c[1], c[2])
				});

				(rgb, patch)
			} else {
				(rsnap_capture_core::sample_rgb_from_bgra_frame(frame, bounds, x, y), None)
			}
		})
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
		let image = &*self.0;
		let flags = CVPixelBufferLockFlags::ReadOnly;

		unsafe {
			if CVPixelBufferLockBaseAddress(image, flags) != 0 {
				return None;
			}

			struct Lock<'a>(&'a CVPixelBuffer);

			impl Drop for Lock<'_> {
				fn drop(&mut self) {
					unsafe {
						CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly)
					};
				}
			}

			let _lock = Lock(image);
			let address = CVPixelBufferGetBaseAddress(image).cast::<u8>();
			let height = CVPixelBufferGetHeight(image);
			let stride = CVPixelBufferGetBytesPerRow(image);

			if address.is_null() {
				return None;
			}

			let bytes = slice::from_raw_parts(address, stride.checked_mul(height)?);

			Some(read(BgraFrameView {
				width: CVPixelBufferGetWidth(image) as u32,
				height: height as u32,
				bytes_per_row: stride,
				bytes,
			}))
		}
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
				frame: Mutex::new(None),
				wake: tx,
				#[cfg(feature = "hud-bench")]
				received: Default::default(),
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

	pub async fn first_frame(&self) -> Result<(), String> {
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

fn local_rect(m: MonitorRect) -> DisplayPointRect {
	DisplayPointRect::new(0., 0., m.width.into(), m.height.into())
}
