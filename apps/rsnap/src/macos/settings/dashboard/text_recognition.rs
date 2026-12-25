use std::cell::Cell;

use async_channel::Sender;
use nsh_core::prelude::{
	self, FontWeight, IntoElement as _, ParentElement as _, Styled as _, View,
};

use crate::macos::{
	Command, host, material,
	ocr::{paddle, paddle::PREFERENCE},
	settings::{
		Change,
		dashboard::{self, BODY, CAPTION, Dashboard},
	},
};

thread_local! {static OPERATION:Cell<Operation>= const { Cell::new(Operation::Idle) };}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::macos::settings) enum Action {
	Install,
	Remove,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::macos::settings) enum Operation {
	#[default]
	Idle,
	Working(Action),
	Failed(Action),
}

impl Dashboard {
	pub(super) fn text_recognition(&self) -> View {
		let installed = paddle::installed();
		let operation = self.state.operation;
		let working = matches!(operation, Operation::Working(_));
		let engine = if installed {
			let selected = if material::flag(PREFERENCE, false) { "paddle" } else { "vision" };

			self.choice_control(
				PREFERENCE,
				t!("OCR engine"),
				&[("vision", || "Apple Vision"), ("paddle", || "PaddleOCR")],
				selected,
				!working,
			)
		} else {
			dashboard::text("Apple Vision", BODY, FontWeight::NORMAL)
				.text_color(self.dim())
				.into_element()
		};
		let note = match operation {
			Operation::Failed(Action::Install) => t!("Could not install the models. Try again."),
			Operation::Failed(Action::Remove) => t!("Could not remove the models. Try again."),
			_ if installed => t!("Chinese, English, Japanese and more. Runs on this Mac."),
			_ => t!("Chinese, English, Japanese and more. 31 MB download."),
		};
		let control = match operation {
			Operation::Working(action) => {
				let title = match action {
					Action::Install => t!("Downloading…"),
					Action::Remove => t!("Removing…"),
				};

				dashboard::text(title, CAPTION, FontWeight::NORMAL)
					.text_color(self.dim())
					.into_element()
			},
			_ => {
				let retry_remove = matches!(operation, Operation::Failed(Action::Remove));
				let mut controls = dashboard::line().gap(prelude::px(6.));

				if installed || retry_remove || paddle::has_local_files() {
					controls = controls.child(self.button(
						"remove-paddleocr",
						t!("Remove models"),
						Change::Models(Action::Remove),
					));
				}
				if !installed && !retry_remove {
					controls = controls.child(self.button(
						"install-paddleocr",
						t!("Install and use"),
						Change::Models(Action::Install),
					));
				}

				controls.into_element()
			},
		};

		self.group(
			t!("Text recognition"),
			[self.row(t!("Engine"), "", engine), self.row("PaddleOCR", note, control)],
		)
	}
}

pub(in crate::macos::settings) fn operation() -> Operation {
	OPERATION.get()
}

pub(in crate::macos::settings) fn change(action: Action, commands: Sender<Command>) {
	if matches!(operation(), Operation::Working(_)) {
		return;
	}

	OPERATION.set(Operation::Working(action));

	// The download belongs to the app and may finish after Settings reopens.
	host::on_main(async move {
		let result = smol::unblock(move || match action {
			Action::Install => paddle::install(),
			Action::Remove => paddle::uninstall(),
		})
		.await;

		OPERATION.set(match result {
			Ok(()) => {
				dashboard::bool_pref(PREFERENCE, matches!(action, Action::Install));

				Operation::Idle
			},
			Err(error) => {
				tracing::warn!(%error, "Could not change PaddleOCR models");

				Operation::Failed(action)
			},
		});

		let _ = commands.try_send(Command::ModelsChanged);
	})
	.detach();
}
