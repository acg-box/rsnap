//! Preserve native button order and coalesce adjacent pointer positions.
use std::{cell::RefCell, collections::VecDeque};

use nsh_core::element::{Point, Points};

use crate::macos::{
	host::Host,
	overlay::{Overlay, Phase, display_clock::Change},
};
use rsnap_capture_core::CaptureMode;

#[derive(Default)]
pub(super) struct PendingPointer(RefCell<VecDeque<(Point<Points>, Phase)>>);
impl PendingPointer {
	/// Return true when the new event is the only one left to dispatch.
	fn push(&self, point: Point<Points>, phase: Phase) -> bool {
		let mut events = self.0.borrow_mut();

		if phase.is_motion()
			&& let Some(last) = events.back_mut()
			&& last.1 == phase
		{
			last.0 = point;
		} else {
			events.push_back((point, phase));
		}

		events.len() == 1
	}

	fn pop(&self) -> Option<(Point<Points>, Phase)> {
		self.0.borrow_mut().pop_front()
	}
}

impl Phase {
	pub(super) fn is_motion(self) -> bool {
		matches!(self, Self::Move | Self::Drag)
	}
}

impl Overlay {
	pub(in crate::macos) fn native_pointer(
		&self,
		host: &Host<Self>,
	) -> impl Fn(Point<Points>, Phase) + Clone + use<> {
		let pending = self.pending_pointer.clone();
		#[cfg(feature = "hud-bench")]
		let separate_backdrop = self.bench_backdrop.is_some();
		#[cfg(not(feature = "hud-bench"))]
		let separate_backdrop = false;
		let live_hover = self.shows_sampler() && self.material.is_some();
		let clock = self.display_clock.clone();
		let this = host.listen();
		let (wake, wakeups) = async_channel::bounded(1);

		host.run(async move |this| {
			while wakeups.recv().await.is_ok() {
				if this.call(Self::present_native_pointer).is_err() {
					break;
				}
			}
		})
		.detach();

		move |point, phase| {
			let only_event = pending.push(point, phase);

			if phase.is_motion() {
				let immediate = separate_backdrop || live_hover && phase == Phase::Move;

				if !immediate && let Some(clock) = &clock {
					clock.request(Change::Pointer);

					return;
				}
				// Prepare native hover layers while AppKit still owns the input batch.
				// A nested event or queued button goes through the ordered drain.
				if immediate && only_event && this.call(Self::present_native_pointer).is_ok() {
					return;
				}
			}

			let _ = wake.try_send(());
		}
	}

	fn present_native_pointer(&mut self, host: &Host<Self>) {
		#[cfg(feature = "hud-bench")]
		let began = objc2_quartz_core::CACurrentMediaTime();

		if !self.drain_native_pointer(host) || self.core.scene_model().mode != CaptureMode::Live {
			return;
		}
		if self.material.is_none() {
			self.request_live_frame(Change::Pointer, host);

			return;
		}

		self.update_live(host);

		#[cfg(feature = "hud-bench")]
		let ready = objc2_quartz_core::CACurrentMediaTime();

		// AppKit commits the newest layer state when it finishes this batch of events.
		#[cfg(feature = "hud-bench")]
		super::display_clock::record_frame(
			began,
			None,
			ready,
			f32::from(self.pointer.x).floor() as i32,
			true,
		);
	}

	pub(super) fn drain_native_pointer(&mut self, host: &Host<Self>) -> bool {
		let mut moved = false;

		while let Some((point, phase)) = self.pending_pointer.pop() {
			// A release can freeze or close the capture in the middle of a batch.
			if self.core.scene_model().mode == CaptureMode::Live {
				moved |= self.apply_pointer(point, phase, host);
			}
		}

		moved
	}
}

#[cfg(test)]
mod tests {
	use nsh_core::element;

	use crate::macos::overlay::pointer::{PendingPointer, Phase};

	#[test]
	fn coalesce_motion_and_preserve_button_boundaries() {
		let pending = PendingPointer::default();
		let point = |x: f32| element::point(element::px(x), element::px(50.));

		for (i, phase) in [
			Phase::Move,
			Phase::Move,
			Phase::Down,
			Phase::Drag,
			Phase::Drag,
			Phase::Up,
			Phase::Move,
			Phase::Down,
			Phase::Up,
		]
		.into_iter()
		.enumerate()
		{
			let only_event = pending.push(point(i as f32), phase);

			assert_eq!(only_event, i < 2);
		}
		for (x, phase) in [
			(1., Phase::Move),
			(2., Phase::Down),
			(4., Phase::Drag),
			(5., Phase::Up),
			(6., Phase::Move),
			(7., Phase::Down),
			(8., Phase::Up),
		] {
			assert_eq!(pending.pop(), Some((point(x), phase)));
		}

		assert!(pending.pop().is_none());
	}
}
