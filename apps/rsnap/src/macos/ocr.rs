//! OCR runs in a separate process so an inference failure cannot close the editor.
pub(super) mod paddle;

mod layout;
mod worker;

pub(super) use self::worker::worker;

use std::io::{Error, ErrorKind};

use color_eyre::eyre::{self, Report, Result};
use image::RgbaImage;
use objc2::{AnyThread as _, ClassType as _};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSDictionary};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest};
use serde::{Deserialize, Serialize};

use self::layout::{Line, Page};
use self::paddle::PREFERENCE;
use crate::macos::{hdr, material};

pub(super) const ARGUMENT: &str = "--recognize-text";

#[derive(Clone, Copy, Deserialize, Serialize)]
enum Job {
	Vision,
	Paddle,
}

pub(super) fn failure_message(error: &Report) -> &'static str {
	if error.downcast_ref::<Error>().is_some_and(|e| e.kind() == ErrorKind::TimedOut) {
		t!("Text recognition timed out. Try a smaller selection.")
	} else {
		t!("Could not recognize or copy text. Try again.")
	}
}

pub(super) async fn recognize(image: &RgbaImage) -> Result<String> {
	let job = if material::flag(PREFERENCE, false) && paddle::installed() {
		Job::Paddle
	} else {
		Job::Vision
	};

	Ok(worker::request(image, job).await?.text())
}

// Vision uses a lower-left origin. RGBA rows start at the top.
fn pixel_bounds(image: &RgbaImage, rect: CGRect) -> [u32; 4] {
	let width = f64::from(image.width());
	let height = f64::from(image.height());
	let left = (rect.origin.x * width).floor().clamp(0., width) as u32;
	let top = ((1. - rect.origin.y - rect.size.height) * height).floor().clamp(0., height) as u32;
	let right = ((rect.origin.x + rect.size.width) * width).ceil().clamp(0., width) as u32;
	let bottom = ((1. - rect.origin.y) * height).ceil().clamp(0., height) as u32;

	[left, top, right.saturating_sub(left), bottom.saturating_sub(top)]
}

fn vision(image: &RgbaImage) -> Result<Page> {
	let cg = hdr::sdr_layer(image)?;
	let handler = unsafe {
		VNImageRequestHandler::initWithCGImage_options(
			VNImageRequestHandler::alloc(),
			&cg,
			&NSDictionary::new(),
		)
	};
	let request = VNRecognizeTextRequest::new();

	request.setUsesLanguageCorrection(true);
	request.setAutomaticallyDetectsLanguage(true);

	let requests = NSArray::from_slice(&[request.as_super().as_super()]);

	handler
		.performRequests_error(&requests)
		.map_err(|error| eyre::eyre!("{}", error.localizedDescription()))?;

	let mut page = Page::default();

	if let Some(results) = request.results() {
		for result in results.iter() {
			if let Some(first) = result.topCandidates(1).firstObject() {
				let text = first.string().to_string();
				let bounds = pixel_bounds(image, unsafe { result.boundingBox() });

				page.lines.push(Line::new(text, bounds));
			}
		}
	}

	Ok(page)
}
