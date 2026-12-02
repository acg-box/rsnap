//! Check the Vision worker's output for an empty screenshot selection.
#![cfg(target_os = "macos")]
#![allow(unused_crate_dependencies)]

use std::{io::Seek as _, process::Command};

use image::ImageFormat;
use image::RgbImage;

#[test]
fn blank_selection_returns_empty_text() {
	let mut png = tempfile::tempfile().expect("temporary PNG");

	RgbImage::new(362, 124).write_to(&mut png, ImageFormat::Png).expect("encode");

	png.rewind().expect("rewind PNG");

	let result = Command::new(env!("CARGO_BIN_EXE_rsnap"))
		.arg("--recognize-text")
		.stdin(png)
		.output()
		.expect("run Vision worker");

	assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
	assert!(result.stdout.is_empty());
}
