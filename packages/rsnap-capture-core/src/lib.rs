//! Capture geometry, editing, stitching, and image export shared by Rsnap and its benchmarks.

pub mod auto_center;
pub mod bgra_frame;
pub mod capture_frame;
pub mod export;
pub mod frozen_edit;
pub mod frozen_overlay_export;
pub mod geometry;
pub mod minimap;
pub mod mosaic;
pub mod protocol;
pub mod scroll_stitching;
pub mod selection_transform;
pub mod session;
pub mod wallpaper;

mod point;
mod system_fonts;
mod text_rendering;

pub use self::{
	auto_center::{
		AutoCenterImageError, auto_center_margin_balance_shift_points,
		detect_auto_center_content_bounds_rgba,
	},
	bgra_frame::{BgraFrameView, loupe_patch_rgba_from_bgra_frame, sample_rgb_from_bgra_frame},
	capture_frame::{
		CaptureFrameBackgroundKind, CaptureFrameBackgroundPlan, CaptureFrameColorStop,
		CaptureFramePlan, CaptureFrameRenderImageRef, CaptureFrameRenderKind, CaptureFrameShadow,
		CaptureFrameSourceKind, capture_frame_aspect_fill_crop_rect, capture_frame_background_plan,
		capture_frame_plan, render_capture_frame_effect,
	},
	export::{DisplayPointRect, frozen_display_crop_rect},
	export::{
		PngCompression, RgbaExportImage, crop_export_image, crop_rgba_image,
		encode_png_lossless_fast, encode_png_lossless_fast_with_screen_scale,
	},
	frozen_edit::{
		FrozenOverlayEditArrow, FrozenOverlayEditColor, FrozenOverlayEditElement,
		FrozenOverlayEditMosaic, FrozenOverlayEditPen, FrozenOverlayEditPoint,
		FrozenOverlayEditRect, FrozenOverlayEditSession, FrozenOverlayEditSnapshot,
		FrozenOverlayEditSpotlight, FrozenOverlayEditSpotlightStyle, FrozenOverlayEditStrokeStyle,
		FrozenOverlayEditStyle, FrozenOverlayEditText, FrozenOverlayEditTextStyle,
		FrozenOverlayTextEdit,
	},
	frozen_overlay_export::{
		FrozenOverlayExportArrow, FrozenOverlayExportElement, FrozenOverlayExportMosaic,
		FrozenOverlayExportPen, FrozenOverlayExportPoint, FrozenOverlayExportSpotlight,
		FrozenOverlayExportSpotlightStyle, FrozenOverlayExportStrokeStyle, FrozenOverlayExportText,
		FrozenOverlayExportTextStyle, render_frozen_annotation_layer,
		render_frozen_overlay_export_rgba,
	},
	geometry::{
		GlobalPoint, GlobalRect, MonitorRect, MonitorRectPoints, RectPoints, Rgb, WindowHit,
		WindowRect,
	},
	minimap::{ScrollMinimapInput, ScrollMinimapPlan, scroll_minimap_plan},
	mosaic::frozen_mosaic_light_privacy_patch,
	protocol::{
		CaptureMode, CursorIntent, HostEffectKind, HostEvent, HostReport, HostRequest, HudModel,
		SceneModel, SessionConfig, ToolbarItemKind, ToolbarItemModel,
	},
	scroll_stitching::{ScrollStitchObserveOutcome, ScrollStitchSession},
	selection_transform::{
		FrozenSelectionTransformInput, FrozenSelectionTransformKind,
		frozen_selection_transform_hit_test, frozen_selection_transform_rect,
	},
	session::CaptureSessionCore,
	text_rendering::{FrozenOverlayTextBounds, measure_frozen_overlay_text_bounds},
	wallpaper::{
		capture_frame_wallpaper_png_thumbnail, capture_frame_wallpaper_png_thumbnail_cached,
	},
};
