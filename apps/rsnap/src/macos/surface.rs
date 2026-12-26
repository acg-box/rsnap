//! NSH owns each control tree. AppKit sends immutable state and receives
//! ordered actions. Captured pixels never cross the engine queue.
use std::{rc::Rc, sync::Arc};

use async_channel::Sender;
use nsh_core::{
	element::{AnyValue, Children, PropError, PropSpec, Props, Slot, TsTypes},
	prelude::{self, AnyElement, Component, IntoElement, NoEvent, Scope, Signal},
};
use nsh_platform_macos::{App, AppOptions, AppView, Root};
use objc2::rc::Retained;
use objc2_app_kit::NSView;

use crate::macos::host;

pub(super) struct Surface<M> {
	pub app: Rc<AppView>,
	updates: Sender<M>,
}
impl<M> Surface<M>
where
	M: Clone + PartialEq + Send + Sync + 'static,
{
	pub fn new(
		size: (i32, i32),
		transparent: bool,
		initial: M,
		register: impl FnOnce(&AppView),
		render: impl Fn(Signal<M>) -> AnyElement + Send + Sync + 'static,
	) -> Self {
		let app = AppView::new(
			host::main_thread(),
			AppOptions { size, transparent, app_id: "box.acg.rsnap".into(), ..Default::default() },
		);

		register(&app);

		let (updates, states) = async_channel::bounded(1);
		let make = Arc::new(move || {
			let states = states.clone();
			let state = prelude::signal(states.try_recv().unwrap_or_else(|_| initial.clone()));

			drop(prelude::spawn(async move {
				while let Ok(latest) = states.recv().await {
					state.set(latest);
				}
			}));

			render(state)
		});

		app.load(App::Rust(Root::new::<Interface>(move || Bindings(make.clone()))));

		Self { app, updates }
	}

	pub fn view(&self) -> Retained<NSView> {
		self.app.view()
	}

	pub fn publish(&self, model: M) {
		// Intermediate layout requests can be replaced. Input never uses this queue.
		let _ = self.updates.force_send(model);
	}
}

struct Interface;
impl Component for Interface {
	type Event = NoEvent;
	type Props = Bindings;

	fn view(props: Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
		(props.0)()
	}
}

// A Rust-only root has no script properties. Its factory constructs the
// signals and event handlers under this instance's NSH owner.
#[derive(Clone)]
struct Bindings(Arc<dyn Fn() -> AnyElement + Send + Sync>);
impl PartialEq for Bindings {
	fn eq(&self, other: &Self) -> bool {
		Arc::ptr_eq(&self.0, &other.0)
	}
}
impl Props for Bindings {
	fn initial() -> Self {
		Self(Arc::new(|| prelude::view().into_element()))
	}

	fn spec(_: &mut TsTypes) -> Vec<PropSpec> {
		Vec::new()
	}

	fn set(&mut self, name: &str, value: Option<AnyValue>) -> Result<bool, PropError> {
		().set(name, value)
	}

	fn set_slot(&mut self, _: &str, _: Option<Slot>) -> bool {
		false
	}

	fn set_children(&mut self, _: Children) -> bool {
		false
	}
}
