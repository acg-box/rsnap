//! Give the desktop back immediately while keeping the OCR result visible.
use std::time::Duration;

use gpui::App;
use objc2::{MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{
	NSBackingStoreType, NSColor, NSFont, NSPanel, NSScreen, NSTextField, NSWindow,
	NSWindowStyleMask,
};
use objc2_foundation::NSPoint;
use objc2_foundation::NSString;

use crate::macos::selection;

pub(super) struct Location {
	screen: Retained<NSScreen>,
	level: isize,
}
impl Location {
	pub(super) fn hide_capture(parent: &NSWindow) -> Option<Self> {
		let location = Self { screen: parent.screen()?, level: parent.level() };

		parent.orderOut(None);

		Some(location)
	}
	pub(super) fn show(&self, message: &str, cx: &App) {
		let toast = self.present(message);
		let timer = cx.background_executor().timer(Duration::from_millis(2_200));

		cx.spawn(async move |_| {
			timer.await;

			drop(toast);
		})
		.detach();
	}
	pub(super) fn present(&self, message: &str) -> Toast {
		let mtm = self.screen.mtm();
		let label = NSTextField::labelWithString(&NSString::from_str(message), mtm);

		label.setFont(Some(&NSFont::systemFontOfSize(13.)));
		label.setTextColor(Some(&NSColor::whiteColor()));
		label.sizeToFit();

		let size = label.frame().size;
		let width = size.width.ceil() + 32.;
		let visible = self.screen.visibleFrame();
		let frame = selection::rect(
			visible.origin.x + (visible.size.width - width) * 0.5,
			visible.origin.y + 28.,
			width,
			38.,
		);
		let panel = NSPanel::initWithContentRect_styleMask_backing_defer_screen(
			NSPanel::alloc(mtm),
			frame,
			NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
			NSBackingStoreType::Buffered,
			false,
			Some(&self.screen),
		);

		panel.setFrame_display(frame, false);
		panel.setIgnoresMouseEvents(true);
		panel.setHidesOnDeactivate(false);
		panel.setOpaque(false);
		panel.setBackgroundColor(Some(&NSColor::clearColor()));
		panel.setHasShadow(true);
		panel.setLevel(self.level);

		if let Some(view) = panel.contentView() {
			view.setWantsLayer(true);

			if let Some(layer) = view.layer() {
				layer.setCornerRadius(19.);
				layer
					.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(0.13, 0.96).CGColor()));
			}

			label.setFrameOrigin(NSPoint::new(16., ((38. - size.height) * 0.5).round()));
			view.addSubview(&label);
		}

		panel.orderFrontRegardless();

		Toast(panel)
	}
}

pub(super) struct Toast(Retained<NSPanel>);
impl Drop for Toast {
	fn drop(&mut self) {
		self.0.orderOut(None);
	}
}
