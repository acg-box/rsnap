//! Build the selection map once, in WindowServer front-to-back order.
use block2::RcBlock;
use objc2::AnyThread as _;
use objc2_core_foundation::{
	CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
	CGRectContainsRect, CGRectMakeWithDictionaryRepresentation, CGWindowLevelForKey,
	CGWindowLevelKey, CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds,
	kCGWindowLayer, kCGWindowName, kCGWindowNumber, kCGWindowOwnerName,
};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
	SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

use crate::macos::stream::ScreenPixels;
use rsnap_capture_core::{BgraFrameView, WindowRect};

pub(super) enum Candidate {
	Window(u32, CGRect),
	Dock(u32),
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

			CGRectMakeWithDictionaryRepresentation(Some(&dict), &mut frame)
				.then_some(Candidate::Window(id, frame))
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
			Candidate::Window(id, rect) => (id, rect),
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

				(id, rect)
			},
		};

		windows.push(WindowRect {
			window_id: Some(id),
			x: rect.origin.x as i64,
			y: rect.origin.y as i64,
			width: rect.size.width as i64,
			height: rect.size.height as i64,
		});
	}

	windows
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
	use rsnap_capture_core::BgraFrameView;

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
