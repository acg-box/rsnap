//! A fixed-size NSH preferences window. Let native field editors handle
//! key equivalents unless the user is recording a shortcut.
use std::{
	mem,
	ptr::{self, NonNull},
};

use block2::RcBlock;
use objc2::{
	DefinedClass as _, MainThreadOnly,
	rc::Retained,
	runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
	NSBackingStoreType, NSEvent, NSEventMask, NSEventType, NSScreen, NSWindow, NSWindowButton,
	NSWindowDelegate, NSWindowStyleMask, NSWindowTitleVisibility,
};
use objc2_foundation::{NSNotification, NSPoint, NSRect, NSSize, NSString};

use crate::macos::{
	host::{self, Host, Listener, Shortcut},
	settings::{Pane, Settings, dashboard::ScreenAccess},
};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[name = "RsnapSettingsWindowDelegate"]
	#[thread_kind=MainThreadOnly]
	#[ivars = Listener<Settings>]
	struct Delegate;
	unsafe impl NSObjectProtocol for Delegate {}
	unsafe impl NSWindowDelegate for Delegate {
		#[unsafe(method(windowDidBecomeKey:))]
		fn became_key(&self, _: &NSNotification) {
			let _ = self.ivars().call(|s, h| {
				s.sync_login(h, None);
				if s.state.section == Pane::General {
					s.state.message = None;
					s.state.screen_access = ScreenAccess::read();
				}
				if matches!(s.state.section, Pane::General | Pane::About) {
					h.changed();
				}
			});
		}

		#[unsafe(method(windowDidResignKey:))]
		fn resigned_key(&self, _: &NSNotification) {
			let _ = self.ivars().call(|s, h| s.cancel_recording(h));
		}

		#[unsafe(method(windowWillClose:))]
		fn will_close(&self, _: &NSNotification) {
			let _ = self.ivars().call(|s, h| {
				s.dismiss_getting_started();
				h.did_close();
			});
		}
	}
);

pub(super) struct Events {
	_delegate: Retained<Delegate>,
	monitor: Option<Retained<AnyObject>>,
}
impl Events {
	pub fn install(host: &Host<Settings>) -> Self {
		let delegate: Retained<Delegate> = unsafe {
			objc2::msg_send![
				super(Delegate::alloc(host::main_thread()).set_ivars(host.listen())),
				init
			]
		};

		host.window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));

		let listener = host.listen();
		let id = host.window.windowNumber();
		let handler = RcBlock::new(move |ptr: NonNull<NSEvent>| {
			let event = unsafe { ptr.as_ref() };

			if event.windowNumber() == id
				&& listener
					.call(|s, h| {
						if event.r#type() == NSEventType::LeftMouseDown {
							s.cancel_recording(h);

							return false;
						}

						let key = Shortcut::read(event);

						if s.state.recording || key.command() && key.key == "w" {
							s.key(&key, h);

							return true;
						}

						false
					})
					.unwrap_or(false)
			{
				return ptr::null_mut();
			}

			ptr.as_ptr()
		});
		let mask = NSEventMask::KeyDown | NSEventMask::LeftMouseDown;
		let monitor =
			unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) };

		Self { _delegate: delegate, monitor }
	}
}

impl Drop for Events {
	fn drop(&mut self) {
		if let Some(monitor) = self.monitor.take() {
			unsafe { NSEvent::removeMonitor(&monitor) };
		}
	}
}

impl Settings {
	fn cancel_recording(&mut self, h: &Host<Self>) {
		if mem::take(&mut self.state.recording) {
			self.state.message = None;

			h.changed();
		}
	}
}

pub(super) fn create() -> Retained<NSWindow> {
	let mtm = host::main_thread();
	let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(690., 430.));
	let style = NSWindowStyleMask::Titled
		| NSWindowStyleMask::Closable
		| NSWindowStyleMask::Miniaturizable
		| NSWindowStyleMask::FullSizeContentView;
	let window = unsafe {
		NSWindow::initWithContentRect_styleMask_backing_defer(
			NSWindow::alloc(mtm),
			bounds,
			style,
			NSBackingStoreType::Buffered,
			false,
		)
	};

	window.setTitle(&NSString::from_str(t!("Settings")));
	window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
	window.setTitlebarAppearsTransparent(true);
	window.setOpaque(true);
	window.setMovableByWindowBackground(true);
	window.setContentSize(bounds.size);

	// NSWindow.center() places the window above the middle of the work area.
	if let Some(screen) = NSScreen::screens(mtm).firstObject() {
		let visible = screen.visibleFrame();

		window.setFrameOrigin(NSPoint::new(
			visible.origin.x + (visible.size.width - bounds.size.width) / 2.,
			visible.origin.y + (visible.size.height - bounds.size.height) / 2.,
		));
	}

	window
}

pub(super) fn place_buttons(window: &NSWindow) {
	for (index, kind) in
		[NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton]
			.into_iter()
			.enumerate()
	{
		if let Some(button) = window.standardWindowButton(kind)
			&& let Some(parent) = unsafe { button.superview() }
		{
			let y = parent.bounds().size.height - button.frame().size.height - 13.;

			button.setFrameOrigin(NSPoint::new(13. + 23. * index as f64, y));
		}
	}
}
