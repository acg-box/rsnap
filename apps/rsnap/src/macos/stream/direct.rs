//! Qualify ScreenCaptureKit frames against the full display's native pixel grid.

use std::sync::Arc;

use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
	CGColorSpace, CGRectMakeWithDictionaryRepresentation, kCGColorSpaceSRGB,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
	CVImageBufferGetColorSpace, CVPixelBufferGetBytesPerRow, CVPixelBufferGetDataSize,
	CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
	CVPixelBufferIsPlanar,
};
use objc2_screen_capture_kit::{
	SCFrameStatus, SCStreamFrameInfoContentRect, SCStreamFrameInfoContentScale,
	SCStreamFrameInfoDisplayTime, SCStreamFrameInfoScaleFactor, SCStreamFrameInfoScreenRect,
	SCStreamFrameInfoStatus,
};

use crate::macos::stream::{ReadPixels, ScreenPixels, StreamFrame};
use rsnap_capture_core::MonitorRect;

pub(super) struct Format {
	screen: CGRect,
	scale: f64,
	width: usize,
	height: usize,
}
impl Format {
	pub(super) fn new(monitor: MonitorRect) -> Self {
		let scale = f64::from(monitor.scale_factor());
		let size = CGSize::new(monitor.width.into(), monitor.height.into());

		Self {
			screen: CGRect::new(
				CGPoint::new(monitor.origin.x.into(), monitor.origin.y.into()),
				size,
			),
			scale,
			width: (size.width * scale).round() as usize,
			height: (size.height * scale).round() as usize,
		}
	}

	pub(super) fn read(
		&self,
		sample: &CMSampleBuffer,
		pixels: ScreenPixels,
	) -> Option<StreamFrame> {
		let image = &pixels.0;
		let stride = CVPixelBufferGetBytesPerRow(image);
		let bytes = CVPixelBufferGetDataSize(image);

		if self.width == 0
			|| self.height == 0
			|| CVPixelBufferGetPixelFormatType(image) != u32::from_be_bytes(*b"BGRA")
			|| CVPixelBufferIsPlanar(image)
			|| CVPixelBufferGetWidth(image) != self.width
			|| CVPixelBufferGetHeight(image) != self.height
			|| self.width.checked_mul(4)? > stride
			|| stride.checked_mul(self.height)? > bytes.min(isize::MAX as usize)
		{
			return None;
		}

		let color_space = CVImageBufferGetColorSpace(image);

		if CGColorSpace::name(color_space.as_deref()).as_deref()
			!= Some(unsafe { kCGColorSpaceSRGB })
		{
			return None;
		}

		let display_tick = self.display_tick(sample)?;
		let pixels = Arc::new(ReadPixels::new(pixels)?);

		Some(StreamFrame::Direct(pixels, display_tick))
	}

	fn display_tick(&self, sample: &CMSampleBuffer) -> Option<u64> {
		unsafe {
			let attachments = sample.sample_attachments_array(false)?;

			if attachments.count() == 0 {
				return None;
			}

			let info =
				attachments.value_at_index(0).cast::<CFDictionary<CFString, CFType>>().as_ref()?;
			let number = |key: &CFString| info.get(key)?.downcast::<CFNumber>().ok();
			let rect = |key: &CFString| {
				let value = info.get(key)?.downcast::<CFDictionary>().ok()?;
				let mut rect = CGRect::ZERO;

				CGRectMakeWithDictionaryRepresentation(Some(&value), &mut rect).then_some(rect)
			};
			let status = number(SCStreamFrameInfoStatus.as_ref())?.as_i64()?;

			if status != SCFrameStatus::Complete.0 as i64
				|| !self.matches_geometry(
					rect(SCStreamFrameInfoScreenRect.as_ref())?,
					rect(SCStreamFrameInfoContentRect.as_ref())?,
					number(SCStreamFrameInfoScaleFactor.as_ref())?.as_f64()?,
					number(SCStreamFrameInfoContentScale.as_ref())?.as_f64()?,
				) {
				return None;
			}

			let tick = number(SCStreamFrameInfoDisplayTime.as_ref())?.as_i64()?;

			(tick > 0).then_some(tick as u64)
		}
	}

	fn matches_geometry(
		&self,
		screen: CGRect,
		content: CGRect,
		scale: f64,
		content_scale: f64,
	) -> bool {
		// ScreenCaptureKit occasionally expresses a pixel boundary one ULP from the exact value.
		let same = |a: f64, b: f64| (a - b).abs() * scale < 0.000_001;

		(scale - self.scale).abs() < 0.000_001
			&& content_scale == 1.
			&& same(screen.origin.x, self.screen.origin.x)
			&& same(screen.origin.y, self.screen.origin.y)
			&& same(screen.size.width, self.screen.size.width)
			&& same(screen.size.height, self.screen.size.height)
			&& same(content.origin.x, 0.)
			&& same(content.origin.y, 0.)
			&& same(content.size.width, self.screen.size.width)
			&& same(content.size.height, self.screen.size.height)
	}
}

#[cfg(test)]
mod tests {
	use objc2_core_foundation::{CGPoint, CGRect, CGSize};

	use crate::macos::stream::direct::Format;
	use rsnap_capture_core::{GlobalPoint, MonitorRect};

	#[test]
	fn rejects_cropped_repositioned_or_resampled_display_frames() {
		let format = Format::new(MonitorRect {
			id: 4,
			origin: GlobalPoint::new(-60, 24),
			width: 2_560,
			height: 1_080,
			scale_factor_x1000: 2_000,
		});
		let screen = format.screen;
		let content = CGRect::new(CGPoint::ZERO, screen.size);

		assert_eq!((format.width, format.height), (5_120, 2_160));
		assert!(format.matches_geometry(screen, content, 2., 1.));
		assert!(!format.matches_geometry(screen, content, 1., 1.));
		assert!(!format.matches_geometry(screen, content, 2., 0.5));
		assert!(!format.matches_geometry(content, content, 2., 1.));

		let cropped = CGRect::new(CGPoint::ZERO, CGSize::new(2_560., 1_079.));
		let shifted = CGRect::new(CGPoint::new(0.5, 0.), screen.size);

		assert!(!format.matches_geometry(screen, cropped, 2., 1.));
		assert!(!format.matches_geometry(screen, shifted, 2., 1.));
	}
}
