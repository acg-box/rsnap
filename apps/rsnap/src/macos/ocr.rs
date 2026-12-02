//! Vision has its own process so an inference failure cannot close the editor.
use std::env;
use std::io::{self, Error, ErrorKind};
use std::{
	io::{Read as _, Write as _},
	process::Stdio,
	time::Duration,
};

use color_eyre::eyre::{self, Report, Result};
use objc2::{AnyThread as _, ClassType as _};
use objc2_foundation::{NSArray, NSData, NSDictionary};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest};
use smol::Timer;
use smol::future;
use smol::io::AsyncWriteExt as _;

pub(super) const ARGUMENT: &str = "--recognize-text";

const TIMEOUT_MESSAGE: &str = "Text recognition timed out. Try a smaller selection.";

pub(super) fn failure_message(error: &Report) -> &'static str {
	if error.downcast_ref::<Error>().is_some_and(|e| e.kind() == ErrorKind::TimedOut) {
		TIMEOUT_MESSAGE
	} else {
		"Could not recognize or copy text. Try again."
	}
}

pub(super) fn worker() -> Result<()> {
	let mut png = Vec::new();

	io::stdin().read_to_end(&mut png)?;

	let data = NSData::with_bytes(&png);
	let handler = VNImageRequestHandler::initWithData_options(
		VNImageRequestHandler::alloc(),
		&data,
		&NSDictionary::new(),
	);
	let request = VNRecognizeTextRequest::new();

	request.setUsesLanguageCorrection(true);
	request.setAutomaticallyDetectsLanguage(true);

	let requests = NSArray::from_slice(&[request.as_super().as_super()]);

	handler
		.performRequests_error(&requests)
		.map_err(|e| eyre::eyre!("{}", e.localizedDescription()))?;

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

pub(super) async fn recognize(png: &[u8]) -> Result<String> {
	let mut command = smol::process::Command::new(env::current_exe()?);

	command.arg(ARGUMENT);

	run(&mut command, png, Duration::from_secs(12)).await
}

async fn run(
	command: &mut smol::process::Command,
	png: &[u8],
	deadline: Duration,
) -> Result<String> {
	let mut child =
		command.stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true).spawn()?;

	future::race(
		async move {
			let mut input = child.stdin.take().expect("piped worker stdin");

			input.write_all(png).await?;

			drop(input);

			let output = child.output().await?;

			eyre::ensure!(output.status.success(), "Vision worker exited with {}", output.status);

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
	#[test]
	fn stalled_worker_times_out_even_when_stdin_is_full() {
		let mut command = smol::process::Command::new("/bin/sleep");

		command.arg("60");

		let error = smol::block_on(super::run(
			&mut command,
			&vec![0; 1_024 * 1_024],
			std::time::Duration::from_millis(100),
		))
		.expect_err("deadline");

		assert_eq!(error.to_string(), super::TIMEOUT_MESSAGE);
	}
}
