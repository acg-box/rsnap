//! Check the one-shot and reusable OCR worker protocols.
#![cfg(target_os = "macos")]
#![allow(unused_crate_dependencies)]

use std::io::{Read as _, Seek as _, Write as _};
use std::process::{Command, Output, Stdio};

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

#[test]
fn stream_replies_before_eof_and_rejects_oversize_strips() {
	let mut child = Command::new(env!("CARGO_BIN_EXE_rsnap"))
		.args(["--recognize-text", "--stream"])
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.stderr(Stdio::null())
		.spawn()
		.expect("worker");
	let mut input = child.stdin.take().expect("stdin");
	let mut output = child.stdout.take().expect("stdout");

	for job in ["Vision", "Paddle"] {
		writeln!(input, r#"["{job}",4,4]"#).expect("header");

		input.write_all(&[0; 64]).expect("pixels");

		let mut len = [0; 4];

		output.read_exact(&mut len).expect("length");

		let mut bytes = vec![0; u32::from_le_bytes(len) as usize];

		output.read_exact(&mut bytes).expect("response");

		assert_eq!(bytes, br#"{"lines":[]}"#);
	}

	writeln!(input, r#"["Vision",4,90000]"#).expect("header");

	drop(input);

	assert!(!child.wait().expect("exit status").success());
}
