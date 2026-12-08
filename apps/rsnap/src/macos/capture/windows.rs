//! Build the selection map once, in WindowServer front-to-back order.
mod outline;

use block2::RcBlock;
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2_core_foundation::{
	CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
	CGImage, CGRectContainsRect, CGRectMakeWithDictionaryRepresentation, CGWindowLevelForKey,
	CGWindowLevelKey, CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds,
	kCGWindowLayer, kCGWindowName, kCGWindowNumber, kCGWindowOwnerName,
};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
	SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

use crate::macos::capture::{self, window_image};
use crate::macos::export::ScreenshotFormat;
use crate::macos::stream::ScreenPixels;
use rsnap_capture_core::{BgraFrameView, GlobalRect, MonitorRect, RectPoints, WindowRect};

pub(super) enum Candidate {
	Window(u32, CGRect),
	Dock(u32),
	MenuBar(CGRect),
}

pub(super) fn candidates() -> Result<Vec<Candidate>, String> {
	let list = CGWindowListCopyWindowInfo(
		CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
		0,
	)
	.ok_or("Cannot read the on-screen windows.")?;
	// Quartz returns an ordered array of window dictionaries with CFString keys.
	let list =
		unsafe { CFRetained::cast_unchecked::<CFArray<CFDictionary<CFString, CFType>>>(list) };
	let menu = i64::from(CGWindowLevelForKey(CGWindowLevelKey::MainMenuWindowLevelKey));
	let dock = i64::from(CGWindowLevelForKey(CGWindowLevelKey::DockWindowLevelKey));

	Ok(list
		.iter()
		.filter_map(|w| unsafe {
			let number = |key| w.get(key)?.downcast::<CFNumber>().ok()?.as_i64();
			let named = |key, value| {
				w.get(key)
					.and_then(|v| v.downcast::<CFString>().ok())
					.is_some_and(|v| *v == *CFString::from_static_str(value))
			};
			let level = number(kCGWindowLayer)?;
			let id = u32::try_from(number(kCGWindowNumber)?).ok()?;

			if level == dock && named(kCGWindowOwnerName, "Dock") && named(kCGWindowName, "Dock") {
				return Some(Candidate::Dock(id));
			}
			if level != 0
				&& !(level == menu
					&& named(kCGWindowName, "Menubar")
					&& named(kCGWindowOwnerName, "Window Server"))
			{
				return None;
			}

			let dict = w.get(kCGWindowBounds)?.downcast::<CFDictionary>().ok()?;
			let mut frame = CGRect::ZERO;

			CGRectMakeWithDictionaryRepresentation(Some(&dict), &mut frame).then_some(
				if level == 0 { Candidate::Window(id, frame) } else { Candidate::MenuBar(frame) },
			)
		})
		.collect())
}

pub(super) async fn resolve(
	candidates: Vec<Candidate>,
	content: Option<&SCShareableContent>,
) -> Vec<WindowRect> {
	let mut windows = Vec::with_capacity(candidates.len());

	for candidate in candidates {
		let (id, rect) = match candidate {
			Candidate::Window(id, rect) => (Some(id), rect),
			Candidate::MenuBar(rect) => (None, rect),
			Candidate::Dock(id) => {
				let Some(content) = content else { continue };
				let Some(dock) = (unsafe { content.windows().iter().find(|w| w.windowID() == id) })
				else {
					continue;
				};
				let Some(rect) = dock_bounds(&dock).await else { continue };

				if unsafe { content.displays().iter().any(|d| CGRectContainsRect(rect, d.frame())) }
				{
					continue;
				}

				(None, rect)
			},
		};

		windows.push(window_rect(id, rect));
	}

	windows
}

pub(super) async fn capture_shape(
	content: &SCShareableContent,
	id: u32,
	selection: GlobalRect,
	monitor: MonitorRect,
	format: ScreenshotFormat,
) -> Option<CFRetained<CGImage>> {
	let current = window_bounds(id)?;

	if !matching_window_bounds(selection, current) {
		return None;
	}

	let source = unsafe { content.windows().iter().find(|window| window.windowID() == id) }?;
	let scale = monitor.scale_factor();
	let size = RectPoints::new(0, 0, current.width, current.height).scaled(scale);
	let (filter, config) =
		isolated_window(&source, size.width as usize, size.height as usize, format);
	let (tx, rx) = async_channel::bounded(1);

	capture::capture_image(&filter, &config, move |image| {
		let _ = tx.try_send(image.ok());
	});

	let image = rx.recv().await.ok()??;
	let clip = monitor
		.clip_global_rect(
			selection.x,
			selection.y,
			selection.x.saturating_add_unsigned(selection.width),
			selection.y.saturating_add_unsigned(selection.height),
		)?
		.scaled(scale);
	let pixel_position = |coordinate: i32, origin: i32| {
		((i64::from(coordinate) - i64::from(origin)) as f64 * f64::from(scale)).round() as i64
	};
	let x = pixel_position(current.x, monitor.origin.x) - i64::from(clip.x);
	let y = pixel_position(current.y, monitor.origin.y) - i64::from(clip.y);

	window_image::align_shape(&image, x, y, clip.width, clip.height)
}

pub(super) async fn capture_corners(
	content: &SCShareableContent,
	id: u32,
	bounds: GlobalRect,
) -> Option<[f64; 4]> {
	let current = window_bounds(id)?;

	if current != bounds {
		return None;
	}

	let rect = CGRect::new(
		CGPoint::new(f64::from(bounds.x), f64::from(bounds.y)),
		CGSize::new(f64::from(bounds.width), f64::from(bounds.height)),
	);

	if !unsafe { content.displays().iter().any(|d| CGRectContainsRect(d.frame(), rect)) } {
		return None;
	}

	let source = unsafe { content.windows().iter().find(|window| window.windowID() == id) }?;
	let (width, height) = outline::sample_size(bounds.width, bounds.height);

	if width.min(height) < 8 {
		return None;
	}

	let (filter, config) = isolated_window(&source, width, height, ScreenshotFormat::Sdr);
	let pixels = window_pixels(&filter, &config).await?;

	pixels.with_pixels(|frame| outline::fit(frame, bounds.width, bounds.height)).flatten()
}

fn window_rect(id: Option<u32>, rect: CGRect) -> WindowRect {
	WindowRect {
		window_id: id,
		x: rect.origin.x as i64,
		y: rect.origin.y as i64,
		width: rect.size.width as i64,
		height: rect.size.height as i64,
	}
}

fn window_bounds(id: u32) -> Option<GlobalRect> {
	candidates().ok()?.into_iter().find_map(|candidate| match candidate {
		Candidate::Window(window_id, rect) if id == window_id => {
			window_rect(Some(id), rect).global_rect()
		},
		_ => None,
	})
}

fn isolated_window(
	source: &SCWindow,
	width: usize,
	height: usize,
	format: ScreenshotFormat,
) -> (Retained<SCContentFilter>, Retained<SCStreamConfiguration>) {
	unsafe {
		let filter =
			SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), source);
		let config = capture::stream_configuration(format);

		config.setWidth(width);
		config.setHeight(height);
		config.setScalesToFit(true);
		config.setShowsCursor(false);
		config.setShouldBeOpaque(false);
		config.setIgnoreShadowsSingleWindow(true);
		config.setIgnoreGlobalClipSingleWindow(true);

		(filter, config)
	}
}

fn matching_window_bounds(selected: GlobalRect, current: GlobalRect) -> bool {
	// The WindowServer can add or remove a one-point border on both sides of a window.
	// Keep the original crop and position the mask in screen coordinates.
	let centered = |origin, size, current_origin, current_size| {
		let near_edge = i64::from(current_origin) - i64::from(origin);
		let far_edge = near_edge + i64::from(current_size) - i64::from(size);

		near_edge == -far_edge && near_edge.abs() <= 1
	};

	centered(selected.x, selected.width, current.x, current.width)
		&& centered(selected.y, selected.height, current.y, current.height)
}

fn alpha_bounds(pixels: BgraFrameView<'_>, origin: CGPoint) -> Option<CGRect> {
	// Downsampling a Retina window rings outside its glass edge. Ignore that
	// faint fringe when computing the selectable bounds.
	let visible = |pixel: &[u8; 4]| pixel[3] >= 32;
	let mut left = pixels.width as usize;
	let mut top = pixels.height as usize;
	let mut right = 0;
	let mut bottom = 0;

	for (y, row) in pixels.bytes.chunks_exact(pixels.bytes_per_row).enumerate() {
		let row = &row.as_chunks::<4>().0[..pixels.width as usize];

		if let Some(x) = row.iter().position(visible) {
			left = left.min(x);
			right =
				right.max(row.iter().rposition(visible).expect("the row contains Dock pixels") + 1);
			top = top.min(y);
			bottom = y + 1;
		}
	}

	(right > left).then(|| {
		CGRect::new(
			CGPoint::new(origin.x + left as f64, origin.y + top as f64),
			CGSize::new((right - left) as f64, (bottom - top) as f64),
		)
	})
}

async fn window_pixels(
	filter: &SCContentFilter,
	config: &SCStreamConfiguration,
) -> Option<ScreenPixels> {
	let (tx, rx) = async_channel::bounded(1);
	let callback = RcBlock::new(move |sample: *mut CMSampleBuffer, _: *mut NSError| {
		let pixels = unsafe { sample.as_ref().and_then(|s| s.image_buffer()) }.map(ScreenPixels);
		let _ = tx.try_send(pixels);
	});

	unsafe {
		SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
			filter,
			config,
			Some(&callback),
		);
	}

	rx.recv().await.ok()?
}

// The Dock can own a transparent display-sized window. Read its alpha once at
// one pixel per screen point, including magnified icons and the glass shelf.
async fn dock_bounds(dock: &SCWindow) -> Option<CGRect> {
	let (tx, rx) = async_channel::bounded(1);

	unsafe {
		let frame = dock.frame();
		let filter =
			SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), dock);
		let config = SCStreamConfiguration::new();

		config.setWidth(frame.size.width.round() as usize);
		config.setHeight(frame.size.height.round() as usize);
		config.setShowsCursor(false);
		config.setShouldBeOpaque(false);
		config.setIgnoreShadowsSingleWindow(true);
		config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));

		let callback = RcBlock::new(move |sample: *mut CMSampleBuffer, _: *mut NSError| {
			let bounds = sample.as_ref().and_then(|s| s.image_buffer()).and_then(|b| {
				ScreenPixels(b).with_pixels(|p| alpha_bounds(p, frame.origin)).flatten()
			});
			let _ = tx.try_send(bounds);
		});

		SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(
			&filter,
			&config,
			Some(&callback),
		);
	}

	rx.recv().await.ok()?
}

#[cfg(test)]
mod tests {
	use objc2_core_foundation::CGRect;
	use objc2_core_foundation::{CGPoint, CGSize};

	use crate::macos::capture::windows;
	use rsnap_capture_core::{BgraFrameView, GlobalRect};

	#[test]
	fn window_shape_allows_a_centered_border_change_without_accepting_a_move() {
		let selection = GlobalRect::new(49, 108, 322, 192);
		let inset = GlobalRect::new(50, 108, 320, 192);

		assert!(windows::matching_window_bounds(selection, selection));
		assert!(windows::matching_window_bounds(selection, inset));
		assert!(windows::matching_window_bounds(inset, selection));
		assert!(!windows::matching_window_bounds(selection, GlobalRect::new(50, 108, 322, 192)));
		assert!(!windows::matching_window_bounds(selection, GlobalRect::new(51, 108, 318, 192)));
	}

	#[test]
	fn dock_bounds_ignore_empty_space_resampling_fringe_and_row_padding() {
		let origin = CGPoint::new(-1_200., -200.);
		let mut bytes = [0; 4 * 32];

		for row in bytes.as_chunks_mut::<32>().0 {
			row[24..].fill(255);
		}

		let bounds = |bytes: &[u8]| {
			windows::alpha_bounds(
				BgraFrameView { width: 6, height: 4, bytes_per_row: 32, bytes },
				origin,
			)
		};

		assert_eq!(bounds(&bytes), None);

		bytes[3] = 5;
		bytes[32 + 4 * 3 + 3] = 255;
		bytes[2 * 32 + 4 + 3] = 32;
		bytes[3 * 32 + 4 * 5 + 3] = 255;

		assert_eq!(
			bounds(&bytes),
			Some(CGRect::new(CGPoint::new(-1_199., -199.), CGSize::new(5., 3.)))
		);
	}
}
