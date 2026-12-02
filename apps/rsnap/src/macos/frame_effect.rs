//! Resolve macOS export preferences before rendering the frame on a worker.
use std::{path::PathBuf, sync::Arc};

use color_eyre::eyre::{self, Result};
use image::RgbaImage;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSUserDefaults};

use crate::macos::platform;
use rsnap_capture_core::CaptureFramePlan;
use rsnap_capture_core::CaptureFrameRenderImageRef;
use rsnap_capture_core::{CaptureFrameRenderKind, RgbaExportImage};

pub(super) struct FrameEffect {
	source: rsnap_capture_core::CaptureFrameSourceKind,
	background: rsnap_capture_core::CaptureFrameBackgroundKind,
	wallpaper: Option<PathBuf>,
}
impl FrameEffect {
	pub fn for_export(
		source: rsnap_capture_core::CaptureFrameSourceKind,
		window: &gpui::Window,
	) -> Option<Self> {
		if !NSUserDefaults::standardUserDefaults()
			.boolForKey(&NSString::from_str("captureFrameEffectEnabled"))
		{
			return None;
		}

		let scope = platform::preference("captureFrameApplicability");
		let applies = match source {
			rsnap_capture_core::CaptureFrameSourceKind::FullScreen
			| rsnap_capture_core::CaptureFrameSourceKind::Unknown => false,
			rsnap_capture_core::CaptureFrameSourceKind::DragRegion
			| rsnap_capture_core::CaptureFrameSourceKind::ScrollCapture => {
				matches!(scope.as_deref(), Some("drag_region" | "all" | "both"))
					|| (source == rsnap_capture_core::CaptureFrameSourceKind::ScrollCapture
						&& scope.as_deref() == Some("scroll_capture"))
			},
			rsnap_capture_core::CaptureFrameSourceKind::Window => {
				matches!(scope.as_deref(), None | Some("window" | "all" | "both"))
			},
		};

		if !applies {
			return None;
		}

		let background =
			Self::background(platform::preference("captureFrameBackground").as_deref());
		let wallpaper = (background
			== rsnap_capture_core::CaptureFrameBackgroundKind::SystemWallpaper)
			.then(|| Self::wallpaper_path(window))
			.flatten();

		Some(Self { source, background, wallpaper })
	}
	pub fn background(key: Option<&str>) -> rsnap_capture_core::CaptureFrameBackgroundKind {
		match key {
			Some("graphite") => rsnap_capture_core::CaptureFrameBackgroundKind::Graphite,
			Some("linen") => rsnap_capture_core::CaptureFrameBackgroundKind::Linen,
			Some("aurora") => rsnap_capture_core::CaptureFrameBackgroundKind::Aurora,
			_ => rsnap_capture_core::CaptureFrameBackgroundKind::SystemWallpaper,
		}
	}
	fn wallpaper_path(window: &gpui::Window) -> Option<PathBuf> {
		let screen = platform::native_view(window)?.window()?.screen()?;
		let path = NSWorkspace::sharedWorkspace().desktopImageURLForScreen(&screen)?.path()?;

		Some(PathBuf::from(path.to_string()))
	}
	pub fn background_for_hdr(
		&self,
		width: u32,
		height: u32,
		scale: u32,
	) -> Result<(CaptureFramePlan, Arc<RgbaExportImage>)> {
		let plan = rsnap_capture_core::capture_frame_plan(
			width,
			height,
			f64::from(scale) / 1_000.,
			self.source,
		)
		.ok_or_else(|| eyre::eyre!("Invalid frame dimensions."))?;
		let transparent = RgbaExportImage::from_image(RgbaImage::new(width, height));

		Ok((plan, self.render(Arc::new(transparent), scale)?))
	}
	pub fn render(&self, image: Arc<RgbaExportImage>, scale: u32) -> Result<Arc<RgbaExportImage>> {
		let wallpaper = self.wallpaper.as_ref().and_then(|path| {
			rsnap_capture_core::capture_frame_wallpaper_png_thumbnail_cached(path, 1_024)
				.ok()
				.flatten()
		});
		let frame = rsnap_capture_core::render_capture_frame_effect(
			CaptureFrameRenderImageRef::from_export(&image),
			self.background,
			f64::from(scale) / 1_000.,
			self.source,
			CaptureFrameRenderKind::FramedCapture,
			wallpaper.as_ref().map(CaptureFrameRenderImageRef::from_export),
		)?;

		Ok(frame.map(Arc::new).unwrap_or(image))
	}
}
