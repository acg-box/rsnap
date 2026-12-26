//! Route wheel input to the selected app. Only stitch filtered screen frames
//! when the selected content moves. Sample independently of registration and UI work.
mod input;

use std::{
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use image::RgbaImage;
use objc2_app_kit::NSView;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;
use smol::{Task, Timer, future};

use crate::macos::{
	capture::{self, HdrRegion},
	hdr,
	material::Frame,
	stream::{Latest, LiveFeed},
};
use input::Source;
use rsnap_capture_core::{
	BgraFrameView, GlobalRect, MonitorRect, RectPoints, ScrollStitchObserveOutcome,
	ScrollStitchSession, scroll_stitching,
};

pub(super) struct ScrollImages {
	pub sdr: ScrollStitchSession,
	pub hdr: Option<Vec<CFRetained<CGImage>>>,
}
impl ScrollImages {
	// The source may have changed since the user froze the selection. Start
	// from the filtered stream before the overlay begins forwarding input.
	pub async fn from_stream(feed: &mut LiveFeed, crop: RectPoints) -> Result<Self, String> {
		let first = if let Some(region) = feed.hdr_region.as_mut() {
			Sample::hdr(region).await?
		} else {
			let image = feed
				.snapshot()
				.and_then(|pixels| pixels.crop(crop))
				.ok_or("Cannot read the selected area.")?;

			Sample { image: image.into_image(), native: None, backdrop_changed: false }
		};
		let sdr = ScrollStitchSession::new(first.image, 192).map_err(|e| e.to_string())?;

		Ok(Self { sdr, hdr: first.native.map(|image| vec![image]) })
	}

	fn register(&mut self, sample: Sample) {
		match self.sdr.observe(sample.image) {
			Ok(ScrollStitchObserveOutcome::Committed { growth_rows }) => {
				if let (Some(viewport), Some(strips)) = (sample.native, &mut self.hdr)
					&& let Err(error) = hdr::append_scroll(
						strips,
						&viewport,
						growth_rows,
						self.sdr.last_replaced_rows(),
					) {
					let _ = self.sdr.undo_last_append();

					tracing::warn!(%error, "HDR scroll strip rejected");

					return;
				}

				self.sdr.discard_undo_history();
			},
			Err(e) => tracing::debug!(%e, "Scroll frame rejected"),
			_ => {},
		}
	}
}

pub(super) struct ScrollCapture {
	pub region: RectPoints,
	pub stitcher: Arc<Mutex<ScrollImages>>,
	pub preview: Preview,
	pub hint: Hint,
	pub hint_timer: Option<Task<()>>,
	pub input: input::WheelInput,
}
impl ScrollCapture {
	pub fn aligned(&self) -> bool {
		self.preview.aligned && self.hint != Hint::SourceChanged
	}

	pub fn begin(
		stitcher: ScrollImages,
		selection: GlobalRect,
		region: RectPoints,
		toolbar: Frame,
		monitor: MonitorRect,
		w: &NSView,
	) -> Result<Self, &'static str> {
		let preview = Preview::new(&stitcher.sdr)?;
		let input = input::WheelInput::begin(w, selection, toolbar, monitor)?;

		Ok(Self {
			region,
			preview,
			hint: Hint::Quiet,
			hint_timer: None,
			stitcher: Arc::new(Mutex::new(stitcher)),
			input,
		})
	}
}

#[derive(Clone)]
pub(super) struct Preview {
	pub image: CFRetained<CGImage>,
	pub dimensions: (u32, u32),
	pub aligned: bool,
	pub top: u32,
	pub viewport_height: u32,
}
impl Preview {
	pub fn selected_dimensions(&self, annotated_end: u32) -> (u32, u32) {
		let (width, rows) = self.dimensions;

		(width, (self.top + self.viewport_height).max(annotated_end).min(rows))
	}

	fn new(stitcher: &ScrollStitchSession) -> Result<Self, &'static str> {
		let top = stitcher.current_viewport_top_y() as u32;

		Ok(Self {
			image: hdr::sdr_layer(stitcher.preview()).map_err(|_| "Invalid scroll preview")?,
			dimensions: stitcher.export().dimensions(),
			aligned: stitcher.viewport_aligned(),
			top,
			viewport_height: stitcher.viewport_end() - top,
		})
	}
}

pub(super) struct ScrollFrames {
	pub wake: Receiver<()>,
	pub latest: Arc<Latest>,
	pub hdr_region: Option<HdrRegion>,
	pub source: Option<Source>,
	pub toolbar: RectPoints,
}
impl ScrollFrames {
	async fn read(mut self, crop: RectPoints, samples: Sender<Sample>, updates: Sender<Update>) {
		let offsets = |r: RectPoints| {
			scroll_stitching::scroll_sample_columns(r.width as usize)
				.map(|x| 4 * (x + r.x as usize))
				.collect::<Vec<_>>()
		};
		let columns = offsets(crop);
		let toolbar_columns = offsets(self.toolbar);
		let mut last_signal = None;
		let mut last_backdrop = None;

		while self.wake.recv().await.is_ok() {
			let Some(pixels) = self.latest.snapshot() else { continue };
			let Some((Some(signal), backdrop)) = pixels.with_pixels(|frame| {
				(
					selection_signature(frame, crop, &columns),
					selection_signature(frame, self.toolbar, &toolbar_columns),
				)
			}) else {
				continue;
			};
			let backdrop_changed = last_backdrop != backdrop;
			let selection_changed = last_signal != Some(signal);

			last_backdrop = backdrop;

			// A moving SDR sample will refresh the glass after registration.
			// Do not repaint the previous position first. An independent change
			// under the toolbar must not wait for a move or a separate HDR still.
			if backdrop_changed && (!selection_changed || self.hdr_region.is_some()) {
				let _ = updates.try_send(Update::Backdrop);
			}
			if !selection_changed {
				continue;
			}
			if self.source.is_some_and(|source| !source.aligned()) {
				break;
			}

			let sample = if let Some(region) = &mut self.hdr_region {
				drop(pixels);

				let Ok(sample) = Sample::hdr(region).await else { continue };

				sample
			} else {
				let Some(image) = pixels.crop(crop) else { continue };

				Sample { image: image.into_image(), native: None, backdrop_changed }
			};

			last_signal = Some(signal);

			if !sample.enqueue(&samples, self.wake.is_closed()).await {
				break;
			}
		}
	}
}

struct Sample {
	image: RgbaImage,
	native: Option<CFRetained<CGImage>>,
	backdrop_changed: bool,
}
impl Sample {
	async fn enqueue(self, samples: &Sender<Self>, finishing: bool) -> bool {
		// Once input stops, the last frame must not evict a queued overlap.
		if finishing { samples.send(self).await.is_ok() } else { samples.force_send(self).is_ok() }
	}

	async fn hdr(region: &mut HdrRegion) -> Result<Self, String> {
		// A missing system callback must not block Finish & Edit indefinitely.
		let capture = region.capture();
		let native =
			future::race(async { capture.recv().await.map_err(|e| e.to_string())? }, async {
				Timer::after(Duration::from_secs(3)).await;

				Err("HDR scroll capture timed out.".to_owned())
			})
			.await?;
		let image = capture::draw_rgba(&native)?;

		Ok(Self { image, native: Some(native), backdrop_changed: false })
	}
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Hint {
	Quiet,
	Gap,
	SourceChanged,
}
impl Hint {
	pub fn message(self) -> Option<&'static str> {
		match self {
			Self::Gap => Some(t!("Scroll back to the last captured area.")),
			Self::SourceChanged => Some(t!("Window changed. Copy or save to finish.")),
			_ => None,
		}
	}
}

pub(super) enum Update {
	Preview(Preview),
	Backdrop,
	SourceChanged,
}

pub(super) fn waiting_message(elapsed: Duration) -> Option<String> {
	let seconds = elapsed.as_secs();

	(seconds > 0).then(|| {
		format!(
			"{}  {}:{:02}  ·  {}",
			t!("Waiting for macOS to capture the screen…"),
			seconds / 60,
			seconds % 60,
			t!("Esc to cancel")
		)
	})
}

/// Keep the original request alive through slow ScreenCaptureKit startup.
/// Only its first usable frame permits wheel input and stitching.
pub(super) async fn wait_for_start<T>(
	start: Instant,
	open: impl Future<Output = T>,
	mut progress: impl FnMut(Duration),
) -> Option<T> {
	let timeout = async {
		let mut elapsed = Duration::ZERO;

		loop {
			Timer::at(start + Duration::from_secs(elapsed.as_secs() + 1)).await;

			elapsed = start.elapsed();

			if elapsed >= Duration::from_secs(60) {
				return None;
			}

			progress(elapsed);
		}
	};

	future::or(async { Some(open.await) }, timeout).await
}

pub(super) async fn observe(
	frames: ScrollFrames,
	stitcher: Arc<Mutex<ScrollImages>>,
	crop: RectPoints,
	preview: Preview,
	updates: Sender<Update>,
) {
	// Retain cropped copies only, never a queue of full desktop IOSurfaces.
	// Bound the pending pixels to about 48 MiB for large Retina selections.
	let bytes = crop.width as usize * crop.height as usize * 4;
	let depth = (48 * 1_024 * 1_024 / bytes).clamp(1, 5);
	let (tx, samples) = async_channel::bounded(depth);
	let wake = frames.wake.clone();
	let _reader = smol::spawn(frames.read(crop, tx, updates.clone()));
	// Image registration can exceed one refresh interval on a Retina display.
	// Keep the stream reader free to crop the next overlap while it runs.
	let output = updates.clone();

	smol::unblock(move || register_samples(samples, stitcher, preview, &output)).await;

	if !wake.is_closed() {
		let _ = updates.force_send(Update::SourceChanged);
	}
}

/// Avoid making a full selection copy or requesting an HDR still when only
/// another part of the display changed. Sample the same columns as registration.
fn selection_signature(
	frame: BgraFrameView<'_>,
	crop: RectPoints,
	offsets: &[usize],
) -> Option<u64> {
	if crop.is_empty()
		|| crop.x.checked_add(crop.width)? > frame.width
		|| crop.y.checked_add(crop.height)? > frame.height
	{
		return None;
	}

	let mut hash = 0xcbf29ce484222325u64;

	for row in frame
		.bytes
		.chunks_exact(frame.bytes_per_row)
		.skip(crop.y as usize)
		.take(crop.height as usize)
	{
		for &i in offsets {
			let pixel = u32::from_le_bytes(row[i..i + 4].try_into().expect("BGRA pixel"));

			hash = (hash ^ u64::from(pixel)).wrapping_mul(0x100000001b3);
		}
	}

	Some(hash)
}

fn register_samples(
	samples: Receiver<Sample>,
	stitcher: Arc<Mutex<ScrollImages>>,
	mut preview: Preview,
	updates: &Sender<Update>,
) {
	while let Ok(sample) = samples.recv_blocking() {
		let Ok(mut images) = stitcher.lock() else { break };
		let backdrop_changed = sample.backdrop_changed;

		images.register(sample);

		let sdr = &images.sdr;

		if preview.dimensions != sdr.export().dimensions() {
			// Render one immutable thumbnail for the latest registered page.
			// Scrolling back only changes the visible rows of this image.
			let Ok(next) = Preview::new(sdr) else { break };

			preview = next;
		} else if preview.aligned != sdr.viewport_aligned()
			|| preview.top != sdr.current_viewport_top_y() as u32
		{
			preview.aligned = sdr.viewport_aligned();
			preview.top = sdr.current_viewport_top_y() as u32;
		} else {
			if backdrop_changed {
				// An unchanged or unverified seam can still have new glass pixels.
				// Never evict a queued position to report a background change.
				let _ = updates.try_send(Update::Backdrop);
			}

			continue;
		}

		let _ = updates.force_send(Update::Preview(preview.clone()));
	}
}

#[cfg(test)]
mod tests {
	use std::{
		sync::{Arc, Mutex},
		time::{Duration, Instant},
	};

	use image::{Rgba, RgbaImage, imageops};
	use smol::future;

	use crate::macos::scroll::{self, Preview, Sample, ScrollImages, Update};
	use rsnap_capture_core::{ScrollStitchSession, scroll_stitching};

	#[test]
	fn a_slow_start_waits_for_the_original_stream() {
		let start = Instant::now() - Duration::from_secs(42);
		let (tx, rx) = async_channel::bounded(1);
		let ready = smol::block_on(scroll::wait_for_start(start, rx.recv(), |elapsed| {
			assert!(elapsed >= Duration::from_secs(42));
			assert!(scroll::waiting_message(elapsed).is_some());

			tx.try_send("first frame").unwrap();
		}));

		assert_eq!(ready, Some(Ok("first frame")));
	}

	#[test]
	fn a_stalled_start_times_out_without_an_image() {
		let start = Instant::now() - Duration::from_secs(60);
		let ready = smol::block_on(scroll::wait_for_start(start, future::pending::<()>(), |_| {
			panic!("deadline passed");
		}));

		assert_eq!(ready, None);
	}

	#[test]
	fn a_fast_result_never_shows_the_wait_message() {
		assert!(scroll::waiting_message(Duration::ZERO).is_none());

		for result in [Ok(()), Err("permission denied")] {
			let ready =
				smol::block_on(scroll::wait_for_start(Instant::now(), async { result }, |_| {
					panic!("unexpected progress");
				}));

			assert_eq!(ready, Some(result));
		}
	}

	#[test]
	fn rewind_keeps_the_badge_and_the_preview_on_the_exported_rows() {
		let page = RgbaImage::from_fn(256, 700, |x, y| {
			Rgba([(x * 17 + y * 57) as u8, (x ^ y) as u8, (y / 3) as u8, 255])
		});
		let frame = |y| imageops::crop_imm(&page, 0, y, 256, 240).to_image();
		let mut sdr = ScrollStitchSession::new(frame(0), 71).unwrap();

		for y in [121, 237, 351, 237, 121, 0, 117, 238, 351, 402] {
			sdr.observe(frame(y)).unwrap();

			let preview = Preview::new(&sdr).unwrap();

			for mark in [0, 391, 720] {
				let dimensions = preview.selected_dimensions(mark);
				let image = sdr.selected_snapshot(mark);
				let direct = ScrollStitchSession::new(image.as_image().clone(), 71).unwrap();
				let rows = scroll_stitching::preview_height(dimensions.1, 71, dimensions.0);

				assert_eq!(dimensions, image.as_image().dimensions());
				assert_eq!(dimensions.1, (y + 240).max(mark).min(sdr.export().height()));
				assert_eq!(rows, direct.preview().height());
				assert!(
					imageops::crop_imm(sdr.preview(), 0, 0, 71, rows).to_image()
						== *direct.preview()
				);
			}
		}
	}

	#[test]
	fn a_backdrop_change_never_replaces_a_scroll_position() {
		let page = RgbaImage::from_fn(256, 360, |x, y| {
			Rgba([(x * 17 + y * 57) as u8, (x ^ y) as u8, (y / 3) as u8, 255])
		});
		let frame = |y| imageops::crop_imm(&page, 0, y, 256, 240).to_image();
		let sdr = ScrollStitchSession::new(frame(0), 64).unwrap();
		let preview = Preview::new(&sdr).unwrap();
		let images = Arc::new(Mutex::new(ScrollImages { sdr, hdr: None }));
		let (updates, result) = async_channel::bounded(1);
		let (tx, samples) = async_channel::unbounded();

		for _ in 0..2 {
			tx.try_send(Sample { image: frame(120), native: None, backdrop_changed: true })
				.unwrap();
		}

		drop(tx);

		scroll::register_samples(samples, images.clone(), preview, &updates);

		let Update::Preview(preview) = result.try_recv().unwrap() else {
			panic!("backdrop lost the confirmed position");
		};

		assert_eq!(preview.top, 120);

		for backdrop_changed in [false, true] {
			let (tx, samples) = async_channel::bounded(1);

			tx.try_send(Sample { image: frame(120), native: None, backdrop_changed }).unwrap();

			drop(tx);

			scroll::register_samples(samples, images.clone(), preview.clone(), &updates);

			assert_eq!(matches!(result.try_recv(), Ok(Update::Backdrop)), backdrop_changed);
		}
	}

	#[test]
	fn finishing_drains_the_last_frame_without_losing_the_queued_overlap() {
		let page = RgbaImage::from_fn(256, 500, |x, y| {
			let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519);

			Rgba([(v >> 17) as u8, (v >> 11) as u8, (v >> 21) as u8, 255])
		});
		let viewport = |y| imageops::crop_imm(&page, 0, y, 256, 240).to_image();
		let sdr = ScrollStitchSession::new(viewport(0), 64).unwrap();
		let preview = Preview::new(&sdr).unwrap();
		let stitcher = Arc::new(Mutex::new(ScrollImages { sdr, hdr: None }));
		let (updates, result) = async_channel::bounded(1);
		let (tx, samples) = async_channel::bounded(1);
		let (signal, wake) = async_channel::bounded(1);

		// The final viewport has no overlap with the initial one. It needs the
		// intermediate sample that is already waiting in the full queue.
		assert!(
			tx.try_send(Sample { image: viewport(130), native: None, backdrop_changed: true })
				.is_ok()
		);

		signal.try_send(()).unwrap();
		wake.close();

		let last = Sample { image: viewport(260), native: None, backdrop_changed: true };
		let reader = async move {
			wake.recv().await.unwrap();

			assert!(last.enqueue(&tx, wake.is_closed()).await);
			assert!(wake.recv().await.is_err());
		};
		let images = stitcher.clone();

		smol::block_on(future::zip(
			reader,
			smol::unblock(move || scroll::register_samples(samples, images, preview, &updates)),
		));

		assert_eq!(stitcher.lock().unwrap().sdr.export_snapshot().as_image(), &page);

		let Update::Preview(preview) = result.try_recv().unwrap() else {
			panic!("missing final preview");
		};

		assert_eq!(preview.dimensions, page.dimensions());
	}
}
