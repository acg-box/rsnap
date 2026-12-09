//! Route wheel input to the selected app. Only stitch filtered screen frames
//! when the selected content moves. A bounded notification coalesces late frames.
mod input;

pub(super) use input::ManualSource;

use std::sync::{Arc, Mutex};

use async_channel::Receiver;
use async_channel::Sender;
use gpui::Task;
use gpui::Window;
use image::Frame;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGImage;

use crate::macos::capture;
use crate::macos::capture::HdrRegion;
use crate::macos::hdr;
use crate::macos::stream::Latest;
use rsnap_capture_core::BgraFrameView;
use rsnap_capture_core::RectPoints;
use rsnap_capture_core::ScrollStitchObserveOutcome;
use rsnap_capture_core::scroll_stitching;
use rsnap_capture_core::{GlobalRect, ScrollStitchSession};

pub(super) struct ScrollImages {
	pub sdr: ScrollStitchSession,
	pub hdr: Option<Vec<CFRetained<CGImage>>>,
}
pub(super) struct ScrollCapture {
	pub stitcher: Arc<Mutex<ScrollImages>>,
	pub preview: Preview,
	pub hint: Hint,
	pub hint_timer: Option<Task<()>>,
	pub mode: Mode,
	_input: Option<input::WheelInput>,
}
impl ScrollCapture {
	pub fn begin(
		stitcher: ScrollImages,
		selection: GlobalRect,
		w: &Window,
		mode: Mode,
	) -> Result<Self, &'static str> {
		let preview = Preview::new(&stitcher.sdr);
		let input =
			(mode == Mode::Anywhere).then(|| input::WheelInput::begin(w, selection)).transpose()?;

		Ok(Self {
			preview,
			hint: Hint::Quiet,
			hint_timer: None,
			stitcher: Arc::new(Mutex::new(stitcher)),
			mode,
			_input: input,
		})
	}
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Mode {
	Manual,
	Anywhere,
}
impl Mode {
	pub fn name(self) -> &'static str {
		match self {
			Self::Manual => "manual",
			Self::Anywhere => "anywhere",
		}
	}
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Hint {
	Quiet,
	Pending,
	Gap,
	Reconnected,
	SourceChanged,
}
impl Hint {
	pub fn message(self) -> Option<&'static str> {
		match self {
			Self::Gap => Some("Return to the last captured section."),
			Self::Reconnected => Some("Overlap found. Continue scrolling down."),
			Self::SourceChanged => Some("The source window changed. Save the capture so far."),
			_ => None,
		}
	}
}

#[derive(Clone)]
pub(super) struct Preview {
	pub image: Arc<gpui::RenderImage>,
	pub dimensions: (u32, u32),
	pub gap: bool,
	pub top: i32,
}
impl Preview {
	fn new(stitcher: &ScrollStitchSession) -> Self {
		let mut image = stitcher.preview().clone();

		for pixel in image.pixels_mut() {
			pixel.0.swap(0, 2);
		}

		Self {
			image: Arc::new(gpui::RenderImage::new([Frame::new(image)])),
			dimensions: stitcher.export().dimensions(),
			gap: stitcher.overlap_missing(),
			top: stitcher.current_viewport_top_y(),
		}
	}
}

pub(super) struct ScrollFrames {
	pub wake: Receiver<()>,
	pub latest: Arc<Latest>,
	pub hdr_region: Option<HdrRegion>,
	pub manual_source: Option<ManualSource>,
}

pub(super) enum Update {
	Preview(Preview),
	SourceChanged,
}

pub(super) async fn observe(
	frames: ScrollFrames,
	stitcher: Arc<Mutex<ScrollImages>>,
	crop: RectPoints,
	mut preview: Preview,
	updates: Sender<Update>,
) {
	let offsets: Vec<_> = scroll_stitching::scroll_sample_columns(crop.width as usize)
		.map(|x| 4 * (x + crop.x as usize))
		.collect();
	let mut last_signal = None;

	while frames.wake.recv().await.is_ok() {
		let Some(pixels) = frames.latest.snapshot() else {
			continue;
		};
		let Some(signal) =
			pixels.with_pixels(|frame| selection_signature(frame, crop, &offsets)).flatten()
		else {
			continue;
		};

		if last_signal == Some(signal) {
			continue;
		}
		if frames.manual_source.is_some_and(|source| !source.aligned()) {
			let _ = updates.force_send(Update::SourceChanged);

			break;
		}

		let (image, native) = if let Some(region) = &frames.hdr_region {
			let Ok(Ok(viewport)) = region.capture().recv().await else {
				continue;
			};
			let Ok(image) = capture::draw_rgba(&viewport) else { continue };

			(image, Some(viewport))
		} else {
			let Some(image) = pixels.crop(crop) else { continue };

			(image.into_image(), None)
		};

		last_signal = Some(signal);

		if let Ok(mut stitcher) = stitcher.lock() {
			let outcome = stitcher.sdr.observe(image);
			let replace = stitcher.sdr.last_replaced_rows();

			if let Ok(ScrollStitchObserveOutcome::Committed { growth_rows }) = outcome
				&& let (Some(viewport), Some(strips)) = (native, &mut stitcher.hdr)
			{
				match hdr::append_scroll(strips, &viewport, growth_rows, replace) {
					Ok(()) => {},
					Err(e) => {
						let _ = stitcher.sdr.undo_last_append();

						tracing::warn!(%e, "HDR scroll strip rejected");

						continue;
					},
				}
			}

			match outcome {
				Ok(ScrollStitchObserveOutcome::Committed { .. }) => {
					stitcher.sdr.discard_undo_history();

					preview = Preview::new(&stitcher.sdr);

					let _ = updates.force_send(Update::Preview(preview.clone()));
				},
				Ok(_) if preview.gap != stitcher.sdr.overlap_missing() => {
					preview.gap = stitcher.sdr.overlap_missing();

					let _ = updates.force_send(Update::Preview(preview.clone()));
				},
				Err(e) => tracing::debug!(%e,"Scroll frame rejected"),
				_ => {},
			}
		}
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
