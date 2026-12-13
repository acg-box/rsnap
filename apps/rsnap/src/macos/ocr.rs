//! OCR runs in a separate process so an inference failure cannot close the editor.
pub(super) mod paddle;

use std::env;
use std::io::{self, Error, ErrorKind};
use std::ptr;
use std::{
	io::{Read as _, Write as _},
	process::Stdio,
	time::Duration,
};

use color_eyre::eyre::{self, OptionExt as _, Report, Result};
use image::RgbaImage;
use objc2::{AnyThread as _, ClassType as _};
use objc2_core_foundation::CFData;
use objc2_core_graphics::{
	CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
	kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSDictionary};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest};
use smol::Timer;
use smol::future;
use smol::io::AsyncWriteExt as _;

use crate::macos::{material, ocr::paddle::PREFERENCE};

pub(super) const ARGUMENT: &str = "--recognize-text";

const TIMEOUT_MESSAGE: &str = "Text recognition timed out. Try a smaller selection.";

pub(super) fn failure_message(error: &Report) -> &'static str {
	if error.downcast_ref::<Error>().is_some_and(|e| e.kind() == ErrorKind::TimedOut) {
		t!("Text recognition timed out. Try a smaller selection.")
	} else {
		t!("Could not recognize or copy text. Try again.")
	}
}

pub(super) fn worker() -> Result<()> {
	let mut args = env::args().skip(2);
	let width = args.next().ok_or_eyre("Missing OCR image width.")?.parse::<u32>()?;
	let height = args.next().ok_or_eyre("Missing OCR image height.")?.parse::<u32>()?;
	let engine = args.next();
	let stride = width as usize * 4;
	let mut pixels = Vec::new();

	io::stdin().read_to_end(&mut pixels)?;

	eyre::ensure!(
		!pixels.is_empty() && stride.checked_mul(height as usize) == Some(pixels.len()),
		"Invalid OCR image size."
	);

	if is_solid(&pixels) {
		return Ok(());
	}
	if engine.as_deref() == Some("paddle") {
		let image = RgbaImage::from_raw(width, height, pixels).ok_or_eyre("Invalid OCR image.")?;
		let engine = paddle::engine()?;
		let text = paddle::recognize(&engine, image)?;

		io::stdout().write_all(text.as_bytes())?;

		return Ok(());
	}

	let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&pixels)))
		.ok_or_eyre("Could not read OCR pixels.")?;
	let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
		.ok_or_eyre("Could not create OCR color space.")?;
	// The provider owns exactly one packed sRGB RGBA buffer of the checked size.
	let image = unsafe {
		CGImage::new(
			width as usize,
			height as usize,
			8,
			32,
			stride,
			Some(&space),
			CGBitmapInfo(CGImageAlphaInfo::Last.0),
			Some(&provider),
			ptr::null(),
			false,
			CGColorRenderingIntent::RenderingIntentDefault,
		)
	}
	.ok_or_eyre("Could not prepare OCR image.")?;
	let handler = unsafe {
		VNImageRequestHandler::initWithCGImage_options(
			VNImageRequestHandler::alloc(),
			&image,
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

	let mut lines = Vec::new();

	if let Some(results) = request.results() {
		for result in results.iter() {
			if let Some(first) = result.topCandidates(1).firstObject() {
				lines.push(first.string().to_string());
			}
		}
	}

	io::stdout().write_all(lines.join("\n").as_bytes())?;

	Ok(())
}

pub(super) async fn recognize(image: &RgbaImage) -> Result<String> {
	let pixels = image.as_raw();

	if is_solid(pixels) {
		return Ok(String::new());
	}

	let mut command = smol::process::Command::new(env::current_exe()?);

	command.arg(ARGUMENT).arg(image.width().to_string()).arg(image.height().to_string());

	if material::flag(PREFERENCE, false) && paddle::installed() {
		command.arg("paddle");
	}

	run(&mut command, pixels, Duration::from_secs(12)).await
}

fn is_solid(pixels: &[u8]) -> bool {
	let (pixels, _) = pixels.as_chunks::<4>();

	pixels.split_first().is_some_and(|(first, rest)| rest.iter().all(|pixel| pixel == first))
}

async fn run(
	command: &mut smol::process::Command,
	pixels: &[u8],
	deadline: Duration,
) -> Result<String> {
	let mut child =
		command.stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn()?;

	future::race(
		async move {
			let mut input = child.stdin.take().expect("piped worker stdin");

			input.write_all(pixels).await?;

			drop(input);

			let output = child.output().await?;

			eyre::ensure!(output.status.success(), "OCR worker exited with {}", output.status);

			Ok(String::from_utf8(output.stdout)?)
		},
		async {
			Timer::after(deadline).await;

			Err(Error::new(ErrorKind::TimedOut, TIMEOUT_MESSAGE).into())
		},
	)
	.await
}

#[cfg(test)]
mod tests {
	use image::RgbaImage;

	use crate::macos::ocr;

	#[test]
	fn solid_detection_keeps_even_one_changed_pixel() {
		let mut image = RgbaImage::from_pixel(20, 12, image::Rgba([26, 40, 100, 255]));

		assert!(ocr::is_solid(image.as_raw()));

		image.get_pixel_mut(19, 11)[0] += 1;

		assert!(!ocr::is_solid(image.as_raw()));
		assert!(!ocr::is_solid(&[]));
	}

	#[test]
	fn stalled_worker_times_out_even_when_stdin_is_full() {
		let mut command = smol::process::Command::new("/bin/sleep");

		command.arg("60");

		let error = smol::block_on(ocr::run(
			&mut command,
			&vec![0; 1_024 * 1_024],
			std::time::Duration::from_millis(100),
		))
		.expect_err("deadline");

		assert_eq!(error.to_string(), ocr::TIMEOUT_MESSAGE);
	}
}
