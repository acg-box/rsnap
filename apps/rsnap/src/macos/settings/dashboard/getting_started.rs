use nsh_core::prelude::{self, IntoElement as _, ParentElement as _, Styled as _, View};

use crate::macos::settings::{
	Change,
	dashboard::{self, Dashboard},
};

impl Dashboard {
	pub(super) fn dismiss_guide(&self, title: &'static str) -> View {
		self.button("getting-started-dismiss", title, Change::DismissGuide)
	}

	pub(super) fn getting_started(&self) -> View {
		let primary = prelude::rgba(dashboard::accent(if self.dark { 58 } else { 35 }));
		let shortcut = self.state.chord.as_deref().map_or_else(
			|| t!("Choose New Screenshot from the Rsnap menu.").into(),
			|value| {
				let chord =
					value.split(['-', '+']).map(dashboard::key_label).collect::<Vec<_>>().join(" ");

				t!("Press {chord} to take a screenshot.").replace("{chord}", &chord)
			},
		);
		let try_screenshot = self
			.button("getting-started-try", t!("Try a screenshot"), Change::TryCapture)
			.bg(primary);
		let actions = dashboard::line()
			.gap(prelude::px(6.))
			.child(try_screenshot)
			.child(self.dismiss_guide(t!("Done")));

		self.row(
			&shortcut,
			t!("Drag to select. Press Space to copy or ⌘S to save."),
			actions.into_element(),
		)
	}
}
