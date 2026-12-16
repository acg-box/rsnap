//! Deliver the completed export and play its macOS feedback sound.
use std::path::Path;
use std::sync::Arc;

use color_eyre::eyre::{self, Error, Result};
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread as _, rc::Retained};
use objc2_app_kit::NSPasteboardItem;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString, NSSound};
use objc2_core_graphics::CGImage;
use objc2_foundation::NSArray;
use objc2_foundation::{NSData, NSString};

use crate::macos::capture::window_image;
use crate::macos::hdr;
use crate::macos::platform;
use crate::macos::{frame_effect::FrameEffect, ocr};
use rsnap_capture_core::{HostEffectKind, PngCompression, RgbaExportImage};

thread_local! {
	static SHUTTER: Option<Retained<NSSound>> =
		load(&["system/Screen Capture.aif", "system/Shutter.aif"]);
	static OCR: Option<Retained<NSSound>> = load(&[
		"accessibility/Sticky Keys ON.aif",
		"siri/jbl_confirm.caf",
		"system/Volume Mount.aif",
		"/System/Library/Sounds/Glass.aiff",
	]);
}

const SYSTEM_SOUNDS: &str =
	"/System/Library/Components/CoreAudio.component/Contents/SharedSupport/SystemSounds";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ScreenshotFormat {
	#[default]
	Sdr,
	Hdr,
}
impl ScreenshotFormat {
	pub fn hdr_available() -> bool {
		cfg!(target_arch = "aarch64") && objc2::available!(macos = 15.0)
	}
	pub fn extension(self) -> &'static str {
		match self {
			Self::Sdr => "png",
			Self::Hdr => "heic",
		}
	}
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Delivery {
	Complete,
	NoText,
}

pub(super) enum Export {
	Png(Vec<u8>),
	Hdr { heic: Vec<u8>, png: Vec<u8> },
	Text(String),
	Saved,
}
impl Export {
	pub async fn from_text(image: &RgbaExportImage) -> Result<Self> {
		Ok(Self::Text(ocr::recognize(image.as_image()).await?))
	}
	pub fn from_png(bytes: Vec<u8>, effect: HostEffectKind) -> Result<Self> {
		match effect {
			HostEffectKind::CopyCapture => Ok(Self::Png(bytes)),
			HostEffectKind::SaveCapture => {
				platform::save_image(ScreenshotFormat::Sdr, &bytes).map(|_| Self::Saved)
			},
			HostEffectKind::RecognizeText => eyre::bail!("A PNG cannot be copied as text."),
		}
	}
	pub fn from_hdr(
		image: &CGImage,
		effect: HostEffectKind,
		compression: PngCompression,
		scale: u32,
	) -> Result<Self> {
		let heic = hdr::encode(image)?;

		if effect == HostEffectKind::SaveCapture {
			platform::save_image(ScreenshotFormat::Hdr, &heic)?;

			return Ok(Self::Saved);
		}

		let sdr = window_image::straight_rgba(image).map_err(Error::msg)?;
		let png = compression.encode_with_screen_scale(&sdr, scale)?;

		Ok(Self::Hdr { heic, png })
	}

	pub fn finish(self, board: &NSPasteboard) -> Result<Delivery> {
		let cue = match self {
			Self::Png(bytes) => {
				write_png(board, &bytes)?;

				&SHUTTER
			},
			Self::Hdr { heic, png } => {
				let item = NSPasteboardItem::new();

				eyre::ensure!(
					item.setData_forType(
						&NSData::with_bytes(&heic),
						objc2_foundation::ns_string!("public.heic")
					) && item
						.setData_forType(&NSData::with_bytes(&png), unsafe { NSPasteboardTypePNG }),
					"Could not prepare the clipboard image."
				);

				let items = NSArray::from_slice(&[ProtocolObject::from_ref(&*item)]);

				board.clearContents();

				eyre::ensure!(board.writeObjects(&items), "The clipboard rejected the image.");

				&SHUTTER
			},
			Self::Text(text) if text.trim().is_empty() => return Ok(Delivery::NoText),
			Self::Text(text) => {
				board.clearContents();

				eyre::ensure!(
					board.setString_forType(&NSString::from_str(&text), unsafe {
						NSPasteboardTypeString
					}),
					"The clipboard rejected the recognized text."
				);

				&OCR
			},
			Self::Saved => &SHUTTER,
		};

		cue.with(|sound| play(sound.as_deref()));

		Ok(Delivery::Complete)
	}
}

pub(super) struct PngOptions {
	pub compression: PngCompression,
	pub scale: u32,
	pub framing: Option<FrameEffect>,
}
impl PngOptions {
	pub fn encode(self, image: Arc<RgbaExportImage>, window_shape: bool) -> Result<Vec<u8>> {
		let image = if let Some(framing) = self.framing {
			framing.render(image, self.scale, window_shape)?
		} else {
			image
		};

		self.compression.encode_with_screen_scale(image.as_image(), self.scale)
	}
}

fn write_png(board: &NSPasteboard, bytes: &[u8]) -> Result<()> {
	let data = NSData::with_bytes(bytes);

	board.clearContents();

	eyre::ensure!(
		board.setData_forType(Some(&data), unsafe { NSPasteboardTypePNG }),
		"The clipboard rejected the PNG."
	);

	Ok(())
}

fn play(cue: Option<&NSSound>) {
	let Some(sound) = cue else { return };

	if sound.isPlaying() {
		sound.stop();
	}

	sound.setCurrentTime(0.);

	if !sound.play() {
		tracing::warn!("Audio device rejected feedback playback");
	}
}

fn load(candidates: &[&str]) -> Option<Retained<NSSound>> {
	for candidate in candidates {
		let path = Path::new(SYSTEM_SOUNDS).join(candidate);
		let name = NSString::from_str(&path.to_string_lossy());

		if let Some(sound) =
			NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &name, true)
		{
			tracing::debug!(path = %path.display(), "Loaded macOS feedback sound");

			return Some(sound);
		}
	}

	tracing::warn!(?candidates, "Could not load a macOS feedback sound");

	None
}

#[cfg(test)]
mod tests {
	use std::thread;

	use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString};

	use crate::macos::export::{Delivery, Export, OCR, SHUTTER};

	#[test]
	fn flattened_png_replaces_all_previous_formats() {
		let board = NSPasteboard::pasteboardWithUniqueName();
		let heic = objc2_foundation::ns_string!("public.heic");
		let text = unsafe { NSPasteboardTypeString };

		board.clearContents();

		assert!(
			board.setData_forType(Some(&objc2_foundation::NSData::with_bytes(&[1, 2, 3])), heic)
		);
		assert!(board.setString_forType(&objc2_foundation::NSString::from_str("secret"), text));
		assert!(board.dataForType(heic).is_some() && board.stringForType(text).is_some());

		let image = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
		let png = rsnap_capture_core::PngCompression::Fast
			.encode_with_screen_scale(&image, 1_000)
			.unwrap();

		super::write_png(&board, &png).unwrap();

		assert!(board.stringForType(text).is_none());
		assert!(board.dataForType(heic).is_none());
		assert_eq!(board.dataForType(unsafe { NSPasteboardTypePNG }).unwrap().to_vec(), png);
	}

	#[test]
	fn empty_ocr_preserves_clipboard() {
		let board = NSPasteboard::pasteboardWithUniqueName();
		let kind = unsafe { NSPasteboardTypeString };

		board.clearContents();

		assert!(board.setString_forType(&objc2_foundation::NSString::from_str("previous"), kind));
		assert!(board.stringForType(kind).is_some());

		let before = board.changeCount();

		assert_eq!(Export::Text("  \n".into()).finish(&board).expect("delivery"), Delivery::NoText);
		assert_eq!(board.changeCount(), before);
		assert_eq!(board.stringForType(kind).expect("original text").to_string(), "previous");
	}

	#[test]
	#[ignore = "requires an audio output device"]
	fn play_export_feedback() {
		let board = NSPasteboard::pasteboardWithUniqueName();
		let check = |export: Export, sound: &objc2_app_kit::NSSound| {
			assert!(sound.volume() > 0.);
			assert!(sound.duration() > 0.);

			export.finish(&board).expect("export");

			assert!(sound.isPlaying());

			thread::sleep(std::time::Duration::from_secs_f64(sound.duration() + 0.08));
		};

		SHUTTER.with(|s| {
			let shutter = s.as_ref().expect("macOS shutter");

			check(Export::Png(vec![1, 2, 3]), shutter);

			assert_eq!(
				board.dataForType(unsafe { NSPasteboardTypePNG }).expect("PNG").to_vec(),
				[1, 2, 3]
			);

			check(Export::Saved, shutter);
		});
		OCR.with(|s| {
			let ocr = s.as_ref().expect("macOS OCR sound");

			assert_eq!(
				Export::Text(String::new()).finish(&board).expect("empty OCR"),
				Delivery::NoText
			);
			assert!(!ocr.isPlaying());

			check(Export::Text("Recognized text".into()), ocr);
		});

		assert_eq!(
			board.stringForType(unsafe { NSPasteboardTypeString }).expect("OCR").to_string(),
			"Recognized text"
		);
	}
}
