//! Sample interrupted transitions from their displayed value on the next redraw.
use std::{cell::RefCell, collections::HashMap, time::Instant};

use gpui::Window;
use objc2_app_kit::NSWorkspace;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum Track {
	Pointer,
	Selection,
}

pub(super) struct Motion {
	clock: Instant,
	reduce: bool,
	page: Tween,
	tracks: RefCell<HashMap<(&'static str, Track), Tween>>,
}
impl Motion {
	pub fn change_page(&mut self) {
		self.page = Tween { from: 0.62, to: 1., start: Instant::now() };

		self.tracks.get_mut().retain(|&(_, k), _| k != Track::Pointer);
	}

	pub fn frame(&mut self) {
		self.clock = Instant::now();
		self.reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
	}

	pub fn moving(&self) -> bool {
		!self.reduce
			&& (self.page.value(self.clock) != 1.
				|| self.tracks.borrow().values().any(|t| t.value(self.clock) != t.to))
	}

	pub fn schedule(&self, window: &Window) {
		if self.moving() {
			window.request_animation_frame();
		}
	}

	pub fn page(&self) -> f32 {
		if self.reduce { 1. } else { self.page.value(self.clock) }
	}

	pub fn value(&self, k: &'static str, track: Track, target: f32) -> f32 {
		let mut tracks = self.tracks.borrow_mut();
		let tween = tracks.entry((k, track)).or_insert(Tween {
			from: target,
			to: target,
			start: self.clock,
		});

		tween.aim(target, self.clock);

		if self.reduce { target } else { tween.value(self.clock) }
	}
}

impl Default for Motion {
	fn default() -> Self {
		let clock = Instant::now();

		Self {
			clock,
			reduce: false,
			page: Tween { from: 1., to: 1., start: clock },
			tracks: RefCell::default(),
		}
	}
}

struct Tween {
	from: f32,
	to: f32,
	start: Instant,
}
impl Tween {
	fn value(&self, now: Instant) -> f32 {
		let t = (now.saturating_duration_since(self.start).as_secs_f32() / 0.16).min(1.);

		self.to + (self.from - self.to) * (1. - t).powi(3)
	}

	fn aim(&mut self, to: f32, now: Instant) {
		if self.to != to {
			self.from = self.value(now);
			self.to = to;
			self.start = now;
		}
	}
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use crate::macos::settings::motion::{Motion, Track};

	#[test]
	fn reversing_a_transition_starts_at_the_displayed_value() {
		let value = |m: &Motion, target| m.value("button", Track::Pointer, target);
		let mut motion = Motion::default();

		assert_eq!(value(&motion, 0.), 0.);
		assert_eq!(value(&motion, 1.), 0.);

		motion.clock += Duration::from_millis(40);

		let halfway = value(&motion, 1.);

		assert!(halfway > 0. && halfway < 1.);
		assert_eq!(value(&motion, 0.), halfway);

		motion.clock += Duration::from_millis(160);

		assert_eq!(value(&motion, 0.), 0.);
		assert!(!motion.moving());
	}

	#[test]
	fn reduced_motion_shows_the_selected_state_immediately() {
		let mut motion = Motion { reduce: true, ..Default::default() };

		motion.change_page();
		motion.value("button", Track::Selection, 0.);

		assert_eq!(motion.value("button", Track::Selection, 1.), 1.);
		assert_eq!(motion.page(), 1.);
		assert!(!motion.moving());
	}
}
