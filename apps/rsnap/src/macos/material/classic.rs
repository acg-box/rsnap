//! Native frosted glass for live HUDs and the frozen toolbar.
use block2::RcBlock;
use objc2::{MainThreadOnly as _, rc::Retained, runtime::Bool};
use objc2_app_kit::{
	NSColor, NSImage, NSRectFill, NSView, NSVisualEffectBlendingMode as Blend,
	NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
};
use objc2_foundation::{NSRect, NSSize};

pub(super) struct ClassicGlass {
	hud: Retained<NSVisualEffectView>,
	loupe: Retained<NSVisualEffectView>,
	toolbar: Retained<NSVisualEffectView>,
}
impl ClassicGlass {
	pub(super) fn new(parent: &NSView, metal: &NSView, strength: f64) -> Self {
		// Use the mask to adjust the material without fading the foreground content.
		let mask = (strength < 1.).then(|| {
			let alpha = strength.sqrt();
			let draw = RcBlock::new(move |rect: NSRect| {
				NSColor::colorWithCalibratedWhite_alpha(1., alpha).setFill();
				NSRectFill(rect);

				Bool::YES
			});

			NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(1., 1.), false, &draw)
		});
		let make = || {
			let view = NSVisualEffectView::initWithFrame(
				NSVisualEffectView::alloc(parent.mtm()),
				NSRect::ZERO,
			);

			view.setMaterial(NSVisualEffectMaterial::Popover);
			view.setState(NSVisualEffectState::Active);
			view.setBlendingMode(Blend::BehindWindow);
			view.setMaskImage(mask.as_deref());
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
			let blend = if scrolling { Blend::BehindWindow } else { Blend::WithinWindow };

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
		blend: Blend,
	) -> bool {
		[(&self.hud, live_hud), (&self.loupe, loupe), (&self.toolbar, toolbar)].into_iter().all(
			|(view, frame)| match frame {
				Some(frame) => !view.isHidden() && view.frame() == frame,
				None => view.isHidden(),
			},
		) && self.toolbar.blendingMode() == blend
	}
}
