use crate::geometry::{GlobalPoint, GlobalRect, MonitorRect, WindowRect};
use crate::protocol::{CursorIntent, ToolbarItemKind};

const RESIZE_HANDLE_RADIUS_POINTS: i32 = 12;
const RESIZE_EDGE_TOLERANCE_POINTS: i32 = 4;
const LIVE_SELECTION_DEFAULT_WIDTH: u32 = 320;
const LIVE_SELECTION_DEFAULT_HEIGHT: u32 = 200;
const LIVE_SELECTION_DRAG_THRESHOLD_POINTS: u32 = 1;

#[derive(Debug, Eq, PartialEq)]
pub(super) struct SelectionTarget {
	pub(super) rect: GlobalRect,
	pub(super) window_id: Option<u32>,
}
impl SelectionTarget {
	pub(super) fn area(rect: GlobalRect) -> Self {
		Self { rect, window_id: None }
	}
}

pub(super) fn drag_preview(
	live_press_start: Option<GlobalPoint>,
	point: GlobalPoint,
	active_monitor: Option<MonitorRect>,
) -> Option<GlobalRect> {
	let live_press_start = live_press_start?;
	let active_monitor = active_monitor?;
	// Drag endpoints describe rectangle edges, including the far edge after host rounding.
	let (left, width) =
		drag_axis(live_press_start.x, point.x, active_monitor.origin.x, active_monitor.width)?;
	let (top, height) =
		drag_axis(live_press_start.y, point.y, active_monitor.origin.y, active_monitor.height)?;

	if width.max(height) < LIVE_SELECTION_DRAG_THRESHOLD_POINTS {
		return None;
	}

	Some(GlobalRect::new(left, top, width.max(1), height.max(1)))
}

pub(super) fn default_selection(
	point: GlobalPoint,
	active_monitor: Option<MonitorRect>,
) -> GlobalRect {
	let half_width = (LIVE_SELECTION_DEFAULT_WIDTH / 2) as i32;
	let half_height = (LIVE_SELECTION_DEFAULT_HEIGHT / 2) as i32;
	let unclamped_x = point.x.saturating_sub(half_width);
	let unclamped_y = point.y.saturating_sub(half_height);
	let (origin_x, origin_y) = if let Some(monitor) = active_monitor {
		let max_x = if monitor.width > LIVE_SELECTION_DEFAULT_WIDTH {
			monitor
				.origin
				.x
				.saturating_add_unsigned(monitor.width)
				.saturating_sub_unsigned(LIVE_SELECTION_DEFAULT_WIDTH)
		} else {
			monitor.origin.x
		};
		let max_y = if monitor.height > LIVE_SELECTION_DEFAULT_HEIGHT {
			monitor
				.origin
				.y
				.saturating_add_unsigned(monitor.height)
				.saturating_sub_unsigned(LIVE_SELECTION_DEFAULT_HEIGHT)
		} else {
			monitor.origin.y
		};

		(unclamped_x.clamp(monitor.origin.x, max_x), unclamped_y.clamp(monitor.origin.y, max_y))
	} else {
		(unclamped_x, unclamped_y)
	};

	GlobalRect::new(origin_x, origin_y, LIVE_SELECTION_DEFAULT_WIDTH, LIVE_SELECTION_DEFAULT_HEIGHT)
}

pub(super) fn resolve_target(
	active_monitor: Option<MonitorRect>,
	highlighted_window: Option<WindowRect>,
) -> Option<SelectionTarget> {
	highlighted_window
		.and_then(|window| {
			window.global_rect().map(|rect| SelectionTarget { rect, window_id: window.window_id })
		})
		.or_else(|| {
			active_monitor.map(|monitor| {
				SelectionTarget::area(GlobalRect::new(
					monitor.origin.x,
					monitor.origin.y,
					monitor.width,
					monitor.height,
				))
			})
		})
}

pub(super) fn frozen_cursor_intent(
	point: GlobalPoint,
	selection: GlobalRect,
	selected_toolbar_item: ToolbarItemKind,
) -> CursorIntent {
	let selection_left = selection.x;
	let selection_top = selection.y;
	let selection_right = selection.x.saturating_add_unsigned(selection.width);
	let selection_bottom = selection.y.saturating_add_unsigned(selection.height);

	if point_in_handle(point, selection_left, selection_top, RESIZE_HANDLE_RADIUS_POINTS) {
		return CursorIntent::ResizeNorthWest;
	}
	if point_in_handle(point, selection_right, selection_bottom, RESIZE_HANDLE_RADIUS_POINTS) {
		return CursorIntent::ResizeSouthEast;
	}
	if point_in_handle(point, selection_right, selection_top, RESIZE_HANDLE_RADIUS_POINTS) {
		return CursorIntent::ResizeNorthEast;
	}
	if point_in_handle(point, selection_left, selection_bottom, RESIZE_HANDLE_RADIUS_POINTS) {
		return CursorIntent::ResizeSouthWest;
	}

	let on_vertical_edge = point.y >= selection_top
		&& point.y <= selection_bottom
		&& (point.x - selection_left).abs() <= RESIZE_EDGE_TOLERANCE_POINTS;

	if on_vertical_edge {
		return CursorIntent::ResizeWest;
	}

	let on_right_edge = point.y >= selection_top
		&& point.y <= selection_bottom
		&& (point.x - selection_right).abs() <= RESIZE_EDGE_TOLERANCE_POINTS;

	if on_right_edge {
		return CursorIntent::ResizeEast;
	}

	let on_top_edge = point.x >= selection_left
		&& point.x <= selection_right
		&& (point.y - selection_top).abs() <= RESIZE_EDGE_TOLERANCE_POINTS;

	if on_top_edge {
		return CursorIntent::ResizeNorth;
	}

	let on_bottom_edge = point.x >= selection_left
		&& point.x <= selection_right
		&& (point.y - selection_bottom).abs() <= RESIZE_EDGE_TOLERANCE_POINTS;

	if on_bottom_edge {
		return CursorIntent::ResizeSouth;
	}
	if selection.contains(point) {
		return match selected_toolbar_item {
			ToolbarItemKind::Text => CursorIntent::Text,
			ToolbarItemKind::Pointer => CursorIntent::Grab,
			_ => CursorIntent::Default,
		};
	}

	CursorIntent::Default
}

fn drag_axis(anchor: i32, current: i32, origin: i32, extent: u32) -> Option<(i32, u32)> {
	let end = origin.saturating_add_unsigned(extent);
	let start = anchor.min(current);

	if end <= origin || start < origin || anchor.max(current) > end {
		return None;
	}

	// Keep a one-point selection along the far edge inside the display.
	Some((start.min(end - 1), anchor.abs_diff(current)))
}

fn point_in_handle(point: GlobalPoint, handle_x: i32, handle_y: i32, radius: i32) -> bool {
	(point.x - handle_x).abs() <= radius && (point.y - handle_y).abs() <= radius
}

#[cfg(test)]
mod tests {
	use crate::geometry::{GlobalPoint, GlobalRect, MonitorRect, WindowRect};
	use crate::protocol::{CursorIntent, ToolbarItemKind};
	use crate::session::selection_interaction;

	fn monitor() -> MonitorRect {
		MonitorRect {
			id: 1,
			origin: GlobalPoint::new(100, 200),
			width: 640,
			height: 480,
			scale_factor_x1000: 2_000,
		}
	}

	#[test]
	fn drag_preview_requires_start_and_end_inside_monitor() {
		assert_eq!(
			selection_interaction::drag_preview(
				Some(GlobalPoint::new(120, 220)),
				GlobalPoint::new(180, 300),
				Some(monitor()),
			),
			Some(GlobalRect::new(120, 220, 60, 80))
		);
		assert_eq!(
			selection_interaction::drag_preview(
				Some(GlobalPoint::new(120, 220)),
				GlobalPoint::new(90, 300),
				Some(monitor()),
			),
			None
		);
	}

	#[test]
	fn drag_preview_accepts_display_boundaries_in_either_direction() {
		let display = MonitorRect { origin: GlobalPoint::new(-640, -240), ..monitor() };
		let center = GlobalPoint::new(-320, 0);

		for edge in [
			GlobalPoint::new(-640, 0),
			GlobalPoint::new(0, 0),
			GlobalPoint::new(-320, -240),
			GlobalPoint::new(-320, 240),
			GlobalPoint::new(-640, -240),
			GlobalPoint::new(0, -240),
			GlobalPoint::new(-640, 240),
			GlobalPoint::new(0, 240),
		] {
			let expected = GlobalRect::new(
				edge.x.min(center.x),
				edge.y.min(center.y),
				edge.x.abs_diff(center.x).max(1),
				edge.y.abs_diff(center.y).max(1),
			);

			for (anchor, current) in [(edge, center), (center, edge)] {
				assert_eq!(
					selection_interaction::drag_preview(Some(anchor), current, Some(display)),
					Some(expected)
				);
			}
		}

		assert_eq!(
			selection_interaction::drag_preview(
				Some(GlobalPoint::new(0, 240)),
				GlobalPoint::new(0, 100),
				Some(display)
			),
			Some(GlobalRect::new(-1, 100, 1, 140))
		);
		assert_eq!(
			selection_interaction::drag_preview(
				Some(GlobalPoint::new(0, 240)),
				GlobalPoint::new(-100, 240),
				Some(display)
			),
			Some(GlobalRect::new(-100, 239, 100, 1))
		);
		assert_eq!(
			selection_interaction::drag_preview(
				Some(center),
				GlobalPoint::new(1, 0),
				Some(display)
			),
			None
		);
	}

	#[test]
	fn drag_preview_ignores_unstarted_or_tiny_drags() {
		assert_eq!(
			selection_interaction::drag_preview(None, GlobalPoint::new(120, 220), Some(monitor()),),
			None
		);
		assert_eq!(
			selection_interaction::drag_preview(
				Some(GlobalPoint::new(120, 220)),
				GlobalPoint::new(120, 220),
				Some(monitor()),
			),
			None
		);
		assert_eq!(
			selection_interaction::drag_preview(
				Some(GlobalPoint::new(120, 220)),
				GlobalPoint::new(121, 220),
				None,
			),
			None
		);
	}

	#[test]
	fn default_selection_clamps_to_monitor_bounds() {
		assert_eq!(
			selection_interaction::default_selection(GlobalPoint::new(120, 230), Some(monitor())),
			GlobalRect::new(100, 200, 320, 200)
		);
		assert_eq!(
			selection_interaction::default_selection(GlobalPoint::new(730, 670), Some(monitor())),
			GlobalRect::new(420, 480, 320, 200)
		);
	}

	#[test]
	fn resolve_target_prefers_highlighted_window_over_monitor() {
		let window = WindowRect { window_id: Some(9), x: 130, y: 240, width: 70, height: 80 };

		assert_eq!(
			selection_interaction::resolve_target(Some(monitor()), Some(window)),
			Some(selection_interaction::SelectionTarget {
				rect: GlobalRect::new(130, 240, 70, 80),
				window_id: Some(9),
			})
		);
		assert_eq!(
			selection_interaction::resolve_target(Some(monitor()), None),
			Some(selection_interaction::SelectionTarget::area(GlobalRect::new(100, 200, 640, 480)))
		);
	}

	#[test]
	fn frozen_cursor_intent_tracks_resize_edges_and_tools() {
		let selection = GlobalRect::new(100, 200, 80, 60);

		assert_eq!(
			selection_interaction::frozen_cursor_intent(
				GlobalPoint::new(180, 230),
				selection,
				ToolbarItemKind::Pointer,
			),
			CursorIntent::ResizeEast
		);
		assert_eq!(
			selection_interaction::frozen_cursor_intent(
				GlobalPoint::new(120, 220),
				selection,
				ToolbarItemKind::Pointer,
			),
			CursorIntent::Grab
		);
		assert_eq!(
			selection_interaction::frozen_cursor_intent(
				GlobalPoint::new(120, 220),
				selection,
				ToolbarItemKind::Text,
			),
			CursorIntent::Text
		);
	}
}
