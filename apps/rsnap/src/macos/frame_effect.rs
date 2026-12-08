//! Resolve macOS export preferences before rendering the frame on a worker.
use std::{path::PathBuf, sync::Arc};

use color_eyre::eyre::{self, Result};
use gpui::Window;
use image::RgbaImage;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSUserDefaults};

use crate::macos::platform;
use rsnap_capture_core::CaptureFrameBackgroundKind;
use rsnap_capture_core::CaptureFramePlan;
use rsnap_capture_core::CaptureFrameRenderImageRef;
use rsnap_capture_core::CaptureFrameSourceKind;
use rsnap_capture_core::{CaptureFrameRenderKind, RgbaExportImage};

pub(super) const ALL_SCREENSHOTS: &str = "all_screenshots";

pub(super) struct FramePreferences {
	pub background: Option<CaptureFrameBackgroundKind>,
	pub scope: String,
}
impl FramePreferences {
	pub fn read() -> Self {
		Self::from_defaults(&NSUserDefaults::standardUserDefaults())
	}
	fn from_defaults(prefs: &NSUserDefaults) -> Self {
		let setting = |key| prefs.stringForKey(&NSString::from_str(key)).map(|s| s.to_string());
		let key = NSString::from_str("captureFrameEffectEnabled");
		let enabled = prefs.objectForKey(&key).map(|_| prefs.boolForKey(&key));

		Self::resolve(
			enabled,
			setting("captureFrameBackground").as_deref(),
			setting("captureFrameApplicability").as_deref(),
		)
	}
	fn resolve(enabled: Option<bool>, saved: Option<&str>, scope: Option<&str>) -> Self {
		let fresh = enabled.is_none() && saved.is_none();
		let background = if fresh {
			Some(CaptureFrameBackgroundKind::Aurora)
		} else if enabled == Some(true) && saved != Some("none") {
			Some(FrameEffect::background(saved))
		} else {
			None
		};
		let scope = match scope {
			Some("both") => "all",
			Some(value) => value,
			None if fresh => ALL_SCREENSHOTS,
			// Earlier versions enabled frames for windows unless the user selected a scope.
			None => "window",
		};

		Self { background, scope: scope.into() }
	}
	fn for_source(&self, source: CaptureFrameSourceKind) -> Option<CaptureFrameBackgroundKind> {
		let applies = match self.scope.as_str() {
			ALL_SCREENSHOTS => source != CaptureFrameSourceKind::Unknown,
			"all" => matches!(
				source,
				CaptureFrameSourceKind::Window
					| CaptureFrameSourceKind::DragRegion
					| CaptureFrameSourceKind::ScrollCapture
			),
			"window" => source == CaptureFrameSourceKind::Window,
			"drag_region" => matches!(
				source,
				CaptureFrameSourceKind::DragRegion | CaptureFrameSourceKind::ScrollCapture
			),
			"scroll_capture" => source == CaptureFrameSourceKind::ScrollCapture,
			_ => false,
		};

		self.background.filter(|_| applies)
	}
}

pub(super) struct FrameEffect {
	source: CaptureFrameSourceKind,
	background: CaptureFrameBackgroundKind,
	wallpaper: Option<PathBuf>,
}
impl FrameEffect {
	pub fn for_export(source: CaptureFrameSourceKind, window: &Window) -> Option<Self> {
		let background = FramePreferences::read().for_source(source)?;
		let wallpaper = (background == CaptureFrameBackgroundKind::SystemWallpaper)
			.then(|| Self::wallpaper_path(window))
			.flatten();

		Some(Self { source, background, wallpaper })
	}
	pub fn background(key: Option<&str>) -> CaptureFrameBackgroundKind {
		match key {
			Some("graphite") => CaptureFrameBackgroundKind::Graphite,
			Some("linen") => CaptureFrameBackgroundKind::Linen,
			Some("aurora") => CaptureFrameBackgroundKind::Aurora,
			_ => CaptureFrameBackgroundKind::SystemWallpaper,
		}
	}
	fn wallpaper_path(window: &Window) -> Option<PathBuf> {
		let screen = platform::native_view(window)?.window()?.screen()?;
		let path = NSWorkspace::sharedWorkspace().desktopImageURLForScreen(&screen)?.path()?;

		Some(PathBuf::from(path.to_string()))
	}
	pub fn background_for_hdr(
		&self,
		width: u32,
		height: u32,
		scale: u32,
		window_shape: bool,
	) -> Result<(CaptureFramePlan, Arc<RgbaExportImage>)> {
		let plan = rsnap_capture_core::capture_frame_plan(
			width,
			height,
			f64::from(scale) / 1_000.,
			self.source,
		)
		.ok_or_else(|| eyre::eyre!("Invalid frame dimensions."))?;
		let transparent = RgbaExportImage::from_image(RgbaImage::new(width, height));

		Ok((plan, self.render(Arc::new(transparent), scale, window_shape)?))
	}
	pub fn render(
		&self,
		image: Arc<RgbaExportImage>,
		scale: u32,
		window_shape: bool,
	) -> Result<Arc<RgbaExportImage>> {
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
			if window_shape {
				CaptureFrameRenderKind::FramedWindow
			} else {
				CaptureFrameRenderKind::FramedCapture
			},
			wallpaper.as_ref().map(CaptureFrameRenderImageRef::from_export),
		)?;

		Ok(frame.map(Arc::new).unwrap_or(image))
	}
}

#[cfg(test)]
mod tests {
	use std::process;

	use image::Rgba;
	use objc2::AnyThread as _;

	use crate::macos::frame_effect::{
		ALL_SCREENSHOTS, Arc, CaptureFrameBackgroundKind, FrameEffect, FramePreferences, NSString,
		NSUserDefaults, RgbaExportImage, RgbaImage,
	};
	use rsnap_capture_core::CaptureFrameBackgroundKind::{Graphite, SystemWallpaper};
	use rsnap_capture_core::CaptureFrameSourceKind::{
		DragRegion, FullScreen, ScrollCapture, Unknown, Window,
	};

	#[test]
	fn fresh_preferences_frame_all_screenshot_sources_including_full_screen() {
		let suite = NSString::from_str(&format!("box.acg.rsnap.test.frame-{}", process::id()));
		let prefs =
			NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&suite)).unwrap();
		let selected = FramePreferences::from_defaults(&prefs);

		assert_eq!(selected.scope, ALL_SCREENSHOTS);

		for source in [Window, DragRegion, ScrollCapture, FullScreen] {
			assert_eq!(selected.for_source(source), Some(CaptureFrameBackgroundKind::Aurora));
		}

		assert_eq!(selected.for_source(Unknown), None);

		let pixel = Rgba([48, 171, 63, 255]);
		let image = RgbaExportImage::from_image(RgbaImage::from_pixel(40, 24, pixel));
		let frame = FrameEffect {
			source: FullScreen,
			background: selected.for_source(FullScreen).unwrap(),
			wallpaper: None,
		};
		let result = frame.render(Arc::new(image), 2_000, false).unwrap();

		assert!(result.width() > 40 && result.height() > 24);
		assert_eq!(*result.as_image().get_pixel(result.width() / 2, result.height() / 2), pixel);
		assert_ne!(*result.as_image().get_pixel(0, 0), pixel);
	}

	#[test]
	fn explicit_and_legacy_frame_preferences_keep_their_scope() {
		for (enabled, preset) in
			[(Some(false), Some("aurora")), (None, Some("linen")), (Some(true), Some("none"))]
		{
			let frame = FramePreferences::resolve(enabled, preset, Some(ALL_SCREENSHOTS));

			assert_eq!(frame.for_source(Window), None);
		}

		let legacy = FramePreferences::resolve(Some(true), None, None);

		assert_eq!(legacy.for_source(Window), Some(SystemWallpaper));
		assert_eq!(legacy.for_source(FullScreen), None);

		for (scope, expected) in [
			("window", [true, false, false, false]),
			("drag_region", [false, true, true, false]),
			("scroll_capture", [false, false, true, false]),
			("all", [true, true, true, false]),
			("both", [true, true, true, false]),
			(ALL_SCREENSHOTS, [true; 4]),
		] {
			let frame = FramePreferences::resolve(Some(true), Some("graphite"), Some(scope));

			for (source, selected) in
				[Window, DragRegion, ScrollCapture, FullScreen].into_iter().zip(expected)
			{
				assert_eq!(
					frame.for_source(source),
					selected.then_some(Graphite),
					"{scope}: {source:?}"
				);
			}
		}
	}
}
