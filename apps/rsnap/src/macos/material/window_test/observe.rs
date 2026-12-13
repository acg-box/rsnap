//! Compare the pane with the identical, unobstructed pattern in the right half of the window.
use std::{fmt::Write as _, fs, path::Path};

use color_eyre::eyre::{self, Result};
use image::RgbaImage;

use crate::macos::material::window_test::{Frame, Scene, WIDTH};
use crate::macos::overlay::chrome::Loupe;

pub(super) struct Report<'a> {
	dir: &'a Path,
	csv: String,
	frames: usize,
	failed: usize,
	transitions: usize,
	steps: usize,
	background: usize,
	saved: Vec<Scene>,
}
impl<'a> Report<'a> {
	pub fn new(dir: &'a Path) -> Self {
		let csv="native_step,metal_step,scene,primary_stripe_ratio,primary_color_ratio,loupe_stripe_ratio,loupe_color_ratio,pass\n".into();

		Self {
			dir,
			csv,
			frames: 0,
			failed: 0,
			transitions: 0,
			steps: 0,
			background: 0,
			saved: Vec::new(),
		}
	}
	pub fn sample(
		&mut self,
		native: usize,
		metal: usize,
		img: &RgbaImage,
		grid: Option<&RgbaImage>,
	) -> Result<()> {
		let scene = Scene::at(native);
		let mut primary = Pattern::measure(img, scene.primary_frame());

		if scene == Scene::Scrolled {
			// The live toolbar crop has the opposite warm/cool bands to the static reference.
			primary.broad = -primary.broad;
		}

		let size = Loupe::SIDE;
		let pane = (32., 90., size, size);
		let loupe = Pattern::measure(img, pane);
		let grid_matches = Scene::at(metal) != Scene::Loupe
			|| grid.is_some_and(|grid| {
				grid.enumerate_pixels().all(|(x, y, expected)| {
					let shown =
						img.get_pixel(pane.0 as u32 + 14 + 10 * x, pane.1 as u32 + 14 + 10 * y);

					(0..3).all(|channel| expected[channel].abs_diff(shown[channel]) <= 4)
				})
			});
		let valid =
			primary.matches(scene.primary_glass()) && loupe.matches(scene.loupe()) && grid_matches;

		self.frames += 1;
		self.transitions += usize::from(native != metal);

		if !valid {
			if self.failed == 0 {
				img.save(self.dir.join("first-failure.png"))?;
			}

			self.failed += 1;
		}
		if native == metal && !self.saved.contains(&scene) {
			img.save(self.dir.join(format!("{}.png", scene.name())))?;
			self.saved.push(scene);
		}

		writeln!(
			self.csv,
			"{native},{metal},{},{:.3},{:.3},{:.3},{:.3},{valid}",
			scene.name(),
			primary.fine,
			primary.broad,
			loupe.fine,
			loupe.broad
		)?;

		Ok(())
	}
	pub fn step(&mut self, background: bool) {
		self.steps += 1;
		self.background += usize::from(background);
	}
	pub fn finish(self) -> Result<()> {
		fs::write(self.dir.join("frames.csv"), self.csv)?;

		println!(
			"{} of {} steps in background, {} sampled frames, {} split native/Metal frames, {} material failures",
			self.background, self.steps, self.frames, self.transitions, self.failed
		);

		eyre::ensure!(self.background == self.steps, "The test window took focus");
		eyre::ensure!(
			self.failed == 0 && self.saved.len() == Scene::ALL.len(),
			"Unexpected window pixels or missing scene. See frames.csv"
		);

		Ok(())
	}
}

struct Pattern {
	fine: f64,
	broad: f64,
}
impl Pattern {
	fn measure(image: &RgbaImage, (x, y, w, h): Frame) -> Self {
		let (x, y, w, h) = (x as u32, y as u32, w as u32, h as u32);
		let mut fine = [0_i32; 2];
		let mut broad = [0_i32; 2];

		// The rim contains glass even when the pixel grid covers the middle.
		for row in [y + 4, y + h - 5] {
			for col in x + 16..x + w - 18 {
				if col % 12 != 3 || !(12..=42).contains(&(col % 60)) {
					continue;
				}

				let sign = if (col / 60).is_multiple_of(2) { 1 } else { -1 };

				for (i, offset) in [0, WIDTH / 2].into_iter().enumerate() {
					let a = image.get_pixel(col + offset, row);
					let b = image.get_pixel(col + offset + 6, row);

					for c in 0..3 {
						fine[i] += i32::from(a[c].abs_diff(b[c]));
					}

					broad[i] += sign
						* (i32::from(a[0]) + i32::from(b[0]) - i32::from(a[2]) - i32::from(b[2]));
				}
			}
		}

		Self {
			fine: f64::from(fine[0]) / f64::from(fine[1]),
			broad: f64::from(broad[0]) / f64::from(broad[1]),
		}
	}
	fn matches(&self, present: bool) -> bool {
		// Glass blurs the fine stripes but follows the current broad warm and cool bands.
		if present { self.fine < 0.5 && self.broad > 0.2 } else { self.fine > 0.65 }
	}
}

pub(super) fn tick(image: &RgbaImage, y: u32) -> usize {
	(0..8).map(|i| usize::from(image.get_pixel(12 + i * 8, y)[0] > 128) << i).sum()
}
