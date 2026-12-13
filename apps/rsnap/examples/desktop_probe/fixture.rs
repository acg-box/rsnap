use std::fs;
use std::io;
use std::{
	env,
	error::Error,
	io::Write as _,
	thread,
	time::{Duration, Instant},
};

use objc2::{AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
	NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBezierPath, NSColor,
	NSEvent, NSPasteboard, NSPasteboardTypePNG, NSScreen, NSScrollView, NSTrackingArea,
	NSTrackingAreaOptions, NSView, NSViewBoundsDidChangeNotification, NSWindow, NSWindowStyleMask,
};
use objc2_core_graphics::{CGWindowLevelForKey, CGWindowLevelKey};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize};

objc2::define_class!(
	#[unsafe(super(NSView))]
	#[name="RsnapTestPatternView"]
	#[ivars=Pattern]
	struct PatternView;
	impl PatternView {
		#[unsafe(method(isFlipped))]
		fn flipped(&self)->bool {true}

		#[unsafe(method(acceptsFirstMouse:))]
		fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
			matches!(self.ivars(), Pattern::Scroll)
		}

		#[unsafe(method(mouseEntered:))]
		fn mouse_entered(&self, _event: &NSEvent) {
			println!("pointer=entered");
		}

		#[unsafe(method(mouseMoved:))]
		fn mouse_moved(&self, _event: &NSEvent) {
			println!("pointer=moved");
		}

		#[unsafe(method(mouseDown:))]
		fn mouse_down(&self, _event: &NSEvent) {
			println!("pointer=clicked");
		}

		#[unsafe(method(scrollBoundsChanged:))]
		fn scroll_bounds_changed(&self, _notification: &NSNotification) {
			println!("offsetY={:.2}", self.visibleRect().origin.y);
		}

		#[unsafe(method(drawRect:))]
		fn draw_rect(&self,dirty:NSRect){
			let bounds=self.bounds();
			match *self.ivars() {
				Pattern::Perimeter(pixel)=>{
					clip_edge_selections(bounds.size);
					NSColor::whiteColor().setFill();NSBezierPath::fillRect(bounds);
					NSColor::blackColor().setFill();
					NSBezierPath::fillRect(rect(pixel,pixel,bounds.size.width-2.*pixel,bounds.size.height-2.*pixel));
				}
				Pattern::Scroll=>draw_rows(bounds,dirty),
			}
		}
	}
);

enum Pattern {
	Perimeter(f64),
	Scroll,
}

pub(super) fn background(scroll: bool) -> Result<(), Box<dyn Error>> {
	let mtm = MainThreadMarker::new().ok_or("Fixture requires the main thread")?;
	let app = NSApplication::sharedApplication(mtm);

	app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
	app.finishLaunching();

	let screen = NSScreen::screens(mtm).firstObject().ok_or("No screen")?;
	let display = screen.frame();
	let frame = if scroll {
		let width = display.size.width.min(528.);
		let height = (display.size.height - 64.).min(824.);
		let left = (display.size.width - width).min(252.);

		rect(display.origin.x + left, display.max().y - 48. - height, width, height)
	} else {
		display
	};
	let window = unsafe {
		NSWindow::initWithContentRect_styleMask_backing_defer(
			NSWindow::alloc(mtm),
			frame,
			NSWindowStyleMask::Borderless,
			NSBackingStoreType::Buffered,
			false,
		)
	};

	unsafe {
		window.setReleasedWhenClosed(false);
	}

	let perimeter = env::args().any(|s| s == "--perimeter");
	let level = if perimeter {
		CGWindowLevelForKey(CGWindowLevelKey::PopUpMenuWindowLevelKey)
	} else if scroll {
		// Keep the fixture above the app restored after the reference capture.
		CGWindowLevelForKey(CGWindowLevelKey::FloatingWindowLevelKey)
	} else {
		CGWindowLevelForKey(CGWindowLevelKey::NormalWindowLevelKey)
	};

	window.setLevel(level as _);
	window.setHasShadow(false);
	window.setIgnoresMouseEvents(!scroll);
	window.setOpaque(!perimeter);

	let background = if perimeter { NSColor::clearColor() } else { NSColor::whiteColor() };

	window.setBackgroundColor(Some(&background));

	if perimeter || scroll {
		let size = if scroll { NSSize::new(frame.size.width, 5_760.) } else { frame.size };
		let pattern = if scroll {
			Pattern::Scroll
		} else {
			Pattern::Perimeter(1. / screen.backingScaleFactor())
		};
		let alloc = PatternView::alloc(mtm).set_ivars(pattern);
		let view: Retained<PatternView> =
			unsafe { objc2::msg_send![super(alloc),initWithFrame:NSRect::new(NSPoint::ZERO,size)] };

		if scroll {
			let scroll_view = NSScrollView::initWithFrame(
				NSScrollView::alloc(mtm),
				NSRect::new(NSPoint::ZERO, frame.size),
			);
			let tracking = unsafe {
				NSTrackingArea::initWithRect_options_owner_userInfo(
					NSTrackingArea::alloc(),
					NSRect::default(),
					NSTrackingAreaOptions::ActiveAlways
						| NSTrackingAreaOptions::InVisibleRect
						| NSTrackingAreaOptions::MouseEnteredAndExited
						| NSTrackingAreaOptions::MouseMoved,
					Some(&view),
					None,
				)
			};

			view.addTrackingArea(&tracking);
			scroll_view.setDocumentView(Some(&view));
			window.setContentView(Some(&scroll_view));

			let clip = unsafe { view.superview() }.ok_or("Missing fixture clip view.")?;

			clip.setPostsBoundsChangedNotifications(true);
			unsafe {
				NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
					&view,
					objc2::sel!(scrollBoundsChanged:),
					Some(NSViewBoundsDidChangeNotification),
					Some(&clip),
				);
			}
		} else {
			window.setContentView(Some(&view));
		}
	}

	window.setFrame_display(frame, true);
	window.orderFrontRegardless();
	window.display();

	println!(
		"display {} {} {}",
		display.size.width,
		display.size.height,
		screen.backingScaleFactor()
	);

	io::stdout().flush()?;

	app.run();

	Ok(())
}

pub(super) fn pasteboard() -> Result<(), Box<dyn Error>> {
	let deadline = Instant::now()
		+ Duration::from_millis(
			env::var("PASTEBOARD_WAIT_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(1_200),
		);

	loop {
		if let Some(png) =
			NSPasteboard::generalPasteboard().dataForType(unsafe { NSPasteboardTypePNG })
		{
			let bytes = png.to_vec();
			let img = image::load_from_memory(&bytes)?;

			if let Some(path) = env::var_os("PASTEBOARD_IMAGE_OUTPUT_PATH") {
				fs::write(path, bytes)?;
			}

			println!("width={} height={}", img.width(), img.height());

			return Ok(());
		}

		if Instant::now() >= deadline {
			return Err("No PNG on pasteboard".into());
		}

		thread::sleep(Duration::from_millis(20));
	}
}

// Cover the sixteen drag paths, leaving the rest of the desktop visible.
fn clip_edge_selections(size: NSSize) {
	let patches = NSBezierPath::bezierPath();
	let xs = [0., (size.width / 2.).floor(), size.width - 160.];
	let ys = [0., (size.height / 2.).floor(), size.height - 120.];

	for (col, x) in xs.into_iter().enumerate() {
		for (row, y) in ys.into_iter().enumerate() {
			if row != 1 || col != 1 {
				patches.appendBezierPathWithRect(rect(x - 1., y - 1., 162., 122.));
			}
		}
	}

	patches.addClip();
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
	NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn draw_rows(bounds: NSRect, dirty: NSRect) {
	let width = bounds.size.width;

	for band in (dirty.min().y.max(0.) / 8.) as u32..=(dirty.max().y / 8.) as u32 {
		let y = band as f64 * 8.;
		let row = band / 9;

		NSColor::colorWithCalibratedHue_saturation_brightness_alpha(
			(row * 37 % 360) as f64 / 360.,
			0.24,
			0.97,
			1.,
		)
		.setFill();
		NSBezierPath::fillRect(rect(0., y, width, 8.));
		NSColor::colorWithDeviceRed_green_blue_alpha(
			(band % 256) as f64 / 255.,
			(band / 256) as f64 / 255.,
			251. / 255.,
			1.,
		)
		.setFill();
		NSBezierPath::fillRect(rect(width * 0.5 - 4., y, 8., 8.));
		NSColor::colorWithCalibratedWhite_alpha(0.15, 1.).setFill();

		for x in (12..width as usize).step_by(64) {
			NSBezierPath::fillRect(rect(
				x as f64 + ((band * 17 + x as u32) % 29) as f64,
				y + 2.,
				6. + (band * 31 % 13) as f64,
				3.,
			));
		}
	}

	// Keep a small, off-center subject above the scroll test area.
	NSColor::whiteColor().setFill();
	NSBezierPath::fillRect(rect(24., 8., 280., 80.));
	NSColor::blackColor().setFill();
	NSBezierPath::fillRect(rect(88., 29., 42., 18.));
}
