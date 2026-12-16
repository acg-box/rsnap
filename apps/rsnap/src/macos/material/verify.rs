//! Exercise AppKit view lifetimes and layout without creating a window.
use std::ptr;

use color_eyre::eyre::{self, OptionExt as _, Result};
use objc2::{MainThreadMarker, MainThreadOnly as _, runtime::AnyClass};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSView};
use objc2_app_kit::{NSGlassEffectViewStyle, NSVisualEffectBlendingMode};
use objc2_core_graphics::{
	CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGImageAlphaInfo,
};

use crate::macos::material::{ClassicStyle, LiquidGlass, classic::ClassicGlass, selection};

pub(in crate::macos) fn run() -> Result<()> {
	let mtm = MainThreadMarker::new().ok_or_eyre("AppKit needs the main thread")?;

	NSApplication::sharedApplication(mtm)
		.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);

	let bounds = selection::rect(0., 0., 640., 400.);
	let parent = NSView::initWithFrame(NSView::alloc(mtm), bounds);
	let metal = NSView::initWithFrame(NSView::alloc(mtm), bounds);

	parent.addSubview(&metal);

	let space = CGColorSpace::new_device_rgb().ok_or_eyre("Missing RGB color space")?;
	let context = unsafe {
		CGBitmapContextCreate(
			ptr::null_mut(),
			640,
			400,
			8,
			0,
			Some(&space),
			CGImageAlphaInfo::PremultipliedLast.0,
		)
	}
	.ok_or_eyre("Cannot create bitmap")?;
	let image =
		CGBitmapContextCreateImage(Some(&context)).ok_or_eyre("Cannot create seed image")?;
	let row = selection::rect(40., 210., 310., 30.);
	let expanded = selection::rect(40., 210., 310., 60.);
	let grid = selection::rect(40., 35., 110., 110.);

	for style in [ClassicStyle::Soft, ClassicStyle::Frosted] {
		let classic = ClassicGlass::new(&parent, &metal, style);

		for (hud, loupe, toolbar, scrolling, blend) in [
			(Some(row), Some(grid), None, false, NSVisualEffectBlendingMode::BehindWindow),
			(None, None, Some(row), false, NSVisualEffectBlendingMode::WithinWindow),
			(None, None, Some(expanded), false, NSVisualEffectBlendingMode::WithinWindow),
			(None, None, Some(row), true, NSVisualEffectBlendingMode::BehindWindow),
		] {
			classic.place(hud, loupe, toolbar, scrolling);

			eyre::ensure!(
				classic.verify(hud, loupe, toolbar, blend, style),
				"Classic Glass placement ({})",
				style.value()
			);
		}

		classic.place(None, None, None, false);
	}

	println!("PASS Soft/Frosted Classic Glass view transitions (offscreen)");

	let Some(class) = AnyClass::get(c"NSGlassEffectView") else { return Ok(()) };

	for clear in [true, false] {
		let glass = LiquidGlass::new(class, &metal, &parent, clear, None, mtm);
		let style =
			if clear { NSGlassEffectViewStyle::Clear } else { NSGlassEffectViewStyle::Regular };

		eyre::ensure!(
			[&glass.hud, &glass.loupe, &glass.toolbar].iter().all(|view| view.style() == style),
			"Unexpected Liquid Glass style"
		);

		for loupe in [Some(grid), Some(grid), None, Some(grid)] {
			glass.place_live(Some(row), loupe);

			eyre::ensure!(
				!glass.live.isHidden()
					&& !glass.hud.isHidden()
					&& glass.loupe.isHidden() == loupe.is_none()
					&& glass.toolbar.isHidden(),
				"Live surface visibility"
			);
		}

		glass.place_live(None, None);

		for frame in [row, expanded, row, expanded, row] {
			LiquidGlass::place(&glass.toolbar, Some(frame));

			eyre::ensure!(
				glass.live.isHidden() && !glass.toolbar.isHidden(),
				"Frozen surface visibility"
			);
			eyre::ensure!(
				glass.toolbar.frame() == frame && glass.toolbar.contentView().is_some(),
				"Toolbar layout"
			);
		}

		glass.update_backdrop(row, bounds, &image, None);

		let seed = glass.backdrop.image().ok_or_eyre("Missing scroll backdrop")?;

		glass.update_backdrop(row, bounds, &image, None);

		eyre::ensure!(
			glass.backdrop.frame() == row
				&& !glass.backdrop.isHidden()
				&& glass.backdrop.image().is_some_and(|image| ptr::eq(&*image, &*seed)),
			"Scroll lost its seed while waiting for an update"
		);
	}

	println!("PASS Clear/Regular Liquid Glass view transitions (offscreen)");

	Ok(())
}
