//! Capture the private fixture at the display's native resolution. The observer records the overlay separately.
use std::collections::HashSet;
use std::process;

use block2::RcBlock;
use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use objc2::{AnyThread as _, rc::Retained};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGRectContainsPoint, CGRectOffset};
use objc2_foundation::NSRect;
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{SCContentFilter, SCShareableContent, SCStreamConfiguration};

use crate::macos::capture::{self, DesktopFrame};
use crate::macos::export::ScreenshotFormat;
use crate::macos::material::window_test::bench::compare::{FIRST, POSITIONS, TRACE_Y};
use crate::macos::material::window_test::record::Recorder;
use crate::macos::stream::{LiveFeed, ScreenPixels};
use rsnap_capture_core::MonitorRect;

pub(super) struct Source {
	filter: Retained<SCContentFilter>,
	config: Retained<SCStreamConfiguration>,
	monitor: MonitorRect,
	pub(super) window_rect: NSRect,
}
impl Source {
	pub async fn new(id: u32) -> Result<Self> {
		let (tx, rx) = async_channel::bounded(1);
		let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
			let result = unsafe { content.as_ref() }
				.ok_or_else(|| {
					unsafe { err.as_ref() }.map_or_else(
						|| "Missing fixture display".into(),
						|e| e.localizedDescription().to_string(),
					)
				})
				.and_then(|content| Self::from_window(content, id));
			let _ = tx.try_send(result);
		});

		unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };

		rx.recv().await?.map_err(Error::msg)
	}
	fn from_window(content: &SCShareableContent, id: u32) -> Result<Self, String> {
		unsafe {
			let window = content
				.windows()
				.iter()
				.find(|w| {
					w.windowID() == id
						&& w.owningApplication()
							.is_some_and(|a| a.processID() == process::id() as i32)
				})
				.ok_or("Missing private source window")?;
			let r = window.frame();
			let center =
				CGPoint::new(r.origin.x + r.size.width * 0.5, r.origin.y + r.size.height * 0.5);
			let display = content
				.displays()
				.iter()
				.find(|d| CGRectContainsPoint(d.frame(), center))
				.ok_or("Missing fixture display")?;
			// An inclusion list excludes the desktop, Dock, menu bar, and all other windows.
			let filter = SCContentFilter::initWithDisplay_includingWindows(
				SCContentFilter::alloc(),
				&display,
				&NSArray::from_slice(&[&*window]),
			);
			let (monitor, config) =
				capture::display_configuration(&display, &filter, ScreenshotFormat::Sdr);
			let origin = display.frame().origin;
			let window_rect = CGRectOffset(r, -origin.x, -origin.y);

			Ok(Self { filter, config, monitor, window_rect })
		}
	}
	pub async fn observe_window(mut self, crop: Option<(u32, u32)>) -> Result<Recorder, String> {
		if let Some((width, height)) = crop {
			self.window_rect.size.width = width.into();
			self.window_rect.size.height = height.into();
		}

		unsafe {
			let scale = f64::from(self.filter.pointPixelScale());

			self.config.setSourceRect(self.window_rect);
			self.config.setWidth((self.window_rect.size.width * scale).round() as usize);
			self.config.setHeight((self.window_rect.size.height * scale).round() as usize);
		}

		Recorder::with_filter(self.filter, &self.config).await
	}
	pub async fn snapshot(&self) -> Result<DesktopFrame> {
		capture::capture_snapshot(&self.filter, &self.config, self.monitor, ScreenshotFormat::Sdr)
			.recv()
			.await?
			.map_err(Error::msg)
	}
	pub async fn stream(&self) -> Result<LiveFeed> {
		unsafe { self.config.setMinimumFrameInterval(objc2_core_media::kCMTimeZero) };

		let mut feed = LiveFeed::start(&self.filter, &self.config).map_err(Error::msg)?;

		feed.first_frame().await.map_err(Error::msg)?;

		Ok(feed)
	}
	pub async fn pointer_stream(&self, point: CGPoint) -> Result<LiveFeed> {
		let config = capture::stream_configuration(ScreenshotFormat::Sdr);
		let mut feed = LiveFeed::start_pointer(&self.filter, &config, self.monitor, point)
			.map_err(Error::msg)?;

		feed.first_frame().await.map_err(Error::msg)?;

		Ok(feed)
	}
	pub fn verify_trace(&self, seed: &ScreenPixels, feed: Option<&LiveFeed>) -> Result<()> {
		let mut colors = HashSet::new();

		for x in FIRST..FIRST + POSITIONS as i32 {
			let sample = |pixels: &ScreenPixels| {
				pixels.pointer_sample(self.monitor, x as f32 + 0.5, TRACE_Y, None).0
			};
			let rgb = sample(seed).ok_or_eyre("Missing source pixel on the replay path")?;

			colors.insert((rgb.r, rgb.g, rgb.b));

			if let Some(live) = feed {
				eyre::ensure!(
					live.pointer_sample(self.monitor, x as f32 + 0.5, TRACE_Y, None).0 == Some(rgb),
					"Live and frozen sources differ at trace x={x}"
				);
			}
		}

		eyre::ensure!(colors.len() >= 4, "Replay missed the private color pattern");

		println!(
			"native_source={}x{} trace_colors={}",
			unsafe { self.config.width() },
			unsafe { self.config.height() },
			colors.len()
		);

		Ok(())
	}
}
