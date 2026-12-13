use gpui::{Context, Div, FontWeight, Global, IntoElement as _, ParentElement as _, Styled as _};

use crate::macos::ocr::paddle::PREFERENCE;
use crate::macos::settings::dashboard::{self, BODY, CAPTION, Settings};
use crate::macos::{material, ocr::paddle};

#[derive(Clone, Copy)]
enum Action {
	Install,
	Remove,
}

#[derive(Clone, Copy, Default)]
enum Operation {
	#[default]
	Idle,
	Working(Action),
	Failed(Action),
}
impl Global for Operation {}

impl Settings {
	pub(super) fn text_recognition(&self, cx: &Context<Self>) -> Div {
		let installed = paddle::installed();
		let operation = cx.try_global::<Operation>().copied().unwrap_or_default();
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
				.into_any_element()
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
					.into_any_element()
			},
			_ => {
				let retry_remove = matches!(operation, Operation::Failed(Action::Remove));
				let mut controls = dashboard::line().gap(gpui::px(6.));

				if installed || retry_remove || paddle::has_local_files() {
					controls = controls.child(self.button(
						"remove-paddleocr",
						t!("Remove models"),
						|s, _, cx| s.change_paddle_models(Action::Remove, cx),
						cx,
					));
				}
				if !installed && !retry_remove {
					controls = controls.child(self.button(
						"install-paddleocr",
						t!("Install and use"),
						|s, _, cx| s.change_paddle_models(Action::Install, cx),
						cx,
					));
				}

				controls.into_any_element()
			},
		};

		self.group(
			t!("Text recognition"),
			[self.row(t!("Engine"), "", engine), self.row("PaddleOCR", note, control)],
		)
	}

	fn change_paddle_models(&mut self, action: Action, cx: &mut Context<Self>) {
		if matches!(cx.try_global::<Operation>(), Some(Operation::Working(_))) {
			return;
		}

		cx.set_global(Operation::Working(action));

		cx.spawn(async move |_, cx| {
			let result = smol::unblock(move || match action {
				Action::Install => paddle::install(),
				Action::Remove => paddle::uninstall(),
			})
			.await;

			cx.update(|cx| {
				let operation = match result {
					Ok(()) => {
						dashboard::bool_pref(PREFERENCE, matches!(action, Action::Install));

						Operation::Idle
					},
					Err(error) => {
						tracing::warn!(%error, "Could not change PaddleOCR models");

						Operation::Failed(action)
					},
				};

				cx.set_global(operation);
			});
		})
		.detach();
	}
}

pub(in crate::macos::settings) fn observe(cx: &mut Context<Settings>) {
	cx.observe_global::<Operation>(|_, cx| cx.notify()).detach();
}
