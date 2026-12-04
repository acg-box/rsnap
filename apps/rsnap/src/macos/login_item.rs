use std::{env, fs};

use objc2::rc::Retained;
use objc2_foundation::{
	NSBundle, NSError, NSNumber, NSString, NSURL, NSURLVolumeIsReadOnlyKey, NSUserDefaults,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

pub(super) fn initialize() {
	if cfg!(any(debug_assertions, feature = "hud-bench", test)) {
		return;
	}

	let bundle = NSBundle::mainBundle();
	let Some(id) = bundle.bundleIdentifier() else { return };

	if *id != *objc2_foundation::ns_string!("ink.hack.rsnap") {
		return;
	}

	let prefs = NSUserDefaults::standardUserDefaults();

	if !claim_default(&prefs, &id, || stable_copy(&bundle.bundleURL())) {
		return;
	}

	let service = unsafe { SMAppService::mainAppService() };

	if unsafe { service.status() } == SMAppServiceStatus::NotRegistered
		&& let Err(error) = unsafe { service.registerAndReturnError() }
	{
		tracing::warn!(error=%error.localizedDescription(), "Could not register the login item");
	}
}

pub(super) fn set_enabled(enabled: bool) -> Result<(), Retained<NSError>> {
	// A manual choice also completes a deferred first launch.
	NSUserDefaults::standardUserDefaults().setBool_forKey(true, handled_key());

	let service = unsafe { SMAppService::mainAppService() };

	unsafe {
		if enabled { service.registerAndReturnError() } else { service.unregisterAndReturnError() }
	}
}

fn handled_key() -> &'static NSString {
	objc2_foundation::ns_string!("didInitializeLoginItem")
}

fn claim_default(prefs: &NSUserDefaults, id: &NSString, ready: impl FnOnce() -> bool) -> bool {
	// Older releases did not store their login choice. Preserve their system status.
	if let Some(domain) = prefs.persistentDomainForName(id)
		&& !domain.is_empty()
		&& (domain.objectForKey(handled_key()).is_none() || prefs.boolForKey(handled_key()))
	{
		return false;
	}

	// A temporary first launch leaves this false until the user starts their installed copy.
	let ready = ready();

	prefs.setBool_forKey(ready, handled_key());

	ready
}

fn stable_copy(url: &NSURL) -> bool {
	let Some(path) = url.to_file_path().and_then(|p| fs::canonicalize(p).ok()) else {
		return false;
	};

	if path.starts_with("/private/tmp")
		|| env::temp_dir().canonicalize().is_ok_and(|tmp| path.starts_with(tmp))
	{
		return false;
	}

	// A disk image or Gatekeeper translocation can disappear before the next login.
	let mut read_only = None;

	unsafe { url.getResourceValue_forKey_error(&mut read_only, NSURLVolumeIsReadOnlyKey) }.is_ok()
		&& read_only.and_then(|v| v.downcast::<NSNumber>().ok()).is_some_and(|v| !v.boolValue())
}

#[cfg(test)]
mod tests {
	use std::process;

	use objc2::AnyThread as _;
	use objc2_foundation::{NSString, NSUserDefaults};

	use crate::macos::login_item;

	#[test]
	fn first_run_preserves_older_settings_and_runs_once_after_installation() {
		let id = NSString::from_str(&format!("ink.hack.rsnap.test.login.{}", process::id()));
		let prefs = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&id))
			.expect("Create isolated login-item preferences");

		prefs.removePersistentDomainForName(&id);

		assert!(!login_item::claim_default(&prefs, &id, || false));

		prefs.setBool_forKey(true, objc2_foundation::ns_string!("SUHasLaunchedBefore"));

		assert!(login_item::claim_default(&prefs, &id, || true));
		assert!(!login_item::claim_default(&prefs, &id, || panic!("Already handled")));

		prefs.removePersistentDomainForName(&id);
		prefs.setBool_forKey(true, objc2_foundation::ns_string!("SUHasLaunchedBefore"));

		assert!(!login_item::claim_default(&prefs, &id, || panic!("Existing installation")));

		prefs.removePersistentDomainForName(&id);
	}
}
