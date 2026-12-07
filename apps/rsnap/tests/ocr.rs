//! Check the Vision worker's output for an empty screenshot selection.
#![cfg(target_os = "macos")]
#![allow(unused_crate_dependencies)]

use std::io::{Seek as _, Write as _};
use std::process::{Command, Output};

#[test]
fn blank_selection_returns_empty_text() {
	let result = recognize(362, 124, &vec![0; 362 * 124 * 4]);

	assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
	assert!(result.stdout.is_empty());
}

#[test]
fn invalid_selection_size_fails() {
	let result = recognize(4, 2, &[0; 16]);

	assert!(!result.status.success());
	assert!(result.stdout.is_empty());
}

fn recognize(width: u32, height: u32, pixels: &[u8]) -> Output {
	let mut input = tempfile::tempfile().expect("temporary pixel buffer");

	input.write_all(pixels).expect("write pixels");
	input.rewind().expect("rewind pixels");

	Command::new(env!("CARGO_BIN_EXE_rsnap"))
		.arg("--recognize-text")
		.arg(width.to_string())
		.arg(height.to_string())
		.stdin(input)
		.output()
		.expect("run Vision worker")
}
