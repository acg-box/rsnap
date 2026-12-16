//! Migrate user preferences when the production bundle identifier changes.
use std::env;

use color_eyre::eyre::{self, OptionExt as _, Result};
use objc2_core_graphics::CGPreflightScreenCaptureAccess;
use objc2_foundation::{NSBundle, NSString, NSUserDefaults};
use objc2_service_management::SMAppService;

use crate::startup::{BUNDLE_ID, LEGACY_BUNDLE_ID};

const MIGRATION_KEY: &str = "didMigrateAcgIdentity";
const PREFERENCES: &[&str] = &[
	"captureHotkey",
	"toolbarPlacement",
	"frozenResizeHandleOrientation",
	"showAltHintKeycap",
	"outputDirectory",
	"outputNaming",
	"outputFilenamePrefix",
	"pngCompression",
	"screenshotFormat",
	"captureFrameEffectEnabled",
	"captureFrameBackground",
	"captureFrameApplicability",
	"hudGlassEnabled",
	"hudGlassMode",
	"hudTint",
	"hudTintHue",
	"hudTintSaturation",
	"hudTintBrightness",
	"liquidGlassStyle",
	"lastSettingsPane",
	"SUEnableAutomaticChecks",
	"SUAutomaticallyUpdate",
];

pub(crate) fn production_launch() -> bool {
	!cfg!(any(debug_assertions, feature = "hud-bench", test))
		&& env::args_os().len() == 1
		&& env::var_os("RSNAP_VERIFY_LAUNCH").is_none()
		&& NSBundle::mainBundle()
			.bundleIdentifier()
			.is_some_and(|id| id == NSString::from_str(BUNDLE_ID))
}

pub(super) fn migrate_preferences() {
	if production_launch() {
		migrate_domain(
			&NSUserDefaults::standardUserDefaults(),
			&NSString::from_str(LEGACY_BUNDLE_ID),
			&NSString::from_str(BUNDLE_ID),
		);
	}
}

pub(super) fn verify_local_install() -> Result<()> {
	let id = NSBundle::mainBundle().bundleIdentifier().ok_or_eyre("Missing app identity.")?;

	eyre::ensure!(id == NSString::from_str(BUNDLE_ID), "Unexpected app identity {id}.");

	println!("Bundle identifier: {id}");
	println!("Screen Recording: {}", CGPreflightScreenCaptureAccess());
	println!("Open at Login: {:?}", unsafe { SMAppService::mainAppService().status() });

	Ok(())
}

fn migrate_domain(prefs: &NSUserDefaults, source: &NSString, target: &NSString) {
	let marker = NSString::from_str(MIGRATION_KEY);

	if prefs.boolForKey(&marker) {
		return;
	}

	let Some(old) = prefs.persistentDomainForName(source).filter(|domain| !domain.is_empty())
	else {
		return;
	};
	let new = prefs.persistentDomainForName(target);

	for name in PREFERENCES {
		let key = NSString::from_str(name);

		if new.as_ref().is_none_or(|domain| domain.objectForKey(&key).is_none())
			&& let Some(value) = old.objectForKey(&key)
		{
			// A persistent NSUserDefaults domain only contains property-list values.
			unsafe { prefs.setObject_forKey(Some(&value), &key) };
		}
	}

	prefs.setBool_forKey(true, &marker);
}

#[cfg(test)]
mod tests {
	use std::process;

	use objc2::AnyThread as _;
	use objc2_foundation::{NSString, NSURL, NSUserDefaults};

	use crate::macos::identity;

	#[test]
	fn moves_preferences_once_without_copying_permissions() {
		let source =
			NSString::from_str(&format!("box.acg.rsnap.test.migration.old.{}", process::id()));
		let target =
			NSString::from_str(&format!("box.acg.rsnap.test.migration.new.{}", process::id()));
		let old = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&source))
			.expect("Old preference domain");
		let new = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&target))
			.expect("New preference domain");
		let hotkey = objc2_foundation::ns_string!("captureHotkey");
		let directory = objc2_foundation::ns_string!("outputDirectory");
		let tint = objc2_foundation::ns_string!("hudTint");
		let permission = objc2_foundation::ns_string!("screenRecordingRequested");
		let url = NSURL::fileURLWithPath(objc2_foundation::ns_string!("/tmp/Rsnap Example"));

		old.removePersistentDomainForName(&source);
		new.removePersistentDomainForName(&target);
		old.setURL_forKey(Some(&url), directory);
		old.setDouble_forKey(0.7, tint);
		old.setBool_forKey(true, permission);
		new.setDouble_forKey(0., tint);
		unsafe {
			old.setObject_forKey(Some(objc2_foundation::ns_string!("Control-Shift-K")), hotkey)
		};

		identity::migrate_domain(&new, &source, &target);

		assert_eq!(
			new.stringForKey(hotkey).expect("Migrated shortcut").to_string(),
			"Control-Shift-K"
		);
		assert_eq!(
			new.URLForKey(directory).expect("Migrated URL").to_file_path(),
			url.to_file_path()
		);
		assert_eq!(new.doubleForKey(tint), 0.);
		assert!(!new.boolForKey(permission));

		new.removeObjectForKey(hotkey);

		identity::migrate_domain(&new, &source, &target);

		assert!(new.objectForKey(hotkey).is_none());

		old.removePersistentDomainForName(&source);
		new.removePersistentDomainForName(&target);
	}
}
