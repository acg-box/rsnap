//! Resolve subject bounds on the frozen pixels. On a textured background Vision
//! supplies instance labels in top-left image coordinates.
use std::slice;

use objc2::{AnyThread as _, ClassType as _};
use objc2_core_graphics::CGImage;
use objc2_core_video::{
	CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
	CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
	CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_OneComponent8,
};
use objc2_foundation::{NSArray, NSDictionary};
use objc2_vision::{VNGenerateForegroundInstanceMaskRequest, VNImageRequestHandler};

use crate::macos::capture::DesktopFrame;
use rsnap_capture_core::auto_center::{
	self, AutoCenterContent, CenterPlacement, SelectionBackground,
};
use rsnap_capture_core::{GlobalRect, RectPoints};

pub(super) fn selection(frame: &DesktopFrame, original: GlobalRect) -> Option<GlobalRect> {
	let pixels = frame.crop(original)?;
	let size = (pixels.width(), pixels.height());
	let (content, background) =
		auto_center::analyze_content(size.0, size.1, pixels.as_raw()).ok()?;
	let (size, subject) = match content {
		AutoCenterContent::Subject(rect) => (size, rect),
		AutoCenterContent::Textured => {
			let image = frame.native_crop(original)?;

			with_mask(&image, |bytes, stride, size| {
				Some((size, mask_bounds(bytes, stride, size.0 as usize)?))
			})?
		},
		AutoCenterContent::NoChange => return None,
	};
	let m = frame.monitor;
	let screen = GlobalRect::new(m.origin.x, m.origin.y, m.width, m.height);
	let plan = CenterPlacement::new(original, size, subject, screen)?;

	plan.best_safe_frame(original, |candidate| {
		safe_placement(frame, original, candidate, background)
	})
}

fn safe_placement(
	frame: &DesktopFrame,
	original: GlobalRect,
	plan: &CenterPlacement,
	background: Option<SelectionBackground>,
) -> Option<GlobalRect> {
	let r = plan.frame;

	if let Some(bg) = background {
		let scan = frame.crop(r)?;
		let base = frame.selection_pixels(original)?;
		let target = frame.selection_pixels(r)?;
		let dx = i64::from(target.x) - i64::from(base.x);
		let dy = i64::from(target.y) - i64::from(base.y);
		let safe = plan.avoid_new_content(original, (scan.width(), scan.height()), |x, y| {
			bg.exterior_foreground(scan.as_image(), (dx, dy), x, y)
		});

		return bg.preserves_detail(base, frame.selection_pixels(safe)?).then_some(safe);
	}

	let image = frame.native_crop(r)?;

	with_mask(&image, |bytes, stride, size| {
		Some(
			plan.avoid_new_content(original, size, |x, y| {
				bytes[y as usize * stride + x as usize] != 0
			}),
		)
	})
	// A mask in a second photo crop cannot distinguish an outside object from
	// the continuation of the original subject. Only accept a full-size move.
	.filter(|safe| *safe == r)
}

fn with_mask<T>(
	image: &CGImage,
	read: impl FnOnce(&[u8], usize, (u32, u32)) -> Option<T>,
) -> Option<T> {
	unsafe {
		let handler = VNImageRequestHandler::initWithCGImage_options(
			VNImageRequestHandler::alloc(),
			image,
			&NSDictionary::new(),
		);
		let request = VNGenerateForegroundInstanceMaskRequest::new();

		handler
			.performRequests_error(&NSArray::from_slice(&[request.as_super().as_super()]))
			.ok()?;

		let mask = request.results()?.firstObject()?.instanceMask();
		let size = (CVPixelBufferGetWidth(&mask), CVPixelBufferGetHeight(&mask));
		let stride = CVPixelBufferGetBytesPerRow(&mask);
		let flags = CVPixelBufferLockFlags::ReadOnly;

		if CVPixelBufferGetPixelFormatType(&mask) != kCVPixelFormatType_OneComponent8
			|| CVPixelBufferLockBaseAddress(&mask, flags) != 0
		{
			return None;
		}

		let ptr = CVPixelBufferGetBaseAddress(&mask).cast::<u8>();
		let bounds = if ptr.is_null() {
			None
		} else {
			read(
				slice::from_raw_parts(ptr, stride * size.1),
				stride,
				(size.0 as u32, size.1 as u32),
			)
		};

		CVPixelBufferUnlockBaseAddress(&mask, flags);

		bounds
	}
}

fn mask_bounds(bytes: &[u8], stride: usize, width: usize) -> Option<RectPoints> {
	let (mut x0, mut y0, mut x1, mut y1) = (width, usize::MAX, 0, 0);

	for (y, line) in bytes.chunks_exact(stride).enumerate() {
		let row = &line[..width];

		if let Some(left) = row.iter().position(|n| *n != 0) {
			x0 = x0.min(left);
			x1 = x1.max(row.iter().rposition(|n| *n != 0).unwrap_or(left) + 1);
			y0 = y0.min(y);
			y1 = y + 1;
		}
	}

	(x1 > x0).then(|| RectPoints::new(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

#[cfg(test)]
mod tests {
	#[test]
	fn union_of_subject_labels_excludes_mask_row_padding() {
		let bytes = [0, 0, 0, 12, 0, 3, 0, 12, 0, 0, 2, 12, 0, 0, 0, 12];

		assert_eq!(
			super::mask_bounds(&bytes, 4, 3),
			Some(rsnap_capture_core::RectPoints::new(1, 1, 2, 2))
		);
	}
}
