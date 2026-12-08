use gpui::{Context, Div, IntoElement as _, ParentElement as _, Stateful, Styled as _};

use crate::macos::Command;
use crate::macos::settings::dashboard::{self, Settings};

impl Settings {
	pub(super) fn dismiss_guide(&self, title: &'static str, cx: &Context<Self>) -> Stateful<Div> {
		self.button(
			"getting-started-dismiss",
			title,
			|s, _, cx| {
				s.dismiss_getting_started();
				cx.notify();
			},
			cx,
		)
	}
	pub(super) fn getting_started(&self, cx: &Context<Self>) -> Div {
		let primary = gpui::rgba(dashboard::accent(if self.dark { 58 } else { 35 }));
		let shortcut = self.shortcuts.borrow().active_chord(0).map_or_else(
			|| "Choose New Screenshot from the Rsnap menu.".into(),
			|value| {
				let chord =
					value.split(['-', '+']).map(dashboard::key_label).collect::<Vec<_>>().join(" ");

				format!("Press {chord} to take a screenshot.")
			},
		);
		let try_screenshot = self
			.button(
				"getting-started-try",
				"Try a screenshot",
				|s, w, _| {
					if s.commands.try_send(Command::Capture).is_ok() {
						s.dismiss_getting_started();
						w.remove_window();
					}
				},
				cx,
			)
			.bg(primary);
		let actions = dashboard::line()
			.gap(gpui::px(6.))
			.child(try_screenshot)
			.child(self.dismiss_guide("Done", cx));

		self.group(
			"Getting Started",
			[self.row(
				&shortcut,
				"Drag to select. Press Space to copy or ⌘S to save.",
				actions.into_any_element(),
			)],
		)
	}
}
