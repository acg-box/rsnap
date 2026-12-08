//! Read each window's corner shape once, away from live pointer updates.
use std::{
	collections::HashMap,
	time::{Duration, Instant},
};

use gpui::{Context, Window};
use rsnap_capture_core::{CaptureMode, GlobalRect};

use crate::macos::{capture, overlay::Overlay};

const HOVER_DWELL: Duration = Duration::from_millis(70);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
	id: u32,
	bounds: GlobalRect,
}

#[derive(Default)]
pub(super) struct HoverOutlines {
	current: Option<(Target, Instant)>,
	cached: HashMap<u32, (GlobalRect, [f64; 4])>,
	running: bool,
}
impl HoverOutlines {
	fn measured(&self, target: Target) -> Option<[f64; 4]> {
		let (bounds, corners) = self.cached.get(&target.id)?;

		(*bounds == target.bounds).then_some(*corners)
	}
}
impl Overlay {
	fn active_hover_target(&self) -> Option<Target> {
		let scene = self.core.scene_model();

		if scene.mode != CaptureMode::Live
			|| scene.live_selection_preview.is_some()
			|| self.busy
			|| self.material.as_ref()?.hover.is_none()
		{
			return None;
		}

		let window = scene.highlighted_window?;

		Some(Target { id: window.window_id?, bounds: window.global_rect()? })
	}
	pub(super) fn hover_corners(&self) -> [f64; 4] {
		self.active_hover_target()
			.and_then(|target| self.hover_outlines.measured(target))
			.unwrap_or_default()
	}
	pub(super) fn track_hover_outline(&mut self, window: &Window, cx: &mut Context<Self>) {
		let target = self.active_hover_target();
		let outlines = &mut self.hover_outlines;

		if target != outlines.current.map(|(target, _)| target) {
			outlines.current = target.map(|target| (target, Instant::now()));
		}
		if outlines.running || target.is_none_or(|target| outlines.measured(target).is_some()) {
			return;
		}

		outlines.running = true;

		cx.spawn_in(window, async move |view, cx| {
			loop {
				let pending = view.update_in(cx, |view, _, _| {
					let pending = view.hover_outlines.current.filter(|(target, _)| {
						view.active_hover_target() == Some(*target)
							&& view.hover_outlines.measured(*target).is_none()
					});

					view.hover_outlines.running = pending.is_some();

					pending
				});
				let Ok(Some((target, since))) = pending else { break };

				cx.background_executor().timer(HOVER_DWELL.saturating_sub(since.elapsed())).await;

				let ready = view.update_in(cx, |view, _, _| {
					view.active_hover_target() == Some(target)
						&& view.hover_outlines.current == Some((target, since))
				});

				match ready {
					Ok(true) => {},
					Ok(false) => continue,
					Err(_) => break,
				}

				let corners =
					capture::window_corners(target.id, target.bounds).await.unwrap_or_default();
				let applied = view.update_in(cx, |view, window, _| {
					view.hover_outlines.cached.insert(target.id, (target.bounds, corners));

					if corners != [0.; 4] && view.active_hover_target() == Some(target) {
						view.update_live(window);
					}
				});

				if applied.is_err() {
					break;
				}
			}
		})
		.detach();
	}
}
