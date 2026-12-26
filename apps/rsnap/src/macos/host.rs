//! Main-thread ownership for AppKit windows that embed NSH surfaces.
use std::{
	cell::{Cell, OnceCell, RefCell},
	future::Future,
	rc::{Rc, Weak},
};

use async_channel::Sender;
use async_task::{Runnable, Task};
use dispatch2::DispatchQueue;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
	NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication,
	NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSView, NSWindow,
};
use objc2_foundation::NSArray;

use crate::macos::Command;

pub(super) trait Content: Sized + 'static {
	fn sync(&mut self, host: &Host<Self>);
}

/// The owner drops the model, including stream subscriptions and UI tasks,
/// when the window closes. Async work holds only a weak reference to it.
pub(super) struct Host<T> {
	pub window: Retained<NSWindow>,
	pub view: Retained<NSView>,
	state: RefCell<Option<T>>,
	dirty: Cell<bool>,
	closed: Cell<bool>,
	on_close: OnceCell<Sender<Command>>,
	owner: Weak<Self>,
}
impl<T> Host<T>
where
	T: Content,
{
	pub fn new(
		window: Retained<NSWindow>,
		view: Retained<NSView>,
		init: impl FnOnce(&Self) -> T,
	) -> Rc<Self> {
		// The host and AppKit share the window until the last in-flight call returns.
		unsafe { window.setReleasedWhenClosed(false) };

		let host = Rc::new_cyclic(|owner| Self {
			window,
			view,
			state: Default::default(),
			dirty: Cell::new(false),
			closed: Cell::new(false),
			on_close: OnceCell::new(),
			owner: owner.clone(),
		});

		host.state.replace(Some(init(&host)));

		host
	}

	pub fn listen(&self) -> Listener<T> {
		Listener(self.owner.clone())
	}

	pub fn call<R>(&self, f: impl FnOnce(&mut T, &Self) -> R) -> Result<R, &'static str> {
		let mut model = self.state.try_borrow_mut().map_err(|_| "Window is updating")?;
		let state = model.as_mut().ok_or("Window was closed")?;
		let result = f(state, self);

		if self.closed.get() {
			model.take();

			// Drop the app's strong reference after the current AppKit callback.
			// Even an empty host holds the panel and its captured layer contents.
			if let Some(tx) = self.on_close.get() {
				let _ = tx.try_send(Command::WindowClosed);
			}
		} else if self.dirty.take() {
			state.sync(self);
		}

		Ok(result)
	}

	pub fn run(&self, job: impl AsyncFnOnce(Listener<T>) + 'static) -> Task<()> {
		let listener = self.listen();

		on_main(async move { job(listener).await })
	}

	pub fn changed(&self) {
		self.dirty.set(true);
	}

	pub fn notify_on_close(&self, tx: &Sender<Command>) {
		let _ = self.on_close.set(tx.clone());
	}

	pub fn is_closed(&self) -> bool {
		self.closed.get()
	}

	pub fn did_close(&self) {
		self.closed.set(true);
	}

	pub fn close(&self) {
		if !self.closed.replace(true) {
			self.window.close();
		}
	}
}

impl<T> Drop for Host<T> {
	fn drop(&mut self) {
		if !self.closed.get() {
			self.window.orderOut(None);
		}
	}
}

pub(super) struct Listener<T>(Weak<Host<T>>);
impl<T> Listener<T>
where
	T: Content,
{
	pub fn call<R>(&self, f: impl FnOnce(&mut T, &Host<T>) -> R) -> Result<R, &'static str> {
		self.0.upgrade().ok_or("Window was released")?.call(f)
	}
}

impl<T> Clone for Listener<T> {
	fn clone(&self) -> Self {
		Self(self.0.clone())
	}
}

pub(super) struct Shortcut {
	pub key: String,
	pub flags: NSEventModifierFlags,
	pub repeated: bool,
}
impl Shortcut {
	pub fn read(event: &NSEvent) -> Self {
		let key = match event.keyCode() {
			36 | 76 => "enter".to_owned(),
			48 => "tab".to_owned(),
			49 => "space".to_owned(),
			51 => "backspace".to_owned(),
			53 => "escape".to_owned(),
			123 => "left".to_owned(),
			124 => "right".to_owned(),
			125 => "down".to_owned(),
			126 => "up".to_owned(),
			_ => event
				.charactersIgnoringModifiers()
				.map(|key| key.to_string().to_lowercase())
				.unwrap_or_default(),
		};

		Self { key, flags: event.modifierFlags(), repeated: event.isARepeat() }
	}

	pub fn modified(&self) -> bool {
		self.flags.intersects(
			NSEventModifierFlags::Command
				| NSEventModifierFlags::Shift
				| NSEventModifierFlags::Control
				| NSEventModifierFlags::Option
				| NSEventModifierFlags::Function,
		)
	}

	pub fn command(&self) -> bool {
		self.flags.contains(NSEventModifierFlags::Command)
	}
}

pub(super) fn main_thread() -> MainThreadMarker {
	MainThreadMarker::new().expect("AppKit runs on the main thread")
}

pub(super) fn application() -> Retained<NSApplication> {
	let app = NSApplication::sharedApplication(main_thread());

	app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

	app
}

/// Poll non-Send AppKit work only on the main dispatch queue. A task can be
/// woken by an engine, capture, or worker thread.
pub(super) fn on_main<T>(future: impl Future<Output = T> + 'static) -> Task<T>
where
	T: 'static,
{
	let _ = main_thread();
	let (runnable, task) = async_task::spawn_local(future, |runnable: Runnable| {
		DispatchQueue::main().exec_async(move || {
			runnable.run();
		});
	});

	runnable.schedule();

	task
}

#[cfg(any(debug_assertions, feature = "hud-bench"))]
pub(super) fn run_probe(
	future: impl Future<Output = color_eyre::Result<()>> + 'static,
) -> color_eyre::Result<()> {
	let app = application();

	app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);

	on_main(async move {
		if let Err(error) = future.await {
			eprintln!("{error:#}");

			std::process::exit(1);
		}

		std::process::exit(0);
	})
	.detach();

	app.run();

	Err(color_eyre::eyre::eyre!("Application exited before the check completed"))
}

pub(super) fn dark(view: &NSView) -> bool {
	let appearance = view.effectiveAppearance();

	unsafe {
		appearance
			.bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[
				NSAppearanceNameAqua,
				NSAppearanceNameDarkAqua,
			]))
			.is_some_and(|name| *name == *NSAppearanceNameDarkAqua)
	}
}
