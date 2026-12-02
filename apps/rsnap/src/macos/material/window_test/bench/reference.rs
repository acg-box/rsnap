//! Render a clock on the server so window capture and host motion can be compared in one frame.
use color_eyre::eyre::{OptionExt as _, Result};
use objc2::rc::Retained;
use objc2_app_kit::{NSColor, NSWindow};
use objc2_foundation::{NSNumber, NSString};
use objc2_quartz_core::{
	CABasicAnimation, CAFrameRateRange, CALayer, CAMediaTiming, CAMediaTimingFunction,
	kCAMediaTimingFunctionLinear,
};

use crate::macos::material::window_test::WIDTH;
use crate::macos::selection;
use rsnap_capture_core::BgraFrameView;

pub(super) fn install(window: &NSWindow) -> Result<Retained<CALayer>> {
	let root = window.contentView().and_then(|v| v.layer()).ok_or_eyre("Missing window layer")?;
	let track = CALayer::layer();
	let marker = CALayer::layer();
	let width = root.bounds().size.width;
	let hz = super::refresh_rate(window)? as f32;

	track.setFrame(selection::rect(0., 0., width, 5.));
	track.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
	track.setZPosition(100_000.);
	marker.setFrame(selection::rect(0., 0., 4., 5.));
	marker.setBackgroundColor(Some(&NSColor::whiteColor().CGColor()));
	track.addSublayer(&marker);
	root.addSublayer(&track);

	let key = NSString::from_str("position.x");
	let animation = CABasicAnimation::animationWithKeyPath(Some(&key));

	unsafe {
		animation.setFromValue(Some(&NSNumber::new_f64(3.)));
		animation.setToValue(Some(&NSNumber::new_f64(width - 3.)));
		animation.setTimingFunction(Some(&CAMediaTimingFunction::functionWithName(
			kCAMediaTimingFunctionLinear,
		)));
	}
	animation.setDuration(1.);
	animation.setRepeatCount(f32::INFINITY);
	animation.setPreferredFrameRateRange(CAFrameRateRange::new(hz, hz, hz));
	marker.addAnimation_forKey(&animation, Some(&key));

	Ok(track)
}

pub(super) fn position(frame: BgraFrameView<'_>) -> Option<usize> {
	let scale = (frame.width / WIDTH) as usize;

	for y in [2 * scale, frame.height as usize - 2 * scale - 1] {
		let start = y * frame.bytes_per_row;
		let row = frame.bytes[start..start + frame.width as usize * 4].as_chunks::<4>().0;
		let black = |rgb: &[u8; 4]| rgb[..3].iter().all(|&v| v < 25);
		let white = |rgb: &[u8; 4]| rgb[..3].iter().all(|&v| v > 225);

		if !black(row.first()?) || !black(row.last()?) {
			continue;
		}

		let Some(x) = row.iter().position(white) else { continue };
		let width = row[x..].iter().take_while(|rgb| white(rgb)).count();

		if (3 * scale..=5 * scale).contains(&width) {
			return Some(x);
		}
	}

	None
}
