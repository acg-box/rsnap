//! Rsnap's language override is independent of the macOS language preferences.
#[cfg(all(test, debug_assertions))]
mod tests {
	use crate::macos::localization::{LANGUAGES, bundle, index_for};
	use objc2_foundation::NSString;

	#[test]
	fn language_codes_select_their_own_catalog() {
		let key = NSString::from_str("Settings");
		let titles =
			["Settings", "设置", "設定", "設定", "설정", "Ajustes", "Réglages", "Einstellungen"];

		assert_eq!(index_for(None), 0);
		assert_eq!(index_for(Some("unsupported")), 0);
		assert_eq!(titles.len(), LANGUAGES.len() - 1);

		for ((code, _), expected) in LANGUAGES[1..].iter().zip(titles) {
			let strings = bundle(index_for(Some(code)));
			let title = strings.localizedStringForKey_value_table(&key, None, None);

			assert_eq!(title.to_string(), expected, "{code}");
		}
	}
}

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, OnceLock};

use objc2::rc::Retained;
use objc2_foundation::{NSBundle, NSString, NSUserDefaults};

use crate::macos::platform;

macro_rules! t {
	($english:literal $(,)?) => {{
		static LABEL: $crate::macos::localization::Label =
			$crate::macos::localization::Label::new();

		LABEL.get($english)
	}};
}

const KEY: &str = "interfaceLanguage";
const LANGUAGES: [(&str, &str); 9] = [
	("", ""),
	("en", "English"),
	("zh-Hans", "简体中文"),
	("zh-Hant", "繁體中文"),
	("ja", "日本語"),
	("ko", "한국어"),
	("es", "Español"),
	("fr", "Français"),
	("de", "Deutsch"),
];

static SELECTED: LazyLock<AtomicUsize> =
	LazyLock::new(|| AtomicUsize::new(index_for(platform::preference(KEY).as_deref())));

// Each call site needs a stable string for GPUI. Resolve each language only once,
// including when the user switches back and forth during a capture session.
pub(super) struct Label([OnceLock<String>; LANGUAGES.len()]);
impl Label {
	pub(super) const fn new() -> Self {
		Self([const { OnceLock::new() }; LANGUAGES.len()])
	}
	pub(super) fn get(&'static self, english: &'static str) -> &'static str {
		let index = selected();

		self.0[index].get_or_init(|| {
			let key = NSString::from_str(english);

			bundle(index).localizedStringForKey_value_table(&key, Some(&key), None).to_string()
		})
	}
}

pub(super) fn languages() -> [&'static str; LANGUAGES.len()] {
	let mut labels = LANGUAGES.map(|(_, name)| name);

	labels[0] = t!("Follow System");

	labels
}

pub(super) fn selected() -> usize {
	SELECTED.load(Ordering::Relaxed)
}

pub(super) fn select(index: usize) {
	let prefs = NSUserDefaults::standardUserDefaults();
	let key = NSString::from_str(KEY);

	if index == 0 {
		prefs.removeObjectForKey(&key);
	} else {
		let code = NSString::from_str(LANGUAGES[index].0);

		unsafe { prefs.setObject_forKey(Some(&code), &key) };
	}

	SELECTED.store(index, Ordering::Relaxed);
}

fn index_for(code: Option<&str>) -> usize {
	LANGUAGES.iter().position(|&(id, _)| Some(id) == code).unwrap_or(0)
}

fn bundle(index: usize) -> &'static NSBundle {
	static BUNDLES: [OnceLock<Retained<NSBundle>>; LANGUAGES.len()] =
		[const { OnceLock::new() }; LANGUAGES.len()];

	BUNDLES[index].get_or_init(|| {
		let app = NSBundle::mainBundle();
		#[cfg(debug_assertions)]
		let app = if app.bundleIdentifier().is_none() {
			let path = NSString::from_str(concat!(env!("OUT_DIR"), "/RsnapLanguages.bundle"));

			NSBundle::bundleWithPath(&path).unwrap_or(app)
		} else {
			app
		};

		if index == 0 {
			return app;
		}

		let code = NSString::from_str(LANGUAGES[index].0);
		let ext = NSString::from_str("lproj");

		app.pathForResource_ofType(Some(&code), Some(&ext))
			.and_then(|path| NSBundle::bundleWithPath(&path))
			.unwrap_or(app)
	})
}
