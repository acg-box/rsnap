//! Keep first-use guidance separate from login and screen recording preferences.
use objc2_foundation::{NSString, NSUserDefaults};

use crate::macos::identity;
use crate::startup::{BUNDLE_ID, LEGACY_BUNDLE_ID};

pub(super) fn new_installation() -> bool {
	identity::production_launch()
		&& is_fresh(
			&NSUserDefaults::standardUserDefaults(),
			&NSString::from_str(BUNDLE_ID),
			&NSString::from_str(LEGACY_BUNDLE_ID),
		)
}

pub(super) fn pending() -> bool {
	identity::production_launch()
		&& NSUserDefaults::standardUserDefaults().boolForKey(pending_key())
}

pub(super) fn set_pending(value: bool) {
	if identity::production_launch() {
		NSUserDefaults::standardUserDefaults().setBool_forKey(value, pending_key());
	}
}

fn pending_key() -> &'static NSString {
	objc2_foundation::ns_string!("gettingStartedPending")
}

fn is_fresh(prefs: &NSUserDefaults, current: &NSString, legacy: &NSString) -> bool {
	prefs.objectForKey(pending_key()).is_none()
		&& [current, legacy]
			.into_iter()
			.all(|name| prefs.persistentDomainForName(name).is_none_or(|domain| domain.is_empty()))
}

#[cfg(test)]
mod tests {
	use std::process;

	use objc2::AnyThread as _;
	use objc2_foundation::{NSString, NSUserDefaults};

	use crate::macos::onboarding;

	#[test]
	fn preserves_both_existing_identities_and_remembers_first_use() {
		let current =
			NSString::from_str(&format!("box.acg.rsnap.test.guide.current.{}", process::id()));
		let legacy =
			NSString::from_str(&format!("box.acg.rsnap.test.guide.legacy.{}", process::id()));
		let prefs = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&current))
			.expect("Isolated current preference domain");
		let old = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&legacy))
			.expect("Isolated legacy preference domain");
		let existing = objc2_foundation::ns_string!("showAltHintKeycap");

		prefs.removePersistentDomainForName(&current);
		old.removePersistentDomainForName(&legacy);

		assert!(onboarding::is_fresh(&prefs, &current, &legacy));

		old.setBool_forKey(true, existing);

		assert!(!onboarding::is_fresh(&prefs, &current, &legacy));

		old.removePersistentDomainForName(&legacy);
		prefs.setBool_forKey(true, existing);

		assert!(!onboarding::is_fresh(&prefs, &current, &legacy));

		prefs.removePersistentDomainForName(&current);
		prefs.setBool_forKey(true, onboarding::pending_key());

		assert!(prefs.boolForKey(onboarding::pending_key()));
		assert!(!onboarding::is_fresh(&prefs, &current, &legacy));

		prefs.setBool_forKey(false, onboarding::pending_key());

		assert!(!prefs.boolForKey(onboarding::pending_key()));
		assert!(!onboarding::is_fresh(&prefs, &current, &legacy));

		prefs.removePersistentDomainForName(&current);
	}
}
