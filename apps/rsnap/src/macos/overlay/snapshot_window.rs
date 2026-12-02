//! Keep the fixed Quick Screenshot out of the moving Liquid Glass window's backing store.
use gpui::Window;
use objc2::{AnyThread as _, MainThreadOnly as _, rc::Retained};
use objc2_app_kit::NSImageDynamicRange;
use objc2_app_kit::{
	NSBackingStoreType, NSColor, NSImage, NSImageScaling, NSImageView, NSPanel,
	NSWindowAnimationBehavior, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::NSRect;

use crate::macos::platform;

pub(super) struct SnapshotWindow(Retained<NSPanel>);
impl SnapshotWindow {
	pub fn new(window: &Window, image: &CGImage) -> Option<Self> {
		let surface = platform::native_view(window)?;
		let parent = surface.window()?;
		let mtm = parent.mtm();
		let frame = parent.convertRectToScreen(surface.convertRect_toView(surface.bounds(), None));
		let panel = NSPanel::initWithContentRect_styleMask_backing_defer_screen(
			NSPanel::alloc(mtm),
			frame,
			NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
			NSBackingStoreType::Buffered,
			false,
			parent.screen().as_deref(),
		);

		unsafe { panel.setReleasedWhenClosed(false) };
		panel.setOpaque(true);
		panel.setBackgroundColor(Some(&NSColor::blackColor()));
		panel.setHasShadow(false);
		panel.setIgnoresMouseEvents(true);
		panel.setHidesOnDeactivate(false);
		panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
		panel.setFrame_display(frame, false);

		let view = NSImageView::initWithFrame(
			NSImageView::alloc(mtm),
			NSRect::new(Default::default(), frame.size),
		);

		if CGImage::bits_per_component(Some(image)) > 8 {
			view.setPreferredImageDynamicRange(NSImageDynamicRange::High);
		}

		view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
		view.setImage(Some(&NSImage::initWithCGImage_size(NSImage::alloc(), image, frame.size)));
		panel.setContentView(Some(&view));
		// The original overlay remains the input window and owns the native glass.
		unsafe { parent.addChildWindow_ordered(&panel, NSWindowOrderingMode::Below) };

		Some(Self(panel))
	}
}

impl Drop for SnapshotWindow {
	fn drop(&mut self) {
		if let Some(parent) = self.0.parentWindow() {
			parent.removeChildWindow(&self.0);
		}

		self.0.orderOut(None);
	}
}
