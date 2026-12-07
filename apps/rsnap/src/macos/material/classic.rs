//! Native frosted glass for live HUDs and the frozen toolbar.
use objc2::{MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{
	NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
	NSVisualEffectView, NSWindowOrderingMode,
};
use objc2_foundation::NSRect;

pub(super) struct ClassicGlass {
	hud: Retained<NSVisualEffectView>,
	loupe: Retained<NSVisualEffectView>,
	toolbar: Retained<NSVisualEffectView>,
}
impl ClassicGlass {
	pub(super) fn new(parent: &NSView, metal: &NSView) -> Self {
		let make = || {
			let view = NSVisualEffectView::initWithFrame(
				NSVisualEffectView::alloc(parent.mtm()),
				NSRect::ZERO,
			);

			view.setMaterial(NSVisualEffectMaterial::Popover);
			view.setState(NSVisualEffectState::Active);
			view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
			view.setWantsLayer(true);
			view.setHidden(true);

			if let Some(layer) = view.layer() {
				layer.setCornerRadius(18.);
				layer.setMasksToBounds(true);
			}

			parent.addSubview_positioned_relativeTo(
				&view,
				NSWindowOrderingMode::Below,
				Some(metal),
			);

			view
		};

		Self { hud: make(), loupe: make(), toolbar: make() }
	}
	pub(super) fn place(
		&self,
		live_hud: Option<NSRect>,
		loupe: Option<NSRect>,
		toolbar: Option<NSRect>,
		scrolling: bool,
	) {
		Self::show(&self.hud, live_hud);
		Self::show(&self.loupe, loupe);

		if toolbar.is_some() {
			// The frozen image is in our window. The scrolling desktop is behind it.
			let blend = if scrolling {
				NSVisualEffectBlendingMode::BehindWindow
			} else {
				NSVisualEffectBlendingMode::WithinWindow
			};

			if self.toolbar.blendingMode() != blend {
				self.toolbar.setBlendingMode(blend);
			}
		}

		Self::show(&self.toolbar, toolbar);
	}

	fn show(view: &NSVisualEffectView, frame: Option<NSRect>) {
		if let Some(frame) = frame {
			let old = view.frame();

			if old.size != frame.size {
				view.setFrame(frame);
			} else if old.origin != frame.origin {
				view.setFrameOrigin(frame.origin);
			}
		}

		let hidden = frame.is_none();

		if view.isHidden() != hidden {
			view.setHidden(hidden);
		}
	}
}

#[cfg(any(debug_assertions, feature = "hud-bench"))]
impl ClassicGlass {
	pub(super) fn verify(
		&self,
		live_hud: Option<NSRect>,
		loupe: Option<NSRect>,
		toolbar: Option<NSRect>,
		blend: NSVisualEffectBlendingMode,
	) -> bool {
		[(&self.hud, live_hud), (&self.loupe, loupe), (&self.toolbar, toolbar)].into_iter().all(
			|(view, frame)| match frame {
				Some(frame) => !view.isHidden() && view.frame() == frame,
				None => view.isHidden(),
			},
		) && self.toolbar.blendingMode() == blend
	}
}
