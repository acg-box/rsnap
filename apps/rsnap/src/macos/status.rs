//! A native status menu exposes the same items to the mouse, keyboard, and VoiceOver.
use async_channel::Sender;
use color_eyre::eyre;
use color_eyre::eyre::Result;
use gpui::{App, KeyBinding, Menu, MenuItem, OsAction};
use objc2::{
	AnyThread as _, DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained,
	runtime::NSObject,
};
use objc2_app_kit::{NSEventModifierFlags, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
use objc2_foundation::{NSData, NSSize, NSString};

use crate::macos::Command;
use crate::macos::settings::{Pane, Shortcuts};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind=MainThreadOnly]
	#[name="RsnapMenuTarget"]
	#[ivars=Sender<Command>]
	struct MenuTarget;
	impl MenuTarget{
		#[unsafe(method(rsnapMenuItem:))]
		fn select(&self,sender:&NSMenuItem){
			if let Some((_,command))=ITEMS.get(sender.tag() as usize){let _=self.ivars().try_send(*command);}
		}
		#[unsafe(method(rsnapEditShortcuts:))]
		fn edit_shortcuts(&self, _: &NSMenuItem) {
			let _ = self.ivars().try_send(Command::Settings(Some(Pane::Capture)));
		}
	}
);

gpui::actions!(rsnap_menu, [Quit, Undo, Redo, Cut, Copy, Paste, SelectAll]);

const ITEMS: [(&str, Command); 7] = [
	("New Screenshot", Command::Capture),
	("Quick Screenshot", Command::Quick),
	("Open Screenshots Folder", Command::OpenFolder),
	("Check for Updates…", Command::Update),
	("Settings…", Command::Settings(None)),
	("Getting Started…", Command::GettingStarted),
	("Quit", Command::Quit),
];

pub(super) struct StatusMenu {
	item: Retained<NSStatusItem>,
	capture_error: Retained<NSMenuItem>,
	shortcut_error: Retained<NSMenuItem>,
	_target: Retained<MenuTarget>,
	shortcuts: Vec<Retained<NSMenuItem>>,
}
impl StatusMenu {
	pub fn new(tx: Sender<Command>, updates: bool, bindings: &Shortcuts) -> Result<Self> {
		let mtm = MainThreadMarker::new().expect("status menu on main thread");
		let target: Retained<MenuTarget> =
			unsafe { objc2::msg_send![super(MenuTarget::alloc(mtm).set_ivars(tx)), init] };
		let item = NSStatusBar::systemStatusBar().statusItemWithLength(-2.);
		let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Rsnap"));

		menu.setAutoenablesItems(false);

		let mut shortcuts = Vec::new();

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
					&NSString::from_str(title),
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

			if matches!(command, Command::Capture | Command::Quick) {
				shortcuts.push(entry);
			}
		}

		let capture_error = NSMenuItem::new(mtm);

		capture_error.setEnabled(false);
		capture_error.setHidden(true);
		menu.insertItem_atIndex(&capture_error, 0);

		let shortcut_error = unsafe {
			let entry = NSMenuItem::initWithTitle_action_keyEquivalent(
				NSMenuItem::alloc(mtm),
				&NSString::from_str("Fix Unavailable Shortcuts…"),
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

		let status = Self { item, capture_error, shortcut_error, _target: target, shortcuts };

		status.refresh(bindings);

		Ok(status)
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
		let mut unavailable = false;

		for (index, item) in self.shortcuts.iter().enumerate() {
			let Some(value) = bindings.active_chord(index) else {
				unavailable = true;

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

		self.shortcut_error.setHidden(!unavailable);
		self.update_indicator();
	}
}

impl Drop for StatusMenu {
	fn drop(&mut self) {
		NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
	}
}

/// Keep AppKit's responder chain for native text fields and GPUI's action tags
/// for menu validation when no text field is editing.
pub(super) fn install_app_menus(cx: &mut App) {
	cx.on_action(|_: &Quit, cx| cx.quit());

	let settings = Some("Settings");

	cx.bind_keys([
		KeyBinding::new("cmd-q", Quit, None),
		KeyBinding::new("cmd-z", Undo, settings),
		KeyBinding::new("cmd-shift-z", Redo, settings),
		KeyBinding::new("cmd-x", Cut, settings),
		KeyBinding::new("cmd-c", Copy, settings),
		KeyBinding::new("cmd-v", Paste, settings),
		KeyBinding::new("cmd-a", SelectAll, settings),
	]);
	cx.set_menus(vec![
		Menu {
			name: "Rsnap".into(),
			items: vec![MenuItem::action("Quit Rsnap", Quit)],
			disabled: false,
		},
		Menu {
			name: "Edit".into(),
			disabled: false,
			items: vec![
				MenuItem::os_action("Undo", Undo, OsAction::Undo),
				MenuItem::os_action("Redo", Redo, OsAction::Redo),
				MenuItem::separator(),
				MenuItem::os_action("Cut", Cut, OsAction::Cut),
				MenuItem::os_action("Copy", Copy, OsAction::Copy),
				MenuItem::os_action("Paste", Paste, OsAction::Paste),
				MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
			],
		},
	]);
}
