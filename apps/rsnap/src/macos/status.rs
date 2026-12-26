//! A native status menu exposes the same items to the mouse, keyboard, and VoiceOver.
use async_channel::Sender;
use color_eyre::eyre::{self, Result};
use objc2::{
	AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained,
	runtime::NSObject,
};
use objc2_app_kit::{
	NSApplication, NSEventModifierFlags, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
};
use objc2_foundation::{NSData, NSSize, NSString};

use crate::macos::{
	Command, host,
	settings::{Pane, Shortcuts},
};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind=MainThreadOnly]
	#[name = "RsnapMenuTarget"]
	#[ivars = Sender<Command>]
	struct MenuTarget;
	impl MenuTarget {
		#[unsafe(method(rsnapMenuItem:))]
		fn select(&self, sender: &NSMenuItem) {
			if let Some((_, command)) = ITEMS.get(sender.tag() as usize) {
				let _ = self.ivars().try_send(*command);
			}
		}

		#[unsafe(method(rsnapEditShortcuts:))]
		fn edit_shortcuts(&self, _: &NSMenuItem) {
			let _ = self.ivars().try_send(Command::Settings(Some(Pane::Capture)));
		}
	}
);

type MenuEntry = (fn() -> &'static str, Command);

const ITEMS: [MenuEntry; 6] = [
	(|| t!("New Screenshot"), Command::Capture),
	(|| t!("Open Screenshots Folder"), Command::OpenFolder),
	(|| t!("Check for Updates…"), Command::Update),
	(|| t!("Settings…"), Command::Settings(None)),
	(|| t!("Getting Started…"), Command::GettingStarted),
	(|| t!("Quit"), Command::Quit),
];

pub(super) struct StatusMenu {
	item: Retained<NSStatusItem>,
	capture_error: Retained<NSMenuItem>,
	shortcut_error: Retained<NSMenuItem>,
	_target: Retained<MenuTarget>,
	entries: Vec<Retained<NSMenuItem>>,
}
impl StatusMenu {
	pub fn new(tx: Sender<Command>, updates: bool, bindings: &Shortcuts) -> Result<Self> {
		let mtm = MainThreadMarker::new().expect("status menu on main thread");
		let target: Retained<MenuTarget> =
			unsafe { objc2::msg_send![super(MenuTarget::alloc(mtm).set_ivars(tx)), init] };
		let item = NSStatusBar::systemStatusBar().statusItemWithLength(-2.);
		let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Rsnap"));

		menu.setAutoenablesItems(false);

		let mut entries = Vec::with_capacity(ITEMS.len());

		for (i, (title, command)) in ITEMS.iter().enumerate() {
			if matches!(command, Command::OpenFolder | Command::Settings(_) | Command::Quit) {
				menu.addItem(&NSMenuItem::separatorItem(mtm));
			}

			let key = match command {
				Command::Settings(_) => ",",
				Command::Quit => "q",
				_ => "",
			};
			let entry = unsafe {
				NSMenuItem::initWithTitle_action_keyEquivalent(
					NSMenuItem::alloc(mtm),
					&NSString::from_str(title()),
					Some(objc2::sel!(rsnapMenuItem:)),
					&NSString::from_str(key),
				)
			};

			entry.setTag(i as isize);
			entry.setEnabled(!matches!(command, Command::Update) || updates);
			unsafe {
				entry.setTarget(Some(&target));
			}
			menu.addItem(&entry);
			entries.push(entry);
		}

		let capture_error = NSMenuItem::new(mtm);

		capture_error.setEnabled(false);
		capture_error.setHidden(true);
		menu.insertItem_atIndex(&capture_error, 0);

		let shortcut_error = unsafe {
			let entry = NSMenuItem::initWithTitle_action_keyEquivalent(
				NSMenuItem::alloc(mtm),
				&NSString::from_str(t!("Fix Unavailable Shortcut…")),
				Some(objc2::sel!(rsnapEditShortcuts:)),
				&NSString::from_str(""),
			);

			entry.setTarget(Some(&target));

			entry
		};

		menu.insertItem_atIndex(&shortcut_error, 1);

		let data = NSData::with_bytes(include_bytes!(
			"../../assets/tray-icon/generated/tray-icon-template.png"
		));
		let icon = NSImage::initWithData(NSImage::alloc(), &data)
			.ok_or_else(|| eyre::eyre!("Invalid status icon"))?;

		icon.setTemplate(true);
		icon.setSize(NSSize::new(18., 18.));

		if let Some(button) = item.button(mtm) {
			button.setImage(Some(&icon));
			button.setTitle(&NSString::from_str(""));
		}

		item.setMenu(Some(&menu));

		let status = Self { item, capture_error, shortcut_error, _target: target, entries };

		status.refresh(bindings);

		Ok(status)
	}

	pub fn update_language(&self) {
		for (entry, (title, _)) in self.entries.iter().zip(ITEMS) {
			entry.setTitle(&NSString::from_str(title()));
		}

		self.shortcut_error.setTitle(&NSString::from_str(t!("Fix Unavailable Shortcut…")));
		self.show_capture_error(None);

		install_app_menus();
	}

	pub fn show_capture_error(&self, message: Option<&str>) {
		let title = NSString::from_str(message.unwrap_or("Rsnap"));

		self.capture_error.setTitle(&title);
		self.capture_error.setHidden(message.is_none());
		self.update_indicator();
	}

	fn update_indicator(&self) {
		let warning =
			[&self.capture_error, &self.shortcut_error].into_iter().find(|item| !item.isHidden());

		if let Some(button) =
			self.item.button(MainThreadMarker::new().expect("status menu on main thread"))
		{
			let title = warning.map_or_else(|| NSString::from_str("Rsnap"), |item| item.title());

			button.setToolTip(Some(&title));
			button.setTitle(&NSString::from_str(if warning.is_some() { "!" } else { "" }));
		}
	}

	pub fn refresh(&self, bindings: &Shortcuts) {
		let chord = bindings.active_chord();

		for (item, (_, command)) in self.entries.iter().zip(ITEMS) {
			if !matches!(command, Command::Capture) {
				continue;
			}

			let Some(value) = &chord else {
				item.setKeyEquivalent(&NSString::from_str(""));
				item.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());

				continue;
			};
			let mut modifiers = NSEventModifierFlags::empty();
			let mut equivalent = String::new();

			for part in value.split(['-', '+']) {
				match part.to_ascii_lowercase().as_str() {
					"control" | "ctrl" => modifiers |= NSEventModifierFlags::Control,
					"option" | "alt" => modifiers |= NSEventModifierFlags::Option,
					"shift" => modifiers |= NSEventModifierFlags::Shift,
					"command" | "cmd" => modifiers |= NSEventModifierFlags::Command,
					other => equivalent = other.to_owned(),
				}
			}

			item.setKeyEquivalent(&NSString::from_str(&equivalent));
			item.setKeyEquivalentModifierMask(modifiers);
		}

		self.shortcut_error.setHidden(chord.is_some());
		self.update_indicator();
	}
}

impl Drop for StatusMenu {
	fn drop(&mut self) {
		NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
	}
}

/// Native text controls validate their own commands through the responder chain.
pub(super) fn install_app_menus() {
	let mtm = host::main_thread();
	let menus = NSMenu::new(mtm);
	let submenu = |name: &str| {
		let item = NSMenuItem::new(mtm);
		let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(name));

		item.setSubmenu(Some(&menu));
		menus.addItem(&item);

		menu
	};
	let item = |title: &str, key: &str, action| unsafe {
		NSMenuItem::initWithTitle_action_keyEquivalent(
			NSMenuItem::alloc(mtm),
			&NSString::from_str(title),
			Some(action),
			&NSString::from_str(key),
		)
	};

	submenu("Rsnap").addItem(&item(t!("Quit Rsnap"), "q", objc2::sel!(terminate:)));

	let edit = submenu(t!("Edit"));

	edit.addItem(&item(t!("Undo"), "z", objc2::sel!(undo:)));

	let redo = item(t!("Redo"), "z", objc2::sel!(redo:));

	redo.setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
	edit.addItem(&redo);
	edit.addItem(&NSMenuItem::separatorItem(mtm));
	edit.addItem(&item(t!("Cut"), "x", objc2::sel!(cut:)));
	edit.addItem(&item(t!("Copy"), "c", objc2::sel!(copy:)));
	edit.addItem(&item(t!("Paste"), "v", objc2::sel!(paste:)));
	edit.addItem(&item(t!("Select All"), "a", objc2::sel!(selectAll:)));

	NSApplication::sharedApplication(mtm).setMainMenu(Some(&menus));
}
