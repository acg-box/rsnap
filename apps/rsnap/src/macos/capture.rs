//! Display geometry and ScreenCaptureKit acquisition use a top-left origin.
pub(super) mod window_image;

mod windows;

use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use async_channel::Receiver;
use block2::{DynBlock, RcBlock};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use objc2::rc::{self, Retained};
use objc2::{AnyThread as _, MainThreadMarker};
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGDisplayBounds;
use objc2_core_graphics::CGRectContainsPoint;
use objc2_core_graphics::{
	CGBitmapContextCreate, CGColorSpace, CGContext, CGEvent, CGImage, CGImageAlphaInfo,
	kCGColorSpaceSRGB,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_media::CMTime;
use objc2_foundation::NSNumber;
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::SCStreamConfigurationPreset;
use objc2_screen_capture_kit::{
	SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use smol::Task;
use smol::Timer;
use smol::future;
use smol::lock::OnceCell;

use crate::macos::export::ScreenshotFormat;
use crate::macos::hdr;
use crate::macos::settings;
use crate::macos::stream::{LiveFeed, ScreenPixels};
use rsnap_capture_core::RectPoints;
use rsnap_capture_core::{GlobalPoint, GlobalRect, MonitorRect, RgbaExportImage, WindowRect};

type CaptureResult = Result<DesktopFrame, String>;

type ContentCallback = DynBlock<dyn Fn(*mut SCShareableContent, *mut NSError)>;

type Target = (Retained<SCContentFilter>, Retained<SCStreamConfiguration>, MonitorRect);

#[derive(Clone, Copy)]
pub(super) enum StreamPurpose {
	DirectPointer,
	/// A display-local seed, or the current system pointer when the stream opens.
	#[cfg(feature = "hud-bench")]
	Pointer(Option<CGPoint>),
	Scroll(Option<RectPoints>),
	ManualScroll {
		source: u32,
		hdr_region: Option<RectPoints>,
	},
}

enum WindowFilter {
	Exclude(Option<u32>),
	Include(u32),
}

#[derive(Clone)]
pub(super) struct DesktopFrame {
	pub format: ScreenshotFormat,
	pub monitor: MonitorRect,
	pub windows: Vec<WindowRect>,
	fallback: Arc<OnceLock<Option<Arc<RenderImage>>>>,
	pub native_image: Option<CFRetained<CGImage>>,
	pub pixels: Option<ScreenPixels>,
}
impl DesktopFrame {
	pub fn window_at(&self, point: GlobalPoint) -> Option<WindowRect> {
		self.windows.iter().copied().find(|w| w.global_rect().is_some_and(|r| r.contains(point)))
	}

	pub fn render_image(&self) -> Option<Arc<RenderImage>> {
		self.fallback
			.get_or_init(|| {
				let mut bitmap = draw_rgba(self.native_image.as_deref()?).ok()?;

				for p in bitmap.pixels_mut() {
					p.0.swap(0, 2);
				}

				Some(Arc::new(RenderImage::new([Frame::new(bitmap)])))
			})
			.clone()
	}

	pub fn selection_pixels(&self, selection: GlobalRect) -> Option<RectPoints> {
		let m = self.monitor;
		let rect = m.clip_global_rect(
			selection.x,
			selection.y,
			selection.x.saturating_add_unsigned(selection.width),
			selection.y.saturating_add_unsigned(selection.height),
		)?;

		Some(rect.scaled(m.scale_factor()))
	}
	pub fn native_crop(&self, selection: GlobalRect) -> Option<CFRetained<CGImage>> {
		let rect = self.selection_pixels(selection)?;

		CGImage::with_image_in_rect(self.native_image.as_deref(), hdr::pixel_rect(rect))
	}
	pub fn crop(&self, selection: GlobalRect) -> Option<RgbaExportImage> {
		if let Some(pixels) = &self.pixels {
			return pixels.crop(self.selection_pixels(selection)?);
		}

		draw_rgba(&*self.native_crop(selection)?).ok().map(RgbaExportImage::from_image)
	}
}

#[derive(Clone)]
pub(super) struct WindowShape(Arc<OnceCell<Option<CFRetained<CGImage>>>>);
impl WindowShape {
	pub fn request(
		id: u32,
		selection: GlobalRect,
		monitor: MonitorRect,
		format: ScreenshotFormat,
	) -> Self {
		let shape = Self(Arc::default());
		let result = shape.0.clone();
		let capture = capture_task(move || async move {
			let content = shareable_content(request_on_screen_windows).await.ok()?;

			windows::capture_shape(&content, id, selection, monitor, format).await
		});

		// Start on selection, without holding either the live capture or frozen editor.
		smol::spawn(async move {
			let mask = future::race(capture, async {
				Timer::after(Duration::from_millis(250)).await;

				None
			})
			.await;
			let _ = result.set(mask).await;
		})
		.detach();

		shape
	}
	pub async fn mask(&self) -> Option<&CGImage> {
		self.0.wait().await.as_deref()
	}
}

pub(super) struct HdrRegion {
	filter: Retained<SCContentFilter>,
	config: Retained<SCStreamConfiguration>,
}
// The immutable capture request moves to one scroll worker. Captures run serially.
unsafe impl Send for HdrRegion {}

impl HdrRegion {
	fn new(filter: Retained<SCContentFilter>, rect: RectPoints, scale: f32) -> Self {
		let config = hdr_configuration();
		let pixels = rect.scaled(scale);

		unsafe {
			config.setSourceRect(hdr::pixel_rect(rect));
			config.setWidth(pixels.width as usize);
			config.setHeight(pixels.height as usize);
			config.setShowsCursor(false);
		}

		Self { filter, config }
	}
	pub fn capture(&self) -> Receiver<Result<CFRetained<CGImage>, String>> {
		let (tx, rx) = async_channel::bounded(1);

		capture_image(&self.filter, &self.config, move |result| {
			let _ = tx.try_send(result);
		});

		rx
	}
}

/// Convert only the requested image into sRGB. Core Graphics retains the full
/// display in its native format for the frozen backdrop.
pub(super) fn draw_rgba(source: &CGImage) -> Result<RgbaImage, String> {
	let width = CGImage::width(Some(source));
	let height = CGImage::height(Some(source));
	let mut bytes = vec![
		0;
		width
			.checked_mul(height)
			.and_then(|n| n.checked_mul(4))
			.ok_or("Invalid screen size.")?
	];
	// Keep the Vec alive until Core Graphics releases the context that borrows it.
	let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
		.ok_or("Missing sRGB color space.")?;
	let info = CGImageAlphaInfo::PremultipliedLast.0 | (4 << 12); // kCGBitmapByteOrder32Big
	let context = unsafe {
		CGBitmapContextCreate(
			bytes.as_mut_ptr().cast(),
			width,
			height,
			8,
			width * 4,
			Some(&space),
			info,
		)
	}
	.ok_or("Cannot create a screen bitmap.")?;
	let bounds = CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64));
	let sdr = if CGImage::bits_per_component(Some(source)) > 8 {
		Some(hdr::sdr_image(source, &space).ok_or("Could not convert HDR to SDR.")?)
	} else {
		None
	};

	CGContext::draw_image(Some(&context), bounds, Some(sdr.as_deref().unwrap_or(source)));

	drop(context);

	RgbaImage::from_raw(width as u32, height as u32, bytes)
		.ok_or_else(|| "Invalid screen bitmap.".to_owned())
}

pub(super) fn capture_snapshot(
	filter: &SCContentFilter,
	config: &SCStreamConfiguration,
	monitor: MonitorRect,
	format: ScreenshotFormat,
) -> Receiver<CaptureResult> {
	let (tx, rx) = async_channel::bounded(1);

	unsafe {
		if format == ScreenshotFormat::Hdr {
			capture_image(filter, config, move |result| {
				let _ = tx.try_send(result.map(|image| DesktopFrame {
					native_image: Some(image),
					pixels: None,
					format,
					monitor,
					windows: Vec::new(),
					fallback: Default::default(),
				}));
			});

			return rx;
		}

		let callback = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
			let result = sample
				.as_ref()
				.and_then(|s| s.image_buffer())
				.map(ScreenPixels)
				.ok_or_else(|| error_message(error, "No screen pixels were available."))
				.and_then(|pixels| {
					let image = pixels
						.native_image()
						.ok_or_else(|| "Cannot display the captured frame.".to_owned())?;

					Ok(DesktopFrame {
						native_image: Some(image),
						format,
						pixels: Some(pixels),
						monitor,
						windows: Vec::new(),
						fallback: Default::default(),
					})
				});
			let _ = tx.try_send(result);
		});

		SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
			filter,
			config,
			Some(&callback),
		);
	}

	rx
}

pub(super) fn display_configuration(
	display: &SCDisplay,
	filter: &SCContentFilter,
	format: ScreenshotFormat,
) -> (MonitorRect, Retained<SCStreamConfiguration>) {
	unsafe {
		let bounds = display.frame();
		let scale = filter.pointPixelScale();
		let monitor = monitor_rect(display.displayID(), bounds, scale.into());
		let config = stream_configuration(format);

		config.setWidth((bounds.size.width * f64::from(scale)).round() as usize);
		config.setHeight((bounds.size.height * f64::from(scale)).round() as usize);
		config.setShowsCursor(false);

		(monitor, config)
	}
}

pub(super) fn stream_configuration(format: ScreenshotFormat) -> Retained<SCStreamConfiguration> {
	unsafe {
		match format {
			ScreenshotFormat::Hdr => hdr_configuration(),
			ScreenshotFormat::Sdr => {
				let config = SCStreamConfiguration::new();

				config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
				config.setColorSpaceName(kCGColorSpaceSRGB);

				config
			},
		}
	}
}

pub(super) fn freeze(display: u32, overlay: u32, format: ScreenshotFormat) -> Task<CaptureResult> {
	capture_task(move || async move {
		let content = shareable_content(request_capture_window).await?;
		let (filter, config, monitor) =
			capture_target(&content, display, WindowFilter::Exclude(Some(overlay)), format)?;

		capture_snapshot(&filter, &config, monitor, format)
			.recv()
			.await
			.map_err(|e| e.to_string())?
	})
}

pub(super) fn display_id(screen: &NSScreen) -> Option<u32> {
	let number = screen
		.deviceDescription()
		.objectForKey(objc2_foundation::ns_string!("NSScreenNumber"))?
		.downcast::<NSNumber>()
		.ok()?;

	Some(number.unsignedIntValue())
}

/// Prepare the source while GPUI creates the still-hidden capture window.
pub(super) fn begin_selection(
	quick: bool,
	mtm: MainThreadMarker,
) -> Result<(DesktopFrame, Task<CaptureResult>), String> {
	let format = settings::screenshot_format();
	let pointer = CGEvent::location(CGEvent::new(None).as_deref());
	let monitor = NSScreen::screens(mtm)
		.iter()
		.find_map(|screen| {
			let id = display_id(&screen)?;
			let bounds = CGDisplayBounds(id);

			CGRectContainsPoint(bounds, pointer)
				.then(|| monitor_rect(id, bounds, screen.backingScaleFactor()))
		})
		.ok_or("The selected display is no longer available.")?;
	let frame = DesktopFrame {
		format,
		monitor,
		windows: Vec::new(),
		native_image: None,
		pixels: None,
		fallback: Default::default(),
	};
	let mut ready = frame.clone();
	let prepare = capture_task(move || async move {
		if quick {
			return quick_frame(monitor.id, format).await;
		}

		ready.windows = live_windows().await?;

		Ok(ready)
	});

	Ok((frame, prepare))
}

/// Measure the visible corners once for a settled hover target.
pub(super) async fn window_corners(id: u32, bounds: GlobalRect) -> Option<[f64; 4]> {
	capture_task(move || async move {
		future::race(
			async {
				let content = shareable_content(request_on_screen_windows).await.ok()?;

				windows::capture_corners(&content, id, bounds).await
			},
			async {
				Timer::after(Duration::from_millis(250)).await;

				None
			},
		)
		.await
	})
	.await
}

pub(super) async fn opened_feed(
	display: u32,
	purpose: StreamPurpose,
	overlay: u32,
) -> Result<LiveFeed, String> {
	let mut feed =
		start_live(display, purpose, overlay).recv().await.map_err(|e| e.to_string())??;

	feed.first_frame().await?;

	Ok(feed)
}

// Construct the native request on the worker. The first snapshot submission can
// block, and only its owned result needs to cross back to the UI thread.
fn capture_task<F, T>(start: impl FnOnce() -> F + Send + 'static) -> Task<T>
where
	F: Future<Output = T>,
	T: Send + 'static,
{
	smol::unblock(move || rc::autoreleasepool(|_| smol::block_on(start())))
}

fn hdr_configuration() -> Retained<SCStreamConfiguration> {
	unsafe {
		SCStreamConfiguration::streamConfigurationWithPreset(
			SCStreamConfigurationPreset::CaptureHDRScreenshotCanonicalDisplay,
		)
	}
}

fn capture_image(
	filter: &SCContentFilter,
	config: &SCStreamConfiguration,
	receive: impl Fn(Result<CFRetained<CGImage>, String>) + Send + Sync + 'static,
) {
	let callback = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
		receive(
			NonNull::new(image)
				.map(|p| unsafe { CFRetained::retain(p) })
				.ok_or_else(|| error_message(error, "Could not capture the image.")),
		);
	});

	unsafe {
		SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
			filter,
			config,
			Some(&callback),
		);
	}
}

fn start_live(
	display: u32,
	purpose: StreamPurpose,
	overlay: u32,
) -> Receiver<Result<LiveFeed, String>> {
	let (tx, rx) = async_channel::bounded(1);
	let callback = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
		if tx.is_closed() {
			return;
		}

		let result = (unsafe { content.as_ref() })
			.ok_or_else(|| error_message(error, "Cannot start the live sample stream."))
			.and_then(|content| {
				let windows = match purpose {
					// Direct pointer frames include the overlay so WindowServer can supply the
					// composed display. The pointer reader verifies the sampled footprint.
					StreamPurpose::DirectPointer => WindowFilter::Exclude(None),
					StreamPurpose::ManualScroll { source, .. } => WindowFilter::Include(source),
					_ => WindowFilter::Exclude(Some(overlay)),
				};
				let (filter, config, monitor) =
					capture_target(content, display, windows, ScreenshotFormat::Sdr)?;
				let mut feed = match purpose {
					StreamPurpose::DirectPointer => {
						LiveFeed::start_direct(&filter, &config, monitor)?
					},
					#[cfg(feature = "hud-bench")]
					StreamPurpose::Pointer(seed) => {
						let point = seed.unwrap_or_else(|| {
							let location = CGEvent::location(CGEvent::new(None).as_deref());

							CGPoint::new(
								location.x - f64::from(monitor.origin.x),
								location.y - f64::from(monitor.origin.y),
							)
						});

						LiveFeed::start_pointer(&filter, &config, monitor, point)?
					},
					StreamPurpose::Scroll(_) | StreamPurpose::ManualScroll { .. } => {
						unsafe {
							config.setMinimumFrameInterval(CMTime::new(1, 120));
						}

						LiveFeed::start(&filter, &config)?
					},
				};

				if let StreamPurpose::Scroll(Some(rect))
				| StreamPurpose::ManualScroll { hdr_region: Some(rect), .. } = purpose
				{
					feed.hdr_region = Some(HdrRegion::new(filter, rect, monitor.scale_factor()));
				}

				Ok(feed)
			});
		let _ = tx.try_send(result);
	});

	if matches!(purpose, StreamPurpose::ManualScroll { .. }) {
		request_on_screen_windows(&callback);
	} else {
		request_capture_window(&callback);
	}

	rx
}

fn error_message(error: *mut NSError, fallback: &str) -> String {
	unsafe { error.as_ref() }
		.map_or_else(|| fallback.to_owned(), |e| e.localizedDescription().to_string())
}

fn capture_target(
	content: &SCShareableContent,
	display_id: u32,
	windows: WindowFilter,
	format: ScreenshotFormat,
) -> Result<Target, String> {
	unsafe {
		let displays = content.displays();
		let display = displays
			.iter()
			.find(|d| d.displayID() == display_id)
			.ok_or("The selected display is no longer available.")?;
		let filter = capture_filter(content, &display, windows)?;
		let (monitor, config) = display_configuration(&display, &filter, format);

		Ok((filter, config, monitor))
	}
}

fn capture_filter(
	content: &SCShareableContent,
	display: &SCDisplay,
	windows: WindowFilter,
) -> Result<Retained<SCContentFilter>, String> {
	unsafe {
		let find_window = |id| content.windows().iter().find(|window| window.windowID() == id);
		let filter = match windows {
			WindowFilter::Exclude(overlay) => {
				let excluded = if let Some(id) = overlay {
					let window = find_window(id)
						.ok_or("ScreenCaptureKit has not registered the capture window.")?;

					NSArray::from_slice(&[&*window])
				} else {
					NSArray::new()
				};

				SCContentFilter::initWithDisplay_excludingWindows(
					SCContentFilter::alloc(),
					display,
					&excluded,
				)
			},
			WindowFilter::Include(id) => {
				let window =
					find_window(id).ok_or("The selected window is no longer available.")?;
				let included = NSArray::from_slice(&[&*window]);

				SCContentFilter::initWithDisplay_includingWindows(
					SCContentFilter::alloc(),
					display,
					&included,
				)
			},
		};

		Ok(filter)
	}
}

fn monitor_rect(id: u32, bounds: CGRect, scale: f64) -> MonitorRect {
	MonitorRect {
		id,
		origin: GlobalPoint::new(bounds.origin.x as i32, bounds.origin.y as i32),
		width: bounds.size.width.round() as u32,
		height: bounds.size.height.round() as u32,
		scale_factor_x1000: (scale * 1_000.).round() as u32,
	}
}

fn request_on_screen_windows(callback: &ContentCallback) {
	unsafe {
		SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, true, callback);
	}
}

fn request_capture_window(callback: &ContentCallback) {
	// The selected display and our own overlay are sufficient for capture.
	unsafe {
		if objc2::available!(macos = 14.4) {
			SCShareableContent::getCurrentProcessShareableContentWithCompletionHandler(callback);
		} else {
			SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, false, callback);
		}
	}
}

// Start the request immediately so Quick can read its Quartz map while ScreenCaptureKit responds.
fn shareable_content(
	request: fn(&ContentCallback),
) -> impl Future<Output = Result<Retained<SCShareableContent>, String>> {
	let (tx, rx) = async_channel::bounded(1);
	let callback = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
		let result = unsafe { Retained::retain(content) }
			.ok_or_else(|| error_message(error, "Cannot read the screen."));
		let _ = tx.try_send(result);
	});

	request(&callback);

	async move { rx.recv().await.map_err(|e| e.to_string())? }
}

async fn quick_frame(display: u32, format: ScreenshotFormat) -> CaptureResult {
	let content = shareable_content(request_on_screen_windows);
	let candidates = windows::candidates()?;
	let content = content.await?;
	let (filter, config, monitor) =
		capture_target(&content, display, WindowFilter::Exclude(None), format)?;
	let snapshot = capture_snapshot(&filter, &config, monitor, format);
	let windows = windows::resolve(candidates, Some(&content)).await;
	let mut frame = snapshot.recv().await.map_err(|e| e.to_string())??;

	frame.windows = windows;

	Ok(frame)
}

async fn live_windows() -> Result<Vec<WindowRect>, String> {
	let candidates = windows::candidates()?;
	let content = if candidates.iter().any(|w| matches!(w, windows::Candidate::Dock(_))) {
		shareable_content(request_on_screen_windows).await.ok()
	} else {
		None
	};

	Ok(windows::resolve(candidates, content.as_deref()).await)
}
