//! NSH lays out native controls and drives the segmented selection on its display link.
use std::{cell::Cell, rc::Rc};

use nsh_core::{
	element,
	prelude::{
		self, Element as _, Interactive as _, NativeEvent, ParentElement as _, Styled as _, View,
		view,
	},
};
use nsh_platform_macos::{AppView, ComponentContext, FocusDirection, NativeComponent};
use objc2::{DefinedClass as _, MainThreadMarker, MainThreadOnly, rc::Retained};
use objc2_app_kit::{
	NSAutoresizingMaskOptions, NSControl, NSControlSize, NSFont, NSMenuItem, NSPopUpButton,
	NSSegmentedControl, NSSlider, NSSwitch, NSView,
};
use objc2_foundation::{NSObject, NSRect, NSString};
use serde::{Deserialize, Serialize};

use crate::macos::{
	host, localization,
	settings::{
		Change,
		dashboard::{BODY, CONTROL_HEIGHT, Dashboard},
		segments::{Label, Segments},
	},
};

objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[thread_kind=MainThreadOnly]
	#[ivars = ComponentContext]
	#[name = "RsnapPreferenceControlAction"]
	struct Target;
	impl Target {
		#[unsafe(method(rsnapChange:))]
		fn changed(&self, sender: &NSControl) {
			let value = if let Some(c) = sender.downcast_ref::<NSSegmentedControl>() {
				serde_json::json!(c.selectedSegment())
			} else if let Some(c) = sender.downcast_ref::<NSPopUpButton>() {
				serde_json::json!(c.selectedTag())
			} else if let Some(c) = sender.downcast_ref::<NSSwitch>() {
				serde_json::json!(c.state() != 0)
			} else {
				serde_json::json!(sender.doubleValue())
			};
			self.ivars().emit("change", value);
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

#[derive(Deserialize, Serialize)]
enum Kind {
	Choice(Vec<Label>, usize),
	Language(usize),
	Switch(bool),
	Number(f64),
}
impl Kind {
	fn size(&self, column: f64) -> (f32, f32) {
		match self {
			Self::Choice(labels, _) =>
				(labels.iter().map(Label::segment_width).sum::<f64>() as f32, CONTROL_HEIGHT),
			Self::Language(_) => (column as f32, 24.),
			Self::Number(_) => (column as f32 - 49., CONTROL_HEIGHT),
			Self::Switch(_) => (36., 16.),
		}
	}

	fn control(&self, mtm: MainThreadMarker) -> Retained<NSControl> {
		match self {
			Self::Choice(options, index) =>
				Segments::new(options, *index, mtm).into_super().into_super(),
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
			Self::Switch(_) =>
				NSSwitch::initWithFrame(NSSwitch::alloc(mtm), NSRect::ZERO).into_super(),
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

#[derive(Deserialize, Serialize)]
struct Spec {
	title: String,
	enabled: bool,
	dark: bool,
	kind: Kind,
}

struct Widget {
	container: Retained<NSView>,
	target: Retained<Target>,
	control: Option<Retained<NSControl>>,
	dark: bool,
	position: Cell<Option<f32>>,
}
impl Widget {
	fn create(&self, spec: &Spec) -> Retained<NSControl> {
		let control = spec.kind.control(host::main_thread());

		control.setControlSize(match spec.kind {
			Kind::Choice(..) | Kind::Language(_) => NSControlSize::Small,
			Kind::Switch(_) => NSControlSize::Mini,
			Kind::Number(_) => NSControlSize::Regular,
		});
		control.setFont(Some(&NSFont::systemFontOfSize(BODY.into())));

		unsafe {
			control.setTarget(Some(&self.target));
			control.setAction(Some(objc2::sel!(rsnapChange:)));

			let _: () = objc2::msg_send![&*control, setAccessibilityLabel: &*NSString::from_str(&spec.title)];
		}

		control.setFrame(self.container.bounds());
		control.setAutoresizingMask(
			NSAutoresizingMaskOptions::ViewWidthSizable
				| NSAutoresizingMaskOptions::ViewHeightSizable,
		);
		self.container.addSubview(&control);

		control
	}

	fn apply(&mut self, spec: Spec) {
		if self.control.is_none() {
			self.control = Some(self.create(&spec));
		}

		let Some(control) = self.control.as_ref() else {
			return;
		};

		self.dark = spec.dark;

		control.setEnabled(spec.enabled);

		match spec.kind {
			Kind::Choice(_, index) =>
				if let Some(c) = control.downcast_ref::<Segments>() {
					if c.selectedSegment() != index as isize {
						c.setSelectedSegment(index as isize);
					}

					c.update(self.position.get().unwrap_or(index as f32), spec.dark, spec.enabled);
				},
			Kind::Language(index) => {
				if let Some(c) = control.downcast_ref::<NSPopUpButton>()
					&& c.selectedTag() != index as isize
				{
					c.selectItemWithTag(index as isize);
				}
			},
			Kind::Switch(on) => {
				if let Some(c) = control.downcast_ref::<NSSwitch>()
					&& (c.state() != 0) != on
				{
					c.setState(isize::from(on));
				}
			},
			Kind::Number(level) =>
				if (control.doubleValue() - level).abs() > f64::EPSILON {
					control.setDoubleValue(level);
				},
		}
	}
}

impl NativeComponent for Widget {
	fn view(&self) -> Retained<NSView> {
		self.container.clone()
	}

	fn set_prop(&mut self, name: &str, value: Option<&serde_json::Value>) {
		if name == "spec"
			&& let Some(value) = value
			&& let Ok(spec) = serde_json::from_value(value.clone())
		{
			self.apply(spec);
		}
	}

	fn set_animated_number(&mut self, name: &str, value: f64) {
		if name != "position" {
			return;
		}

		self.position.set(Some(value as f32));

		if let Some(segments) = self.control.as_ref().and_then(|c| c.downcast_ref::<Segments>()) {
			segments.update(value as f32, self.dark, segments.isEnabled());
		}
	}

	fn focus(&mut self, _: FocusDirection) -> bool {
		self.control
			.as_ref()
			.is_some_and(|c| c.window().is_some_and(|w| w.makeFirstResponder(Some(c))))
	}
}

impl Dashboard {
	pub(super) fn field(
		&self,
		key: &'static str,
		title: &str,
		value: Value,
		enabled: bool,
	) -> View {
		let kind = match value {
			Value::Choice(options, index) =>
				Kind::Choice(Label::in_column(options, self.column), index),
			Value::Language(index) => Kind::Language(index),
			Value::Switch(on) => Kind::Switch(on),
			Value::Number(level) => Kind::Number(level),
		};
		let (width, height) = kind.size(self.column);
		let tx = self.actions.clone();
		let spec = Spec { title: title.to_owned(), enabled, dark: self.dark, kind };
		let control = element::native("RsnapControl")
			.key(format!("{key}-{}", localization::selected()))
			.w(prelude::px(width))
			.h(prelude::px(height))
			.focusable(enabled)
			.prop("spec", serde_json::json!(spec))
			.on_native_event(move |event: &NativeEvent| {
				let data = &event.data;
				let change = match value {
					Value::Choice(options, _) => data
						.as_u64()
						.and_then(|index| options.get(index as usize))
						.map(|(option, _)| Change::Choice(key, option)),
					Value::Language(_) =>
						data.as_u64().map(|index| Change::Language(index as usize)),
					Value::Switch(_) => data.as_bool().map(|on| Change::Switch(key, on)),
					Value::Number(_) => data.as_f64().map(|level| Change::Number(key, level)),
				};

				if let Some(change) = change {
					let _ = tx.try_send(change);
				}
			})
			.flex_none();
		let control = if let Value::Choice(_, index) = value {
			control.bind_animated_prop("position", &self.motion.selection(key, index as f32))
		} else {
			control
		};

		view().flex_none().items_end().child(control)
	}
}

pub(super) fn register(app: &AppView) {
	app.register_component(
		"RsnapControl",
		Rc::new(|context| {
			let mtm = host::main_thread();
			let container = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
			let target =
				unsafe { objc2::msg_send![super(Target::alloc(mtm).set_ivars(context)), init] };

			Box::new(Widget {
				container,
				target,
				control: None,
				dark: false,
				position: Cell::new(None),
			})
		}),
	);
}

#[cfg(test)]
mod tests {
	use crate::macos::settings::widgets::{CONTROL_HEIGHT, Choices, Kind, Label};

	#[test]
	fn aligned_columns_preserve_the_minimum_hit_area_of_each_translation() {
		const PAIR: Choices = &[("a", || "A"), ("b", || "A much longer translation")];
		const SHORT: Choices = &[("a", || "A"), ("b", || "B")];

		let width = Label::paired_width(PAIR, 144.);
		let wide = Label::in_column(PAIR, width);
		let short = Label::in_column(SHORT, width);
		let compact = Label::in_column(PAIR, 100.);
		let natural = Label::measure(PAIR);

		for i in 0..PAIR.len() {
			assert_eq!(wide[i].segment_width(), width / 2.);
			assert_eq!(short[i].segment_width(), wide[i].segment_width());
			assert_eq!(compact[i].segment_width(), natural[i].segment_width());
		}
	}

	#[test]
	fn choice_reserves_all_localized_segments_before_appkit_mounts() {
		const OPTIONS: Choices = &[("short", || "X"), ("long", || "Liquid Glass")];

		let first = Kind::Choice(Label::measure(&OPTIONS[..1]), 0);
		let second = Kind::Choice(Label::measure(&OPTIONS[1..]), 0);
		let both = Kind::Choice(Label::measure(OPTIONS), 1);

		assert_eq!(first.size(0.), (34., CONTROL_HEIGHT));
		assert!(second.size(0.).0 > first.size(0.).0);
		assert_eq!(both.size(0.), (first.size(0.).0 + second.size(0.).0, CONTROL_HEIGHT));
	}
}
