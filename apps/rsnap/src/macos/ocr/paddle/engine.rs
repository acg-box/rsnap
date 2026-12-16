//! Run detection once per strip. Each recognition task owns one crop and
//! releases its logits immediately after decoding text.
use std::path::Path;
use std::sync::Arc;
use std::thread;

use color_eyre::eyre::{self, OptionExt as _, Result};
use image::{DynamicImage, RgbImage, RgbaImage, imageops};
use pure_onnx_ocr::{
	DetInferenceSession, DetPolygonUnclipper, DetPolygonUnclipperConfig, DetPostProcessor,
	DetPostProcessorConfig, DetPreProcessor, DetPreProcessorConfig, PaddleInferenceConfig, Quad,
	RecDictionary, RecInferenceSession, RecPostProcessor, RecPostProcessorConfig, RecPreProcessor,
	RecPreProcessorConfig, crop,
};
use rayon::iter::{IntoParallelRefIterator as _, ParallelIterator as _};
use rayon::{ThreadPool, ThreadPoolBuilder};

use crate::macos::ocr::{Line, Page};

pub(in crate::macos::ocr) struct Engine {
	detector: DetInferenceSession,
	det_input: DetPreProcessor,
	boxes: DetPostProcessor,
	expand: DetPolygonUnclipper,
	recognizer: RecInferenceSession,
	rec_input: RecPreProcessor,
	decoder: RecPostProcessor,
	pool: ThreadPool,
}
impl Engine {
	pub(super) fn load(models: &Path) -> Result<Self> {
		let threads = thread::available_parallelism().map_or(1, |n| n.get().min(8));
		let det = PaddleInferenceConfig::from_path(models.join("det/inference.yml"))?;
		let rec = PaddleInferenceConfig::from_path(models.join("rec/inference.yml"))?;
		let [_, height, width] =
			rec.rec_image_shape.ok_or_eyre("Missing recognition dimensions.")?;
		let mut detector = DetInferenceSession::load(models.join("det/inference.onnx"))
			.map_err(|e| eyre::eyre!("Could not load the text detector: {e}"))?;
		let mut recognizer =
			RecInferenceSession::load_with_input_height(models.join("rec/inference.onnx"), height)
				.map_err(|e| eyre::eyre!("Could not load the text recognizer: {e}"))?;
		let dictionary =
			RecDictionary::from_inference_yml(models.join("rec/inference.yml"))?.with_space_char();
		let decoding =
			RecPostProcessorConfig { blank_id: dictionary.blank_id(), ..Default::default() };

		// Detection and recognition run in sequence. Do not nest parallel
		// matrix operations inside the pool that processes individual lines.
		detector.set_inference_threads(threads);
		recognizer.set_inference_threads(1);

		Ok(Self {
			detector,
			det_input: DetPreProcessor::new(DetPreProcessorConfig {
				limit_side_len: 1_536,
				mean: det.normalize_mean.ok_or_eyre("Missing detector mean.")?,
				std: det.normalize_std.ok_or_eyre("Missing detector deviation.")?,
				color_order: det.color_order.ok_or_eyre("Missing detector channel order.")?,
				..Default::default()
			}),
			boxes: DetPostProcessor::new(DetPostProcessorConfig {
				threshold: det.det_thresh.ok_or_eyre("Missing detection threshold.")?,
				box_threshold: det.det_box_thresh.ok_or_eyre("Missing box threshold.")?,
				max_candidates: det.det_max_candidates.ok_or_eyre("Missing box limit.")?,
				..Default::default()
			}),
			expand: DetPolygonUnclipper::new(DetPolygonUnclipperConfig {
				unclip_ratio: 1.6,
				..Default::default()
			}),
			recognizer,
			rec_input: RecPreProcessor::new(RecPreProcessorConfig {
				target_height: height,
				max_width: width,
				color_order: rec.color_order.ok_or_eyre("Missing recognition channel order.")?,
				..Default::default()
			}),
			decoder: RecPostProcessor::new(Arc::new(dictionary), decoding),
			pool: ThreadPoolBuilder::new().num_threads(threads).build()?,
		})
	}

	pub(in crate::macos::ocr) fn recognize(&self, image: RgbaImage) -> Result<Page> {
		let image = DynamicImage::ImageRgba8(image);
		let ((sx, sy), regions) = {
			let input = self.det_input.process(&image)?;
			let detection =
				self.detector.run(&input).map_err(|e| eyre::eyre!("Text detection failed: {e}"))?;
			let boxes = self.boxes.db_boxes(&detection.probability_map, &self.expand)?;

			(input.inverse_scale(), boxes)
		};

		if regions.is_empty() {
			return Ok(Page::default());
		}

		let rgb = image.into_rgb8();
		// Indexed collection preserves the detector order even if a short
		// line finishes first. Page sorting happens after all strips arrive.
		let lines = self.pool.install(|| {
			regions
				.par_iter()
				.map(|region| {
					let quad = region.quad.map(|(x, y)| {
						(
							(x * sx).round().clamp(0., f64::from(rgb.width())),
							(y * sy).round().clamp(0., f64::from(rgb.height())),
						)
					});

					self.line(&rgb, &quad)
				})
				.collect::<Result<Vec<_>>>()
		})?;

		Ok(Page { lines })
	}

	fn line(&self, image: &RgbImage, points: &Quad) -> Result<Line> {
		let [x, y, width, height] = bounds(points);
		let crop = crop::min_area_quad_from_points(points)
			.and_then(|q| pure_onnx_ocr::crop_quad(image, &q))
			.unwrap_or_else(|| imageops::crop_imm(image, x, y, width, height).to_image());
		let batch = self.rec_input.process_images(&[crop])?;
		let output =
			self.recognizer.run(&batch).map_err(|e| eyre::eyre!("Text recognition failed: {e}"))?;
		let decoded =
			self.decoder.process(&output)?.pop().ok_or_eyre("Missing recognition output.")?;

		Ok(Line::new(decoded.text, [x, y, width, height]))
	}
}

fn bounds(quad: &Quad) -> [u32; 4] {
	let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);

	for &(x, y) in quad {
		left = left.min(x as u32);
		top = top.min(y as u32);
		right = right.max(x as u32);
		bottom = bottom.max(y as u32);
	}

	[left, top, right - left, bottom - top]
}
