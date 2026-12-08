//! Platform-neutral host/core protocol types.

use serde::{Deserialize, Serialize};

use crate::geometry::{GlobalPoint, GlobalRect, MonitorRect, Rgb, WindowRect};

/// Product-visible capture mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub enum CaptureMode {
	/// Capture UI is hidden.
	#[default]
	Hidden,
	/// Live targeting is active.
	Live,
	/// Frozen editing / action mode is active.
	Frozen,
}

/// Semantic cursor intent emitted by the product core.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub enum CursorIntent {
	/// Platform default cursor.
	#[default]
	Default,
	/// Crosshair targeting cursor.
	Crosshair,
	/// Open-hand affordance for a movable frozen selection.
	Grab,
	/// Closed-hand affordance while dragging a frozen selection.
	Grabbing,
	/// Resize north edge.
	ResizeNorth,
	/// Resize south edge.
	ResizeSouth,
	/// Resize east edge.
	ResizeEast,
	/// Resize west edge.
	ResizeWest,
	/// Resize north-east corner.
	ResizeNorthEast,
	/// Resize north-west corner.
	ResizeNorthWest,
	/// Resize south-east corner.
	ResizeSouthEast,
	/// Resize south-west corner.
	ResizeSouthWest,
	/// Text editing cursor.
	Text,
}

/// Host-owned effect surface that remains outside the Rust core.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum HostEffectKind {
	/// Copy the committed capture to the clipboard.
	CopyCapture,
	/// Save the committed capture to disk.
	SaveCapture,
	/// Run deferred text recognition.
	RecognizeText,
}

/// One semantic toolbar action surfaced by the product core.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum ToolbarItemKind {
	/// Pointer/move tool.
	Pointer,
	/// Pen annotation tool.
	Pen,
	/// Arrow annotation tool.
	Arrow,
	/// Text annotation tool.
	Text,
	/// Mosaic annotation tool.
	Mosaic,
	/// Spotlight annotation tool.
	Spotlight,
	/// Undo command.
	Undo,
	/// Redo command.
	Redo,
	/// Auto-center command.
	AutoCenter,
	/// Scroll-capture command.
	Scroll,
	/// OCR command.
	Ocr,
	/// Copy command.
	Copy,
	/// Save command.
	Save,
}
impl ToolbarItemKind {
	/// Whether this item is a sticky mode tool rather than an instant action.
	#[must_use]
	pub const fn is_mode_tool(self) -> bool {
		matches!(
			self,
			Self::Pointer | Self::Pen | Self::Arrow | Self::Text | Self::Mosaic | Self::Spotlight
		)
	}
}

/// Host-to-core event.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum HostEvent {
	/// Capture UI became active and should enter live mode.
	SessionActivated,
	/// Pointer position and optional RGB sample changed.
	PointerMoved {
		/// Global pointer location.
		point: GlobalPoint,
		/// Optional sampled color at the pointer location.
		rgb: Option<Rgb>,
		/// Current active monitor when the host knows it.
		active_monitor: Option<MonitorRect>,
		/// Current highlighted live window when the host knows it.
		highlighted_window: Option<WindowRect>,
	},
	/// Primary interaction began while targeting in live mode.
	PrimaryInteractionStarted {
		/// Global pointer location.
		point: GlobalPoint,
		/// Current active monitor when the host knows it.
		active_monitor: Option<MonitorRect>,
		/// Current highlighted live window when the host knows it.
		highlighted_window: Option<WindowRect>,
	},
	/// Primary interaction updated while targeting in live mode.
	PrimaryInteractionUpdated {
		/// Global pointer location.
		point: GlobalPoint,
		/// Current active monitor when the host knows it.
		active_monitor: Option<MonitorRect>,
		/// Current highlighted live window when the host knows it.
		highlighted_window: Option<WindowRect>,
	},
	/// Primary interaction completed while targeting in live mode.
	PrimaryInteractionCompleted {
		/// Global pointer location.
		point: GlobalPoint,
		/// Current active monitor when the host knows it.
		active_monitor: Option<MonitorRect>,
		/// Current highlighted live window when the host knows it.
		highlighted_window: Option<WindowRect>,
	},
	/// User requested session cancellation.
	CancelRequested,
	/// User requested copy.
	CopyRequested,
	/// User requested save.
	SaveRequested,
	/// User requested text recognition.
	RecognizeTextRequested,
	/// User toggled the live loupe.
	ToggleLoupe,
	/// User invoked a frozen toolbar item.
	ToolbarItemInvoked {
		/// Invoked toolbar item kind.
		item: ToolbarItemKind,
	},
}

/// Core-to-host command or capability request.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum HostRequest {
	/// Start native live capture.
	StartLiveCapture,
	/// Stop native live capture.
	StopLiveCapture,
	/// Request a frozen snapshot handoff from the native host for the provided selection.
	RequestFreezeSnapshot {
		/// Selection rectangle that should become the first visible frozen frame.
		selection: GlobalRect,
		/// Whether the frozen selection may be moved or resized after commit.
		selection_editable: bool,
		/// Identity of the selected window, when available.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		window_id: Option<u32>,
	},
	/// Start a native scroll-capture session for the current dragged-region freeze.
	StartScrollCapture,
	/// Perform a host-owned effect.
	PerformHostEffect(HostEffectKind),
}

/// Host-to-core report for completed capability or effect work.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum HostReport {
	/// A frozen snapshot was committed for the requested selection.
	FreezeSnapshotCommitted {
		/// Frozen selection rectangle in global coordinates.
		selection: GlobalRect,
	},
	/// A host-owned status message should be surfaced in the scene.
	StatusMessage {
		/// Human-readable status line.
		message: String,
	},
}

/// Configuration values the native host provides when creating a capture session.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct SessionConfig {
	/// Whether the host supports native text entry on this session path.
	pub allow_text_input: bool,
	/// Whether the host prefers the toolbar above the frozen selection.
	pub prefers_toolbar_above_selection: bool,
}
impl Default for SessionConfig {
	fn default() -> Self {
		Self { allow_text_input: true, prefers_toolbar_above_selection: false }
	}
}

/// Lightweight HUD model emitted by the product core.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct HudModel {
	/// Current pointer location when known.
	pub pointer: Option<GlobalPoint>,
	/// Current sampled color when known.
	pub rgb: Option<Rgb>,
	/// Whether the loupe should be visible.
	pub loupe_visible: bool,
}

/// One semantic toolbar item surfaced by the product core.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ToolbarItemModel {
	/// Stable semantic kind.
	pub kind: ToolbarItemKind,
	/// Whether the action is currently allowed.
	pub enabled: bool,
	/// Whether the item is currently selected.
	pub selected: bool,
}

/// Current semantic scene snapshot emitted by the product core.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct SceneModel {
	/// Current capture mode.
	pub mode: CaptureMode,
	/// Semantic cursor intent for the current interaction state.
	pub cursor_intent: CursorIntent,
	/// Current pointer location when known.
	pub pointer: Option<GlobalPoint>,
	/// Current active monitor when known.
	pub active_monitor: Option<MonitorRect>,
	/// Highlighted live window when one exists.
	pub highlighted_window: Option<WindowRect>,
	/// Live drag preview rectangle before a frozen capture commits.
	pub live_selection_preview: Option<GlobalRect>,
	/// Frozen selection rectangle in global coordinates when committed.
	pub frozen_selection: Option<GlobalRect>,
	/// Lightweight HUD state.
	pub hud: HudModel,
	/// Semantic toolbar items currently available.
	pub toolbar_items: Vec<ToolbarItemModel>,
	/// Optional human-readable status line.
	pub status_message: Option<String>,
}
impl SceneModel {
	/// Creates a hidden scene snapshot.
	#[must_use]
	pub fn hidden() -> Self {
		Self::default()
	}
}
