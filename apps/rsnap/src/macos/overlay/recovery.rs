//! A blocked AppKit thread cannot order out its own input window.
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::{io::Result, thread::Builder, time::Duration};

use block2::RcBlock;
use objc2_core_foundation::{CFRunLoop, kCFRunLoopCommonModes};
use oslog::OsLog;

enum Signal {
	Responsive,
	Closed,
}

pub(in crate::macos) struct Recovery(Sender<Signal>);
impl Recovery {
	pub(in crate::macos) fn arm() -> Result<Self> {
		let (tx, rx) = mpsc::channel();
		let reply = tx.clone();

		Builder::new().name("rsnap-quick-recovery".into()).spawn(move || {
			let main = CFRunLoop::main().expect("AppKit has a main run loop");
			let pong = RcBlock::new(move || {
				let _ = reply.send(Signal::Responsive);
			});

			while let Err(RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_secs(1)) {
				// Common modes also service probes during menu and mouse tracking.
				unsafe {
					main.perform_block(kCFRunLoopCommonModes.map(|s| s.as_ref()), Some(&pong))
				};
				main.wake_up();

				match rx.recv_timeout(Duration::from_secs(6)) {
					Ok(Signal::Responsive) => {},
					Ok(Signal::Closed) | Err(RecvTimeoutError::Disconnected) => break,
					Err(RecvTimeoutError::Timeout) => {
						// WindowServer releases all of our windows on exit. Running AppKit
						// or exit handlers here could wait on the stalled main thread.
						OsLog::new("ink.hack.rsnap", "Capture").error(
							"Quick Screenshot main loop stopped responding. Releasing its windows.",
						);

						unsafe { libc::_exit(70) }
					},
				}
			}
		})?;

		Ok(Self(tx))
	}
}
impl Drop for Recovery {
	fn drop(&mut self) {
		let _ = self.0.send(Signal::Closed);
	}
}
