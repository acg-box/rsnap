//! Install and run the official PP-OCRv6 Small ONNX models.
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use color_eyre::eyre::{self, OptionExt as _, Result, WrapErr as _};
use image::{DynamicImage, RgbaImage};
use pure_onnx_ocr::{OcrEngine, OcrEngineBuilder};
use sha2::{Digest as _, Sha256};
use tempfile::Builder;

use crate::startup;

pub(in crate::macos) const PREFERENCE: &str = "usePaddleOcr";

const DETECTOR: &str = "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62";
const RECOGNIZER: &str = "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513";
// These are the original Apache-2.0 exports, including the model card's inference settings.
const ASSETS: [Asset; 4] = [
	Asset {
		origin: DETECTOR,
		directory: "det",
		name: "inference.onnx",
		bytes: 9_880_512,
		sha256: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
	},
	Asset {
		origin: DETECTOR,
		directory: "det",
		name: "inference.yml",
		bytes: 885,
		sha256: "193f435274bf9f0b5f71a929bbfbcf148282df7e633b34e7c373e8f44741b516",
	},
	Asset {
		origin: RECOGNIZER,
		directory: "rec",
		name: "inference.onnx",
		bytes: 21_159_378,
		sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
	},
	Asset {
		origin: RECOGNIZER,
		directory: "rec",
		name: "inference.yml",
		bytes: 150_579,
		sha256: "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1",
	},
];

struct Asset {
	origin: &'static str,
	directory: &'static str,
	name: &'static str,
	bytes: u64,
	sha256: &'static str,
}

pub(in crate::macos) fn installed() -> bool {
	model_path().is_ok_and(|root| installed_at(&root))
}

pub(in crate::macos) fn has_local_files() -> bool {
	model_path()
		.is_ok_and(|root| fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_some()))
}

pub(in crate::macos) fn install() -> Result<()> {
	install_at(&model_path()?)
}

pub(in crate::macos) fn uninstall() -> Result<()> {
	uninstall_at(&model_path()?)
}

pub(super) fn engine() -> Result<OcrEngine> {
	engine_at(&model_path()?)
}

pub(super) fn recognize(engine: &OcrEngine, image: RgbaImage) -> Result<String> {
	let mut lines = engine.run_from_image(&DynamicImage::ImageRgba8(image))?;

	lines.retain(|line| !line.text.trim().is_empty());

	// The detector returns regions by confidence. Copy them in top-to-bottom reading order.
	lines.sort_by(|a, b| {
		let a = a.bounding_box.exterior().0[0];
		let b = b.bounding_box.exterior().0[0];

		a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x))
	});

	Ok(lines.into_iter().map(|line| line.text).collect::<Vec<_>>().join("\n"))
}

fn model_path() -> Result<PathBuf> {
	startup::project_dirs()
		.map(|dirs| dirs.data_dir().join("paddleocr-v6-small"))
		.ok_or_eyre("Could not find the Rsnap application data directory.")
}

fn engine_at(root: &Path) -> Result<OcrEngine> {
	eyre::ensure!(installed_at(root), "PaddleOCR models are not installed.");

	let models = root.join("models");
	let threads = thread::available_parallelism().map_or(1, |threads| threads.get().min(4));

	Ok(OcrEngineBuilder::new()
		.det_model_dir(models.join("det"))
		.rec_model_dir(models.join("rec"))
		.det_postprocess_from_model_config(true)
		.det_unclip_ratio(1.6)
		.det_limit_side_len(1_536)
		.inference_threads(threads)
		.build()?)
}

fn installed_at(root: &Path) -> bool {
	let models = root.join("models");

	ASSETS.iter().all(|asset| {
		fs::metadata(models.join(asset.directory).join(asset.name))
			.is_ok_and(|meta| meta.is_file() && meta.len() == asset.bytes)
	})
}

fn install_at(root: &Path) -> Result<()> {
	if installed_at(root) {
		return Ok(());
	}

	fs::create_dir_all(root)?;

	let staging = Builder::new().prefix(".download-").tempdir_in(root)?;
	let models = root.join("models");

	for asset in &ASSETS {
		let directory = staging.path().join(asset.directory);

		fs::create_dir_all(&directory)?;

		download(asset, &directory.join(asset.name))?;
	}

	uninstall_at(&models)?;

	fs::rename(staging.path(), models).wrap_err("Could not install the PaddleOCR models.")
}

fn download(asset: &Asset, destination: &Path) -> Result<()> {
	let url = format!("{}/{}", asset.origin, asset.name);
	let status = Command::new("/usr/bin/curl")
		.args([
			"--disable",
			"--fail",
			"--silent",
			"--show-error",
			"--location",
			"--proto",
			"=https",
			"--proto-redir",
			"=https",
			"--connect-timeout",
			"15",
			"--max-time",
			"120",
			"--max-filesize",
			&asset.bytes.to_string(),
			"--output",
		])
		.arg(destination)
		.arg(url)
		.status()?;

	eyre::ensure!(status.success(), "Could not download {}/{}.", asset.directory, asset.name);

	let mut reader = BufReader::new(File::open(destination)?);
	let mut digest = Sha256::new();
	let mut size = 0;

	loop {
		let bytes = reader.fill_buf()?;

		if bytes.is_empty() {
			break;
		}

		digest.update(bytes);

		let count = bytes.len();

		reader.consume(count);

		size += count as u64;
	}

	let digest = digest.finalize();
	let mut checksum = String::with_capacity(digest.len() * 2);

	for byte in digest {
		write!(checksum, "{byte:02x}")?;
	}

	eyre::ensure!(
		size == asset.bytes && checksum == asset.sha256,
		"Invalid download for {}/{}.",
		asset.directory,
		asset.name
	);

	Ok(())
}

fn uninstall_at(root: &Path) -> Result<()> {
	match fs::remove_dir_all(root) {
		Ok(()) => Ok(()),
		Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
		Err(error) => Err(error).wrap_err("Could not remove the PaddleOCR models."),
	}
}
