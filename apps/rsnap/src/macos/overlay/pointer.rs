//! Preserve native button order and coalesce adjacent pointer positions.
use std::{cell::RefCell, collections::VecDeque};

use gpui::{Context, Pixels, Point, Window};

use crate::macos::overlay::{Overlay, Phase, display_clock::Change};
use rsnap_capture_core::CaptureMode;

#[derive(Default)]
pub(super) struct PendingPointer(RefCell<VecDeque<(Point<Pixels>, Phase)>>);
impl PendingPointer {
	/// Return true when the new event is the only one left to dispatch.
	fn push(&self, point: Point<Pixels>, phase: Phase) -> bool {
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

	fn pop(&self) -> Option<(Point<Pixels>, Phase)> {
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
		window: &Window,
		cx: &mut Context<Self>,
	) -> impl Fn(Point<Pixels>, Phase) + Clone + use<> {
		let pending = self.pending_pointer.clone();
		#[cfg(feature = "hud-bench")]
		let separate_backdrop = self.bench_backdrop.is_some();
		#[cfg(not(feature = "hud-bench"))]
		let separate_backdrop = false;
		let live_hover = self.shows_sampler() && self.material.is_some();
		let clock = self.display_clock.clone();
		let this = cx.weak_entity();
		let app = window.to_async(cx);
		let (wake, wakeups) = async_channel::bounded(1);

		cx.spawn_in(window, async move |this, cx| {
			while wakeups.recv().await.is_ok() {
				if this.update_in(cx, Self::present_native_pointer).is_err() {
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
				if immediate
					&& only_event
					&& this.update_in(&mut app.clone(), Self::present_native_pointer).is_ok()
				{
					return;
				}
			}

			let _ = wake.try_send(());
		}
	}

	fn present_native_pointer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
		#[cfg(feature = "hud-bench")]
		let began = objc2_quartz_core::CACurrentMediaTime();

		if !self.drain_native_pointer(w, cx) || self.core.scene_model().mode != CaptureMode::Live {
			return;
		}
		if self.material.is_none() {
			self.request_live_frame(Change::Pointer, w, cx);

			return;
		}

		self.update_live(w);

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

	pub(super) fn drain_native_pointer(
		&mut self,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> bool {
		let mut moved = false;

		while let Some((point, phase)) = self.pending_pointer.pop() {
			// A release can freeze or close the capture in the middle of a batch.
			if self.core.scene_model().mode == CaptureMode::Live {
				moved |= self.apply_pointer(point, phase, window, cx);
			}
		}

		moved
	}
}

#[cfg(test)]
mod tests {
	use crate::macos::overlay::pointer::{PendingPointer, Phase};

	#[test]
	fn coalesce_motion_and_preserve_button_boundaries() {
		let pending = PendingPointer::default();
		let point = |x: f32| gpui::point(gpui::px(x), gpui::px(50.));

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
