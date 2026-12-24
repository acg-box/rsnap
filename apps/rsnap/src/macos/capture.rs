//! Display geometry and ScreenCaptureKit acquisition use a top-left origin.
pub(super) mod window_image;

mod windows;

use std::{
	ptr::NonNull,
	sync::{Arc, OnceLock},
	time::Duration,
};

use async_channel::Receiver;
use block2::{DynBlock, RcBlock};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use objc2::{
	AnyThread as _, MainThreadMarker,
	rc::{self, Retained},
};
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
	CGBitmapContextCreate, CGColorSpace, CGContext, CGDisplayBounds, CGEvent, CGImage,
	CGImageAlphaInfo, CGRectContainsPoint, kCGColorSpaceSRGB,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSNumber};
use objc2_screen_capture_kit::{
	SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
	SCStreamConfigurationPreset,
};
use smol::{Task, Timer, future, lock::OnceCell};

use crate::macos::{
	export::ScreenshotFormat,
	hdr, settings,
	stream::{self, LiveFeed, ReadPixels, ScreenPixels},
};
use rsnap_capture_core::{
	BgraFrameView, DisplayPointRect, GlobalPoint, GlobalRect, MonitorRect, RectPoints, Rgb,
	RgbaExportImage, WindowRect,
};

type CaptureResult = Result<DesktopFrame, String>;

type ContentCallback = DynBlock<dyn Fn(*mut SCShareableContent, *mut NSError)>;

type Target = (Retained<SCContentFilter>, Retained<SCStreamConfiguration>, MonitorRect);

#[derive(Clone, Copy)]
pub(super) enum StreamPurpose {
	/// A display-local seed, or the current system pointer when the stream opens.
	#[cfg(feature = "hud-bench")]
	Pointer(Option<CGPoint>),
	Scroll(Option<RectPoints>),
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

// Hold one read lock while the pointer moves. HDR keeps its original native
// image for export and samples the sRGB rendition of that same image.
pub(super) enum SnapshotSampler {
	Sdr(ReadPixels),
	Hdr(Arc<RenderImage>),
}
impl SnapshotSampler {
	pub fn new(frame: &DesktopFrame) -> Option<Self> {
		if let Some(pixels) = &frame.pixels {
			return ReadPixels::new(pixels.clone()).map(Self::Sdr);
		}

		frame.render_image().map(Self::Hdr)
	}

	pub(super) fn view(&self) -> Option<BgraFrameView<'_>> {
		match self {
			Self::Sdr(pixels) => pixels.view(),
			Self::Hdr(image) => {
				let size = image.size(0);

				Some(BgraFrameView {
					width: size.width.0 as u32,
					height: size.height.0 as u32,
					bytes_per_row: size.width.0 as usize * 4,
					bytes: image.as_bytes(0)?,
				})
			},
		}
	}

	pub fn sample(
		&self,
		monitor: MonitorRect,
		x: f32,
		y: f32,
		side: Option<u32>,
	) -> (Option<Rgb>, Option<RgbaImage>) {
		let Some(frame) = self.view() else { return (None, None) };
		let bounds = DisplayPointRect::new(0., 0., monitor.width.into(), monitor.height.into());

		stream::sample(frame, bounds, x.into(), y.into(), side)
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

		// Resolve the contour in parallel with editing. A stale or unavailable window
		// leaves the original rectangular crop intact.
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

pub(super) struct SnapshotRequest {
	filter: Retained<SCContentFilter>,
	config: Retained<SCStreamConfiguration>,
}
// The immutable capture request moves to one scroll worker. Captures run serially.
unsafe impl Send for SnapshotRequest {}

impl SnapshotRequest {
	fn hdr(filter: Retained<SCContentFilter>, rect: RectPoints, scale: f32) -> Self {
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

	pub fn pixels(&self) -> Receiver<Result<ScreenPixels, String>> {
		let (tx, rx) = async_channel::bounded(1);

		capture_pixels(&self.filter, &self.config, move |result| {
			let _ = tx.try_send(result);
		});

		rx
	}

	pub fn image(&self) -> Receiver<Result<CFRetained<CGImage>, String>> {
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
	} else {
		capture_pixels(filter, config, move |result| {
			let result = result.and_then(|pixels| {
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
	let prepare = capture_task(move || selection_frame(monitor.id, format));

	Ok((frame, prepare))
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

fn capture_pixels(
	filter: &SCContentFilter,
	config: &SCStreamConfiguration,
	receive: impl Fn(Result<ScreenPixels, String>) + Send + Sync + 'static,
) {
	let callback = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
		receive(
			unsafe { sample.as_ref().and_then(|s| s.image_buffer()) }
				.map(ScreenPixels)
				.ok_or_else(|| error_message(error, "No screen pixels were available.")),
		);
	});

	unsafe {
		SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
			filter,
			config,
			Some(&callback),
		);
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
				let (filter, config, monitor) =
					capture_target(content, display, Some(overlay), ScreenshotFormat::Sdr)?;

				match purpose {
					#[cfg(feature = "hud-bench")]
					StreamPurpose::Pointer(seed) => {
						let point = seed.unwrap_or_else(|| {
							let location = CGEvent::location(CGEvent::new(None).as_deref());

							CGPoint::new(
								location.x - f64::from(monitor.origin.x),
								location.y - f64::from(monitor.origin.y),
							)
						});

						LiveFeed::start_pointer(&filter, &config, monitor, point)
					},
					StreamPurpose::Scroll(region) => {
						unsafe {
							config.setMinimumFrameInterval(CMTime::new(1, 120));
						}

						let mut feed = LiveFeed::start(&filter, &config)?;

						feed.hdr_region = region.map(|rect| {
							SnapshotRequest::hdr(filter.clone(), rect, monitor.scale_factor())
						});

						feed.sample_until_live(SnapshotRequest { filter, config });

						Ok(feed)
					},
				}
			});
		let _ = tx.try_send(result);
	});

	request_capture_window(&callback);

	rx
}

fn error_message(error: *mut NSError, fallback: &str) -> String {
	unsafe { error.as_ref() }
		.map_or_else(|| fallback.to_owned(), |e| e.localizedDescription().to_string())
}

fn capture_target(
	content: &SCShareableContent,
	display_id: u32,
	overlay: Option<u32>,
	format: ScreenshotFormat,
) -> Result<Target, String> {
	unsafe {
		let displays = content.displays();
		let display = displays
			.iter()
			.find(|d| d.displayID() == display_id)
			.ok_or("The selected display is no longer available.")?;
		let filter = capture_filter(content, &display, overlay)?;
		let (monitor, config) = display_configuration(&display, &filter, format);

		Ok((filter, config, monitor))
	}
}

fn capture_filter(
	content: &SCShareableContent,
	display: &SCDisplay,
	overlay: Option<u32>,
) -> Result<Retained<SCContentFilter>, String> {
	unsafe {
		let excluded = if let Some(id) = overlay {
			let window = content
				.windows()
				.iter()
				.find(|window| window.windowID() == id)
				.ok_or("ScreenCaptureKit has not registered the capture window.")?;

			NSArray::from_slice(&[&*window])
		} else {
			NSArray::new()
		};

		Ok(SCContentFilter::initWithDisplay_excludingWindows(
			SCContentFilter::alloc(),
			display,
			&excluded,
		))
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

// Start the request immediately so selection can read its Quartz map while ScreenCaptureKit
// responds.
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

async fn selection_frame(display: u32, format: ScreenshotFormat) -> CaptureResult {
	let content = shareable_content(request_on_screen_windows);
	let candidates = windows::candidates()?;
	let content = content.await?;
	let (filter, config, monitor) = capture_target(&content, display, None, format)?;
	let snapshot = capture_snapshot(&filter, &config, monitor, format);
	let windows = windows::resolve(candidates, &content).await;
	let mut frame = snapshot.recv().await.map_err(|e| e.to_string())??;

	frame.windows = windows;

	if format == ScreenshotFormat::Hdr {
		// Do the one-time color conversion off the UI thread, before the first hover.
		frame.render_image().ok_or("Could not prepare the HDR color preview.")?;
	}

	Ok(frame)
}

#[cfg(test)]
mod tests {
	use std::ptr::{self, NonNull};

	use image::{Rgba, RgbaImage};
	use objc2_core_foundation::CFRetained;
	use objc2_core_video::{CVPixelBufferCreateWithBytes, kCVPixelFormatType_32BGRA};

	use crate::macos::{
		capture::{DesktopFrame, ScreenPixels, ScreenshotFormat, SnapshotSampler},
		hdr,
	};
	use rsnap_capture_core::{GlobalPoint, GlobalRect, MonitorRect, Rgb};

	fn still() -> DesktopFrame {
		DesktopFrame {
			format: ScreenshotFormat::Sdr,
			monitor: MonitorRect {
				id: 1,
				origin: GlobalPoint::new(-8, 12),
				width: 8,
				height: 6,
				scale_factor_x1000: 2_000,
			},
			windows: vec![],
			native_image: None,
			pixels: None,
			fallback: Default::default(),
		}
	}

	#[test]
	fn pointer_and_loupe_match_the_original_crop_on_a_scaled_display() {
		// A padded stride makes a wrong display scale or row offset visible.
		let mut bytes = vec![0_u8; 12 * 96];
		let mut buffer = ptr::null_mut();
		let mut frame = still();

		for (y, row) in bytes.chunks_mut(96).enumerate() {
			for (x, pixel) in row.chunks_mut(4).enumerate() {
				pixel.copy_from_slice(&[17, y as u8, x as u8, 255]);
			}
		}

		// The buffer borrows bytes until the frame and its sampler drop.
		unsafe {
			assert_eq!(
				CVPixelBufferCreateWithBytes(
					None,
					16,
					12,
					kCVPixelFormatType_32BGRA,
					NonNull::new(bytes.as_mut_ptr()).unwrap().cast(),
					96,
					None,
					ptr::null_mut(),
					None,
					NonNull::from(&mut buffer)
				),
				0
			);

			frame.pixels = Some(ScreenPixels(CFRetained::from_raw(NonNull::new(buffer).unwrap())));
		}

		let sampler = SnapshotSampler::new(&frame).unwrap();

		for (x, y) in [(0., 0.), (1.5, 2.), (7.5, 5.5)] {
			let rgb = Rgb::new((x * 2.) as u8, (y * 2.) as u8, 17);

			assert_eq!(sampler.sample(frame.monitor, x, y, None).0, Some(rgb));

			let (color, patch) = sampler.sample(frame.monitor, x, y, Some(9));

			assert_eq!(color, Some(rgb));
			assert_eq!(patch.unwrap().get_pixel(4, 4).0, [rgb.r, rgb.g, rgb.b, 255]);
		}

		drop(sampler);

		let crop = frame.crop(GlobalRect::new(-7, 14, 1, 1)).unwrap();

		assert_eq!(crop.as_image().get_pixel(1, 0).0, [3, 4, 17, 255]);
	}

	#[test]
	fn native_image_without_a_pixel_buffer_uses_the_same_still_for_color_and_crop() {
		let mut frame = still();
		let image = RgbaImage::from_fn(16, 12, |x, y| Rgba([x as u8, 55, y as u8, 255]));

		frame.native_image = Some(hdr::sdr_layer(&image).unwrap());

		let sampler = SnapshotSampler::new(&frame).unwrap();
		let original = frame.crop(GlobalRect::new(-8, 12, 8, 6)).unwrap();
		let expected = original.as_image().get_pixel(10, 6);

		assert_eq!(
			sampler.sample(frame.monitor, 5., 3., Some(9)).1.unwrap().get_pixel(4, 4),
			expected
		);
		assert_eq!(
			sampler.sample(frame.monitor, 5., 3., None).0,
			Some(Rgb::new(expected[0], expected[1], expected[2]))
		);
	}
}
