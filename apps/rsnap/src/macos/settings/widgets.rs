//! AppKit controls retain their native tracking, keyboard behavior, and animations.
use std::{
	cell::{Cell, RefCell},
	collections::HashMap,
};

use async_channel::Sender;
use gpui::ParentElement as _;
use gpui::{Div, Styled as _};
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, Message as _, rc::Retained};
use objc2_app_kit::{
	NSControl, NSControlSize, NSFont, NSMenuItem, NSPopUpButton, NSSegmentedControl, NSSlider,
	NSSwitch, NSView,
};
use objc2_foundation::NSSize;
use objc2_foundation::{NSObject, NSRect, NSString};

use crate::macos::settings::{
	dashboard::BODY,
	motion::{Motion, Track},
	segments::Segments,
};
use crate::macos::{localization, platform, selection};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind=MainThreadOnly]
	#[ivars=Action]
	#[name="RsnapPreferenceControlAction"]
	struct Target;
	impl Target {
		#[unsafe(method(rsnapChange:))]
		fn changed(&self, sender:&NSControl) {
			let Action {key, kind, tx} = self.ivars();
			let change = match kind {
				Value::Choice(options, _) => {
					let Some(control) = sender.downcast_ref::<NSSegmentedControl>() else { return };
					let Some(&(value, _)) = options.get(control.selectedSegment() as usize) else { return };
					Change::Choice(key, value)
				},
				Value::Language(_) => {
					let Some(control) = sender.downcast_ref::<NSPopUpButton>() else { return };
					Change::Language(control.selectedTag() as usize)
				},
				Value::Switch(_) => {
					let Some(control) = sender.downcast_ref::<NSSwitch>() else { return };
					Change::Switch(key, control.state() != 0)
				},
				Value::Number(_) => Change::Number(key,sender.doubleValue()),
			};
			let _ = tx.try_send(change);
		}
	}
);

// Keep stored values stable and resolve labels when AppKit measures the segments.
pub(super) type Choices = &'static [(&'static str, fn() -> &'static str)];

#[derive(Clone, Copy)]
pub(super) enum Value {
	Choice(Choices, usize),
	Language(usize),
	Switch(bool),
	Number(f64),
}
impl Value {
	fn control(self, mtm: MainThreadMarker) -> Retained<NSControl> {
		match self {
			Self::Choice(options, index) => {
				Segments::new(options, index, mtm).into_super().into_super()
			},
			Self::Language(_) => {
				let popup = NSPopUpButton::initWithFrame_pullsDown(
					NSPopUpButton::alloc(mtm),
					NSRect::ZERO,
					false,
				);

				// Tags keep language choices independent of the separator after the system option.
				for (index, title) in localization::languages().into_iter().enumerate() {
					popup.addItemWithTitle(&NSString::from_str(title));
					popup.lastItem().expect("language menu item").setTag(index as isize);
				}

				if let Some(menu) = popup.menu() {
					menu.insertItem_atIndex(&NSMenuItem::separatorItem(mtm), 1);
				}

				popup.into_super().into_super()
			},
			Self::Switch(_) => {
				NSSwitch::initWithFrame(NSSwitch::alloc(mtm), NSRect::ZERO).into_super()
			},
			Self::Number(_) => {
				let c = NSSlider::initWithFrame(NSSlider::alloc(mtm), NSRect::ZERO);

				c.setMinValue(0.);
				c.setMaxValue(1.);
				c.setContinuous(true);

				c.into_super()
			},
		}
	}
}

pub(super) enum Change {
	Refresh,
	Choice(&'static str, &'static str),
	Language(usize),
	Switch(&'static str, bool),
	Number(&'static str, f64),
}

pub(super) struct Widgets {
	tx: Sender<Change>,
	entries: RefCell<HashMap<&'static str, Widget>>,
}
impl Widgets {
	pub fn new(tx: Sender<Change>) -> Self {
		Self { tx, entries: RefCell::new(HashMap::new()) }
	}
	pub fn finish(&self) {
		self.entries.borrow_mut().retain(|_, w| w.used.replace(false));
	}
	pub fn clear(&self) {
		self.entries.borrow_mut().clear();
	}
	pub fn click_switch(&self, key: &str) {
		if let Some(widget) = self.entries.borrow().get(key) {
			unsafe { widget.control.performClick(None) };
		}
	}
	pub fn field(
		&self,
		key: &'static str,
		label: &str,
		value: Value,
		enabled: bool,
		motion: &Motion,
		dark: bool,
	) -> Div {
		let mtm = MainThreadMarker::new().expect("settings on main thread");
		let mut entries = self.entries.borrow_mut();
		let widget = entries.entry(key).or_insert_with(|| {
			let control = value.control(mtm);
			let target: Retained<Target> = unsafe {
				objc2::msg_send![
					super(Target::alloc(mtm).set_ivars(Action {
						key,
						kind: value,
						tx: self.tx.clone()
					})),
					init
				]
			};

			control.setControlSize(match value {
				Value::Choice(..) | Value::Language(_) => NSControlSize::Small,
				Value::Switch(_) => NSControlSize::Mini,
				Value::Number(_) => NSControlSize::Regular,
			});
			control.setFont(Some(&NSFont::systemFontOfSize(BODY.into())));

			unsafe {
				control.setTarget(Some(&target));
				control.setAction(Some(objc2::sel!(rsnapChange:)));

				let _: () =
					objc2::msg_send![&*control,setAccessibilityLabel:&*NSString::from_str(label)];
			}

			Widget { control, _target: target, used: Cell::new(true) }
		});

		widget.used.set(true);

		let control = &widget.control;

		control.setEnabled(enabled);

		let (w, h) = match value {
			Value::Choice(_, index) => {
				let c = control.downcast_ref::<Segments>().expect("segmented preference");

				if c.selectedSegment() != index as isize {
					c.setSelectedSegment(index as isize);
				}

				c.update(motion.value(key, Track::Selection, index as f32), dark, enabled)
			},
			Value::Language(index) => {
				let popup = control.downcast_ref::<NSPopUpButton>().expect("language preference");

				if popup.selectedTag() != index as isize {
					popup.selectItemWithTag(index as isize);
				}

				(156., 24.)
			},
			Value::Switch(on) => {
				let c = control.downcast_ref::<NSSwitch>().expect("switch preference");

				if (c.state() != 0) != on {
					c.setState(isize::from(on));
				}

				// Before attachment AppKit reports the regular switch size for every control size.
				let size = if c.window().is_some() {
					c.sizeThatFits(NSSize::new(36., 16.))
				} else {
					NSSize::new(36., 16.)
				};

				(size.width.ceil() as f32, size.height.ceil() as f32)
			},
			Value::Number(v) => {
				if (control.doubleValue() - v).abs() > f64::EPSILON {
					control.setDoubleValue(v);
				}

				(135., 22.)
			},
		};

		place(control.retain().into_super(), w, h, motion.page())
	}
}

struct Action {
	key: &'static str,
	kind: Value,
	tx: Sender<Change>,
}

struct Widget {
	control: Retained<NSControl>,
	_target: Retained<Target>,
	used: Cell<bool>,
}
impl Drop for Widget {
	fn drop(&mut self) {
		self.control.removeFromSuperview();
	}
}

pub(super) fn place(view: Retained<NSView>, width: f32, height: f32, alpha: f32) -> Div {
	gpui::div().w(gpui::px(width)).h(gpui::px(height)).flex_none().child(
		gpui::canvas(
			|_, _, _| (),
			move |b, _, window, _| {
				let Some(parent) = platform::native_view(window) else { return };

				if unsafe { view.superview() }.is_none() {
					parent.addSubview(&view);
				}

				let x = f64::from(f32::from(b.origin.x));
				let y = f64::from(f32::from(b.origin.y));
				let h = f64::from(f32::from(b.size.height));
				let y = if parent.isFlipped() { y } else { parent.bounds().size.height - y - h };
				let next = selection::rect(x, y, f64::from(f32::from(b.size.width)), h);

				if view.frame() != next {
					view.setFrame(next);
				}
				if (view.alphaValue() - f64::from(alpha)).abs() > 0.001 {
					view.setAlphaValue(alpha.into());
				}
			},
		)
		.size_full(),
	)
}
