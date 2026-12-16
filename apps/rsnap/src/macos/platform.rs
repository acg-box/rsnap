pub(in crate::macos) mod hover;

use std::env;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::ptr;
use std::ptr::NonNull;
use std::rc::Rc;
use std::{fs, io::Write as _, path::PathBuf};

use block2::RcBlock;
use color_eyre::eyre::{self, Result};
use directories::UserDirs;
use gpui::Pixels;
use gpui::Point;
use gpui::Window;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::NSObject;
use objc2::{AnyThread as _, MainThreadOnly as _, Message as _};
use objc2_app_kit::NSApplication;
use objc2_app_kit::NSScreen;
use objc2_app_kit::NSWindow;
use objc2_app_kit::{NSCursor, NSTrackingArea, NSTrackingAreaOptions};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventType};
use objc2_app_kit::{NSView, NSWindowCollectionBehavior, NSWindowStyleMask};
use objc2_core_graphics::CGEvent;
use objc2_core_graphics::{CGWindowLevelForKey, CGWindowLevelKey};
use objc2_foundation::NSDate;
use objc2_foundation::NSISO8601DateFormatter;
use objc2_foundation::{NSString, NSUserDefaults};
use objc2_quartz_core::CAFrameRateRange;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tempfile::NamedTempFile;

use crate::macos::export::ScreenshotFormat;
use crate::macos::overlay::Phase;
use hover::Sampler;
use rsnap_capture_core::MonitorRect;

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind = objc2::MainThreadOnly]
	#[name = "RsnapLiveCursor"]
	struct LiveCursor;

	impl LiveCursor {
		#[unsafe(method(cursorUpdate:))]
		fn cursor_update(&self, _: &NSEvent) {
			let arrow = NSCursor::arrowCursor();
			if NSCursor::currentCursor() != arrow {
				arrow.set();
			}
		}
	}
);

/// Consume live drag input before AppKit hit testing. The outermost row can
/// lie exactly on an NSView's excluded upper bound.
pub(super) struct DragInput {
	monitors: Vec<Retained<AnyObject>>,
	_mouse_delivery: UncoalescedMouse,
	view: Retained<NSView>,
	area: Retained<NSTrackingArea>,
	_cursor: Retained<LiveCursor>,
}
impl DragInput {
	pub fn install(
		window: &Window,
		monitor: MonitorRect,
		initial_hover: Option<Point<Pixels>>,
		submit: impl Fn(Point<Pixels>, Phase) + Clone + 'static,
	) -> Option<Self> {
		let view = native_view(window)?;
		let native = view.window()?;
		let sampler = initial_hover
			.and_then(|initial| Sampler::new(native, monitor, initial, submit.clone()))
			.map(Rc::new);
		let route = move |event: &NSEvent, source: &'static str| {
			forward_pointer(event, monitor, sampler.as_deref(), source, &submit)
		};
		let local_route = route.clone();
		let block = RcBlock::new(move |pointer: NonNull<NSEvent>| {
			if local_route(unsafe { pointer.as_ref() }, "local") {
				ptr::null_mut()
			} else {
				pointer.as_ptr()
			}
		});
		let mask = NSEventMask::MouseMoved
			| NSEventMask::LeftMouseDown
			| NSEventMask::LeftMouseDragged
			| NSEventMask::LeftMouseUp;
		let token = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) }?;
		let external = RcBlock::new(move |pointer: NonNull<NSEvent>| {
			route(unsafe { pointer.as_ref() }, "global");
		});
		let mut tokens = vec![token];

		if let Some(global) =
			NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &external)
		{
			tokens.push(global);
		}

		// Moving the loupe invalidates tracking regions. Keep the live cursor on
		// the stationary input view so AppKit does not rebuild it on each move.
		let cursor: Retained<LiveCursor> =
			unsafe { objc2::msg_send![LiveCursor::alloc(view.mtm()), init] };
		let area = unsafe {
			NSTrackingArea::initWithRect_options_owner_userInfo(
				NSTrackingArea::alloc(),
				Default::default(),
				NSTrackingAreaOptions::CursorUpdate
					| NSTrackingAreaOptions::ActiveInActiveApp
					| NSTrackingAreaOptions::InVisibleRect,
				Some(&cursor),
				None,
			)
		};

		view.addTrackingArea(&area);

		Some(Self {
			monitors: tokens,
			view: view.retain(),
			area,
			_cursor: cursor,
			_mouse_delivery: UncoalescedMouse::new(),
		})
	}
}

impl Drop for DragInput {
	fn drop(&mut self) {
		self.view.removeTrackingArea(&self.area);

		for token in &self.monitors {
			unsafe { NSEvent::removeMonitor(token) }
		}
	}
}

/// Capture combines consecutive moves itself and keeps button transitions in order.
pub(super) struct UncoalescedMouse(bool);
impl UncoalescedMouse {
	pub fn new() -> Self {
		let was_enabled = NSEvent::isMouseCoalescingEnabled();

		if was_enabled {
			NSEvent::setMouseCoalescingEnabled(false);
		}

		Self(was_enabled)
	}
}

impl Drop for UncoalescedMouse {
	fn drop(&mut self) {
		if self.0 {
			NSEvent::setMouseCoalescingEnabled(true);
		}
	}
}

/// Allow the screen's current mode to lower its cadence between pointer updates.
pub(super) fn frame_rate_range(screen: &NSScreen) -> Option<CAFrameRateRange> {
	let maximum = screen.maximumFramesPerSecond() as f32;
	let interval = screen.maximumRefreshInterval();

	if maximum <= 0. || interval <= 0. {
		return None;
	}

	let minimum = (interval.recip() as f32).min(maximum);

	Some(CAFrameRateRange::new(minimum, maximum, 0.))
}

pub(super) fn forward_pointer(
	event: &NSEvent,
	monitor: MonitorRect,
	sampler: Option<&Sampler>,
	_source: &'static str,
	submit: &impl Fn(Point<Pixels>, Phase),
) -> bool {
	let Some((point, phase)) = display_pointer(event, monitor) else { return false };
	let latest = match sampler {
		Some(sampler) => sampler.event_point(point, phase, event.timestamp()),
		None => Some(point),
	};

	if let Some(latest) = latest {
		#[cfg(feature = "hud-bench")]
		crate::macos::overlay::display_clock::record_delivery(
			f32::from(latest.x),
			if latest == point { _source } else { "device" },
			(latest == point).then(|| event.timestamp()),
		);

		submit(latest, phase);
	}

	true
}

pub(super) fn native_view(window: &Window) -> Option<&NSView> {
	let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
	else {
		return None;
	};

	// GPUI owns this view for the lifetime of the borrowed window.
	Some(unsafe { handle.ns_view.cast::<NSView>().as_ref() })
}

pub(super) fn configure_overlay(native: &NSWindow, surface: &NSView) {
	let app = NSApplication::sharedApplication(native.mtm());

	if app.isHidden() {
		app.unhideWithoutActivation();
	}

	native.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
	native.setHasShadow(false);
	native.setHidesOnDeactivate(false);
	native.setAcceptsMouseMovedEvents(true);
	// Cover the source popup while selecting, on the Space where capture began.
	native.setLevel((CGWindowLevelForKey(CGWindowLevelKey::PopUpMenuWindowLevelKey) + 1) as _);
	native.setCollectionBehavior(
		NSWindowCollectionBehavior::MoveToActiveSpace
			| NSWindowCollectionBehavior::CanJoinAllApplications
			| NSWindowCollectionBehavior::FullScreenAuxiliary,
	);

	size_overlay(native, surface);

	// Keep the source app and its menus active until a selection is committed.
	native.orderFrontRegardless();
}

pub(super) fn size_overlay(native: &NSWindow, surface: &NSView) {
	let Some(screen) = native.screen() else { return };
	let screen_frame = screen.frame();
	let mut input_frame = screen_frame;

	// AppKit excludes maximum Y from a borderless window's hit region.
	input_frame.size.height += 1. / screen.backingScaleFactor();

	native.setFrame_display(input_frame, false);
	surface.setFrameSize(screen_frame.size);
}

pub(super) fn focus_overlay(native: &NSWindow, view: &NSView) -> bool {
	let app = NSApplication::sharedApplication(native.mtm());

	// Edge selections can put editing controls over the Dock or menu bar.
	// Keep them clickable, but let popup menus open above the editor.
	native.setLevel((CGWindowLevelForKey(CGWindowLevelKey::StatusWindowLevelKey) + 1) as _);
	app.activate();
	native.makeKeyAndOrderFront(None);

	let focused = native.makeFirstResponder(Some(view)) && native.isKeyWindow() && app.isActive();

	if focused {
		native.setHidesOnDeactivate(true);
	}

	focused
}

pub(super) fn preference(key: &str) -> Option<String> {
	NSUserDefaults::standardUserDefaults()
		.stringForKey(&NSString::from_str(key))
		.map(|s| s.to_string())
}

pub(super) fn output_directory() -> Result<PathBuf> {
	NSUserDefaults::standardUserDefaults()
		.URLForKey(&NSString::from_str("outputDirectory"))
		.and_then(|url| url.path())
		.map(|path| PathBuf::from(path.to_string()))
		.or_else(|| UserDirs::new().and_then(|dirs| dirs.desktop_dir().map(PathBuf::from)))
		.ok_or_else(|| eyre::eyre!("Choose an output directory."))
}

pub(super) fn filename_stem() -> String {
	let raw = preference("outputFilenamePrefix").unwrap_or_default();
	let cleaned: String = raw
		.trim()
		.chars()
		.map(|ch| if ch.is_alphanumeric() || ch == '-' { ch } else { '_' })
		.collect();
	let prefix = cleaned.trim_matches('_');
	let prefix = if prefix.is_empty() { "Rsnap" } else { prefix };

	format!("{prefix}-")
}

pub(super) fn filename_timestamp() -> String {
	NSISO8601DateFormatter::new().stringFromDate(&NSDate::date()).to_string().replace(':', "-")
}

pub(super) fn image_name(
	format: ScreenshotFormat,
	stem: &str,
	sequence: bool,
	stamp: &str,
	number: u64,
) -> String {
	let ext = format.extension();

	if sequence {
		format!("{stem}{number:04}.{ext}")
	} else if number == 1 {
		format!("{stem}{stamp}.{ext}")
	} else {
		format!("{stem}{stamp}-{number}.{ext}")
	}
}

pub(super) fn save_image(format: ScreenshotFormat, bytes: &[u8]) -> Result<PathBuf> {
	let directory = output_directory()?;

	fs::create_dir_all(&directory)?;

	let stem = filename_stem();
	let sequence = preference("outputNaming").as_deref() == Some("sequence");
	let mut number = 1_u64;

	if sequence {
		for entry in fs::read_dir(&directory)? {
			let name = entry?.file_name();
			let path = Path::new(&name);

			if path
				.extension()
				.is_some_and(|x| x.eq_ignore_ascii_case("png") || x.eq_ignore_ascii_case("heic"))
				&& let Some(n) = path
					.file_stem()
					.and_then(|s| s.to_str())
					.and_then(|s| s.strip_prefix(&stem))
					.and_then(|s| s.parse::<u64>().ok())
			{
				number = number
					.max(n.checked_add(1).ok_or_else(|| eyre::eyre!("File sequence exhausted."))?);
			}
		}
	}

	let stamp = filename_timestamp();
	let mut temp = NamedTempFile::new_in(&directory)?;

	temp.write_all(bytes)?;

	loop {
		let name = image_name(format, &stem, sequence, &stamp, number);
		let path = directory.join(name);

		match temp.persist_noclobber(&path) {
			Ok(_) => return Ok(path),
			Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
				temp = e.file;
				number =
					number.checked_add(1).ok_or_else(|| eyre::eyre!("File sequence exhausted."))?;
			},
			Err(e) => return Err(e.error.into()),
		}
	}
}

pub(super) fn capture_events_to_stdout() -> bool {
	static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

	*ENABLED.get_or_init(|| env::var_os("RSNAP_CAPTURE_EVENTS_STDOUT").is_some())
}

pub(super) fn capture_event(id: u64, event: &str, detail: &str) {
	static LOG: std::sync::OnceLock<oslog::OsLog> = std::sync::OnceLock::new();

	let record =
		format!("runID={} captureID={id} event={event} {detail}", crate::telemetry_run_id());

	LOG.get_or_init(|| oslog::OsLog::new("box.acg.rsnap", "Capture")).info(&record);

	if capture_events_to_stdout() {
		let _ = writeln!(io::stdout().lock(), "{record}");
	}
}

/// Windowless menu bar events and window events both use Quartz display coordinates.
fn display_pointer(event: &NSEvent, monitor: MonitorRect) -> Option<(Point<Pixels>, Phase)> {
	let cg = event.CGEvent()?;
	let p = CGEvent::location(Some(&cg));
	let x = (p.x - f64::from(monitor.origin.x)) as f32;
	let y = (p.y - f64::from(monitor.origin.y)) as f32;

	if x < 0. || y < 0. || x > monitor.width as f32 || y > monitor.height as f32 {
		return None;
	}

	let phase = match event.r#type() {
		NSEventType::MouseMoved => Phase::Move,
		NSEventType::LeftMouseDown => Phase::Down,
		NSEventType::LeftMouseDragged => Phase::Drag,
		NSEventType::LeftMouseUp => Phase::Up,
		_ => return None,
	};

	Some((gpui::point(gpui::px(x), gpui::px(y)), phase))
}
