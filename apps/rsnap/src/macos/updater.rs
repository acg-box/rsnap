//! Sparkle is loaded from the signed application bundle on the main thread.
use objc2::{
	rc::{Allocated, Retained},
	runtime::{AnyClass, NSObject},
};
use objc2_foundation::{NSBundle, NSString};

#[derive(Clone)]
pub(super) struct Updater(Retained<NSObject>);
impl Updater {
	pub fn load() -> Result<Option<Self>, String> {
		let app = NSBundle::mainBundle();

		if app.objectForInfoDictionaryKey(&NSString::from_str("SUFeedURL")).is_none() {
			return Ok(None);
		}

		let root = app.privateFrameworksPath().ok_or("Missing application framework directory.")?;
		let path = NSString::from_str(&format!("{root}/Sparkle.framework"));
		let bundle = NSBundle::bundleWithPath(&path).ok_or("Sparkle.framework is missing.")?;

		// The bundle is inside the signed application. Sparkle's controller is an
		// NSObject with this documented designated initializer.
		unsafe { bundle.loadAndReturnError() }.map_err(|e| e.localizedDescription().to_string())?;

		let class = AnyClass::get(c"SPUStandardUpdaterController")
			.ok_or("Sparkle controller is unavailable.")?;
		let raw: Allocated<NSObject> = unsafe { objc2::msg_send![class, alloc] };
		let controller: Option<Retained<NSObject>> = unsafe {
			objc2::msg_send![raw,initWithStartingUpdater:true,updaterDelegate:Option::<&NSObject>::None,userDriverDelegate:Option::<&NSObject>::None]
		};

		controller.map(Self).ok_or_else(|| "Sparkle could not start.".into()).map(Some)
	}

	pub fn mode(&self) -> &'static str {
		unsafe {
			let updater: Retained<NSObject> = objc2::msg_send![&*self.0, updater];
			let checks: bool = objc2::msg_send![&*updater, automaticallyChecksForUpdates];
			let downloads: bool = objc2::msg_send![&*updater, automaticallyDownloadsUpdates];

			if !checks {
				"off"
			} else if downloads {
				"install"
			} else {
				"check"
			}
		}
	}

	pub fn set_mode(&self, mode: u8) {
		unsafe {
			let updater: Retained<NSObject> = objc2::msg_send![&*self.0, updater];
			let allows: bool = objc2::msg_send![&*updater, allowsAutomaticUpdates];
			let _: () = objc2::msg_send![&*updater,setAutomaticallyChecksForUpdates:mode!=0];
			let _: () =
				objc2::msg_send![&*updater,setAutomaticallyDownloadsUpdates:mode==2 && allows];
		}
	}

	pub fn check(&self) {
		let _: () = unsafe { objc2::msg_send![&*self.0,checkForUpdates:Option::<&NSObject>::None] };
	}
}
