//! Highlight the live capture target while the pointer is over it.
#[path = "hover/sweep.rs"]
mod sweep;

use std::cell::Cell;
use std::env;

use objc2_app_kit::{NSView, NSWorkspace};
use objc2_foundation::NSRect;
use objc2_quartz_core::CATransaction;

use crate::macos::platform;
use sweep::Sweep;

pub(super) struct Hover {
	current: Cell<Option<Appearance>>,
	sweep: Sweep,
}
impl Hover {
	pub fn new(view: &NSView) -> Option<Self> {
		let reduce_motion = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
		let benchmark_static =
			cfg!(feature = "hud-bench") && env::var_os("RSNAP_HOVER_STATIC").is_some();

		if reduce_motion || benchmark_static {
			return None;
		}

		let parent = view.layer()?;
		let rates = view
			.window()
			.and_then(|w| w.screen())
			.and_then(|screen| platform::frame_rate_range(&screen));

		Some(Self { current: Cell::new(None), sweep: Sweep::new(&parent, rates)? })
	}
	pub fn update(&self, area: Option<NSRect>, dark: bool, scale: f64, corners: [f64; 4]) {
		let next = area.map(|rect| Appearance { rect, dark, scale, corners });
		let previous = self.current.replace(next);

		if previous == next {
			return;
		}

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		if area != previous.map(|style| style.rect) {
			self.sweep.stop();
		}

		if let Some(rect) = area {
			self.sweep.start(rect, dark, scale, corners);
		}

		CATransaction::commit();
	}
}

#[derive(Clone, Copy, PartialEq)]
struct Appearance {
	rect: NSRect,
	dark: bool,
	scale: f64,
	corners: [f64; 4],
}
