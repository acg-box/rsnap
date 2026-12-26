//! Every track runs on the NSH surface's display link. Retargeting starts
//! at the presentation value, even if the last transition is in flight.
use std::{
	cell::{Cell, RefCell},
	collections::HashMap,
	rc::Rc,
};

use nsh_core::prelude::{
	self, AnimatedValue, Curve, EaseMode, Easing, Element as _, Interactive as _, MouseEvent,
	ParentElement as _, Styled as _, View,
};

use crate::macos::settings::{Pane, dashboard};

const PAGE_MS: f32 = 160.;
const SELECTION_MS: f32 = 140.;
const CURVE: Easing = Easing::Curve(Curve::Cubic, EaseMode::Out);

// A dashboard refresh replaces the dynamic region. Keep tracks under the
// window's root owner so a change of page does not dispose their nodes.
pub(super) struct Motion {
	owner: nsh_core::element::Owner,
	section: Cell<Option<Pane>>,
	page: AnimatedValue,
	tracks: RefCell<HashMap<&'static str, (f32, AnimatedValue)>>,
	pointers: RefCell<HashMap<&'static str, Rc<Pointer>>>,
}
impl Motion {
	pub fn new() -> Self {
		Self {
			owner: nsh_core::element::Owner::current(),
			section: Cell::new(None),
			page: prelude::animated_value(1.),
			tracks: RefCell::default(),
			pointers: RefCell::default(),
		}
	}

	pub fn page(&self, pane: Pane) -> AnimatedValue {
		if self.section.replace(Some(pane)).is_some_and(|old| old != pane) {
			// The sidebar stays under the pointer while the page changes.
			for (&key, pointer) in self.pointers.borrow().iter() {
				if Pane::ALL.iter().any(|pane| pane.key() == key) {
					continue;
				}

				pointer.over.set(false);
				pointer.pressed.set(false);
				pointer.amount.set(0.);
			}

			self.page.set(0.62);

			aim(&self.page, 1., PAGE_MS);
		}

		self.page
	}

	pub fn selection(&self, key: &'static str, target: f32) -> AnimatedValue {
		let mut tracks = self.tracks.borrow_mut();
		let (last, value) = tracks
			.entry(key)
			.or_insert_with(|| (target, self.owner.run(|| prelude::animated_value(target))));

		if *last != target {
			*last = target;

			aim(value, target, SELECTION_MS);
		}

		*value
	}

	fn pointer(&self, id: &'static str) -> Rc<Pointer> {
		self.pointers
			.borrow_mut()
			.entry(id)
			.or_insert_with(|| {
				Rc::new(Pointer {
					over: Cell::new(false),
					pressed: Cell::new(false),
					amount: self.owner.run(|| prelude::animated_value(0.)),
				})
			})
			.clone()
	}

	pub fn hover(&self, id: &'static str) -> AnimatedValue {
		self.pointer(id).amount
	}

	pub fn interactive(&self, id: &'static str, button: View, dark: bool) -> View {
		let enter = self.pointer(id);
		let leave = enter.clone();
		let press = enter.clone();
		let release = enter.clone();

		button
			.key(id)
			.relative()
			.cursor_pointer()
			.child(
				prelude::view()
					.absolute()
					.left(prelude::px(0.))
					.top(prelude::px(0.))
					.size_full()
					.rounded(prelude::px(7.))
					.bg(dashboard::ink_for_theme(dark, 27))
					.bind_opacity(&enter.amount),
			)
			.on_mouse_enter(move |_: &MouseEvent| {
				enter.over.set(true);
				enter.refresh();
			})
			.on_mouse_leave(move |_: &MouseEvent| {
				leave.over.set(false);
				leave.refresh();
			})
			.on_press_down(move || {
				press.pressed.set(true);
				press.refresh();
			})
			.on_press_up(move || {
				release.pressed.set(false);
				release.refresh();
			})
	}
}

struct Pointer {
	over: Cell<bool>,
	pressed: Cell<bool>,
	amount: AnimatedValue,
}
impl Pointer {
	fn refresh(&self) {
		let over = self.over.get();
		let pressed = self.pressed.get();
		let duration = if pressed {
			65.
		} else if over {
			100.
		} else {
			145.
		};

		aim(&self.amount, emphasis(over, pressed), duration);
	}
}

fn aim(track: &AnimatedValue, target: f32, duration: f32) {
	if prelude::reduce_motion() {
		track.set(target);
	} else {
		drop(track.timing(target, duration, CURVE));
	}
}

fn emphasis(over: bool, pressed: bool) -> f32 {
	if pressed {
		1.
	} else if over {
		0.46
	} else {
		0.
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn pointer_emphasis_tracks_enter_drag_and_release() {
		assert_eq!(super::emphasis(false, false), 0.);
		assert_eq!(super::emphasis(true, false), 0.46);
		assert_eq!(super::emphasis(true, true), 1.);
		assert_eq!(super::emphasis(false, true), 1.);
	}
}
