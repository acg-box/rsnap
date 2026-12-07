use gpui::{Context, Div, IntoElement as _, ParentElement as _, Styled as _};

use crate::macos::settings::dashboard::{self, ScreenAccess, Settings};
use crate::macos::{Command, platform};

impl Settings {
	pub(super) fn getting_started(&self, cx: &Context<Self>) -> Div {
		let allowed = self.screen_access == ScreenAccess::Allowed;
		let primary = gpui::rgba(dashboard::accent(if self.dark { 58 } else { 35 }));
		let dismiss = self.button(
			"getting-started-dismiss",
			if allowed { "Done" } else { "Later" },
			|s, _, cx| {
				s.dismiss_getting_started();
				cx.notify();
			},
			cx,
		);

		if !allowed {
			let actions = dashboard::line()
				.gap(gpui::px(6.))
				.child(self.request_screen_access(cx).bg(primary))
				.child(dismiss);

			return self.group(
				"Getting Started",
				[self.row(
					"Allow screen recording",
					"Rsnap needs permission to capture your screen.",
					actions.into_any_element(),
				)],
			);
		}

		let shortcut = self.shortcuts.borrow().active_chord(0).map_or_else(
			|| "Choose New Screenshot from the Rsnap menu.".into(),
			|value| {
				let chord =
					value.split(['-', '+']).map(dashboard::key_label).collect::<Vec<_>>().join(" ");

				format!("Press {chord} to take a screenshot.")
			},
		);
		let destination = platform::output_directory()
			.ok()
			.and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()));
		let directions = destination.map_or_else(
			|| "Drag to select. Press Space to copy or ⌘S to save.".into(),
			|folder| format!("Drag to select. Press Space to copy or ⌘S to save to {folder}."),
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
		let actions = dashboard::line().gap(gpui::px(6.)).child(try_screenshot).child(dismiss);
		let ocr = self.button(
			"getting-started-ocr",
			"View options",
			|s, _, cx| {
				s.general_scroll.scroll_to_bottom();
				cx.notify();
			},
			cx,
		);

		self.group(
			"Getting Started",
			[
				self.row(&shortcut, &directions, actions.into_any_element()),
				self.row(
					"PaddleOCR",
					"Optional OCR for Japanese, Chinese, and more.",
					ocr.into_any_element(),
				),
			],
		)
	}
}
