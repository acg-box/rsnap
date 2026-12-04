//! Compare live pointer samples with a native-resolution reference, including distant jumps.
use std::time::{Duration, Instant};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use gpui::{AsyncApp, FutureExt as _};
use image::RgbaImage;
use objc2_app_kit::{NSColor, NSWindow};
use objc2_core_foundation::CGPoint;
use objc2_quartz_core::CACurrentMediaTime;
use objc2_quartz_core::{CALayer, CATransaction};

use crate::macos::material::window_test::bench::source::Source;
use crate::macos::overlay::chrome::Loupe;
use crate::macos::selection;
use crate::macos::stream::{LiveFeed, ScreenPixels};
use rsnap_capture_core::{MonitorRect, Rgb};

pub(super) async fn check(cx: &AsyncApp, source: &Source, window: &NSWindow) -> Result<()> {
	let frame = source.snapshot().await?;
	let seed = frame.pixels.ok_or_eyre("Missing reference pixels")?;
	let bounds = source.window_rect;
	let left = bounds.origin.x as f32 + 20.5;
	let right = left + 432.;
	let y = bounds.origin.y as f32 + 64.5;
	let point = |x: f32| CGPoint::new(f64::from(x), f64::from(y));
	let side = Loupe::CELLS;

	fast_sweeps(cx, source, &seed, frame.monitor, side).await?;

	let feed = source.pointer_stream(point(left)).await?;
	let reference = |x| seed.pointer_sample(frame.monitor, x, y, Some(side));
	let sample = |x| feed.pointer_sample(frame.monitor, x, y, Some(side));
	let ex = cx.background_executor();

	eyre::ensure!(reference(left).1 != reference(right).1, "Jump endpoints have identical pixels");

	let steps = 216;
	let start = Instant::now();

	for pass in 0..6 {
		for i in 0..steps {
			let x = if pass % 2 == 0 { left + 2. * i as f32 } else { right - 2. * i as f32 };
			let expected = reference(x);

			eyre::ensure!(
				expected.1.is_some() && sample(x) == expected,
				"Invalid continuous sample at {x}, {y}"
			);

			let due = start + Duration::from_secs_f64(f64::from(pass * steps + i + 1) / 330.);

			ex.timer(due.saturating_duration_since(Instant::now())).await;
		}
	}

	let mut delays = Vec::new();
	let mut pending = 0;

	for i in 0..16 {
		let x = if i % 2 == 0 { right } else { left };
		let expected = reference(x);
		let start = Instant::now();

		loop {
			let actual = sample(x);

			if actual.0.is_some() || actual.1.is_some() {
				eyre::ensure!(actual == expected, "Wrong pixels after jump {i}");

				break;
			}

			pending += 1;

			eyre::ensure!(start.elapsed() < Duration::from_secs(2), "Jump {i} never recovered");

			ex.timer(Duration::from_millis(1)).await;
		}

		delays.push(start.elapsed().as_secs_f64() * 1_000.);
	}

	// Change destination again before the stream can deliver the first requested tile.
	let turn = (right, bounds.origin.y as f32 + 255.5);
	let mut redirects = 0;

	for (target_x, target_y) in [turn, (left, y), turn, (left, y)] {
		let via_x = (left + right) * 0.5;
		let via = sample(via_x);

		eyre::ensure!(
			via == (None, None) || via == reference(via_x),
			"Wrong pixels at the intermediate jump destination"
		);

		let expected = seed.pointer_sample(frame.monitor, target_x, target_y, Some(side));
		let start = Instant::now();

		loop {
			let actual = feed.pointer_sample(frame.monitor, target_x, target_y, Some(side));

			if actual != (None, None) {
				eyre::ensure!(actual == expected, "Wrong pixels after changing jump destination");

				break;
			}

			eyre::ensure!(start.elapsed() < Duration::from_secs(2), "Redirect never recovered");

			ex.timer(Duration::from_millis(1)).await;
		}

		redirects += 1;
	}

	verify_distant_jumps(cx, &seed, &feed, frame.monitor).await?;
	verify_changed_source(cx, source, window, &feed, frame.monitor, [left, right], y).await?;

	println!(
		"continuous_positions={} grid_side={side} jumps={} pending_samples={pending} jump_p95_ms={:.2} redirected_jumps={redirects} changed_source_jumps=2 stationary_neighbor_changes=2",
		steps * 6,
		delays.len(),
		super::p95(&mut delays)
	);

	Ok(())
}

async fn verify_distant_jumps(
	cx: &AsyncApp,
	seed: &ScreenPixels,
	feed: &LiveFeed,
	monitor: MonitorRect,
) -> Result<()> {
	let ex = cx.background_executor();
	let side = Loupe::CELLS;
	// A new destination across the display must not inherit pixels from the old crop.
	let width = monitor.width as f32;
	let height = monitor.height as f32;
	let mut distant = Vec::new();

	for (x, y) in
		[(12.5, 12.5), (width - 12.5, height - 12.5), (width - 12.5, 12.5), (12.5, height - 12.5)]
	{
		let expected = seed.pointer_sample(monitor, x, y, Some(side));
		let start = Instant::now();

		loop {
			let value = feed.pointer_sample(monitor, x, y, Some(side));

			if value.1.is_some() {
				eyre::ensure!(value == expected, "Wrong native pixels on a distant jump");

				break;
			}

			eyre::ensure!(start.elapsed() < Duration::from_secs(2), "Distant jump never recovered");

			ex.timer(Duration::from_millis(1)).await;
		}

		distant.push(start.elapsed().as_secs_f64() * 1_000.);
	}

	println!("first_visit_ms={distant:.2?}");

	Ok(())
}

async fn verify_changed_source(
	cx: &AsyncApp,
	source: &Source,
	window: &NSWindow,
	feed: &LiveFeed,
	monitor: MonitorRect,
	[left, right]: [f32; 2],
	y: f32,
) -> Result<()> {
	let bounds = source.window_rect;
	let side = Loupe::CELLS;
	let ex = cx.background_executor();
	// Change the whole private source while the pointer stays at the opposite end.
	// Once that change arrives, a jump must never resurrect a cached old color.
	let observer = Source::new(window.windowNumber() as u32)
		.await?
		.observe_window(None)
		.await
		.map_err(Error::msg)?;
	let timed_frames = feed.observe_frame_times();
	let (sender, settled) = async_channel::unbounded();
	let reference_monitor = MonitorRect {
		width: bounds.size.width.round() as u32,
		height: bounds.size.height.round() as u32,
		..monitor
	};

	observer.observe(move |displayed, pixels| {
		let endpoints = [left, right].map(|x| {
			let (rgb, patch) = pixels.pointer_sample(
				reference_monitor,
				x - bounds.origin.x as f32,
				y - bounds.origin.y as f32,
				Some(side),
			);
			let rgb = rgb?;

			patch?.pixels().all(|p| p.0 == [rgb.r, rgb.g, rgb.b, 255]).then_some(rgb)
		});
		let _ = sender.try_send((displayed, endpoints));
	});

	let root = window.contentView().and_then(|v| v.layer()).ok_or_eyre("Missing fixture layer")?;
	let fill = CALayer::layer();

	fill.setFrame(root.bounds());
	fill.setZPosition(100_000.);
	root.addSublayer(&fill);

	for (color, channel) in [(NSColor::blackColor(), 0), (NSColor::whiteColor(), 255)] {
		let changed_at = CACurrentMediaTime();

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		fill.setBackgroundColor(Some(&color.CGColor()));

		CATransaction::commit();
		CATransaction::flush();

		let rgb = Rgb::new(channel, channel, channel);
		let start = Instant::now();
		let matches =
			|patch: &RgbaImage| patch.pixels().all(|p| p.0 == [channel, channel, channel, 255]);

		while !feed.pointer_sample(monitor, left, y, Some(side)).1.as_ref().is_some_and(matches) {
			let remaining = Duration::from_secs(2).saturating_sub(start.elapsed());

			feed.wake
				.recv()
				.with_timeout(remaining, ex)
				.await
				.map_err(|_| eyre::eyre!("A stationary sample did not wake on a color change"))??;
		}

		// The compositor can update the two endpoints on successive refreshes.
		// Establish the first complete private-window frame with both patches settled.
		let settled_at = loop {
			let remaining = Duration::from_secs(2).saturating_sub(start.elapsed());
			let (displayed, endpoints) =
				settled.recv().with_timeout(remaining, ex).await.map_err(|_| {
					eyre::eyre!("Both private source patches did not settle to {rgb:?}")
				})??;

			if displayed >= changed_at && endpoints == [Some(rgb); 2] {
				break displayed;
			}
		};

		loop {
			if let Some((displayed, patch)) = feed.timed_pointer_patch(
				monitor,
				CGPoint::new(f64::from(right), f64::from(y)),
				side,
			) && displayed >= settled_at
			{
				eyre::ensure!(
					matches(&patch),
					"Jump returned stale source pixels at {displayed:.9}, reference settled at {settled_at:.9}, expected {rgb:?}, got {:?} at the center and {:?} at the first cell",
					patch.get_pixel(side / 2, side / 2).0,
					patch.get_pixel(0, 0).0
				);

				break;
			}

			let remaining = Duration::from_secs(2).saturating_sub(start.elapsed());

			timed_frames
				.recv()
				.with_timeout(remaining, ex)
				.await
				.map_err(|_| eyre::eyre!("No regional jump frame at or after {settled_at:.9}"))??;
		}
	}

	drop(observer);
	verify_stationary_neighbors(cx, source, feed, monitor, &fill, right, y).await?;

	fill.removeFromSuperlayer();

	Ok(())
}

async fn verify_stationary_neighbors(
	cx: &AsyncApp,
	source: &Source,
	feed: &LiveFeed,
	monitor: MonitorRect,
	fill: &CALayer,
	right: f32,
	y: f32,
) -> Result<()> {
	let side = Loupe::CELLS;
	let ex = cx.background_executor();
	// Keep the cursor still. Change only neighboring cells of the 9 × 9 patch.
	let neighbor = CALayer::layer();

	neighbor.setFrame(selection::rect(
		f64::from(right) - source.window_rect.origin.x + 1.,
		0.,
		1.,
		fill.bounds().size.height,
	));
	neighbor.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
	neighbor.setHidden(true);
	fill.addSublayer(&neighbor);

	let white = Rgb::new(255, 255, 255);

	for shown in [true, false] {
		while feed.wake.try_recv().is_ok() {}

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		neighbor.setHidden(!shown);

		CATransaction::commit();
		CATransaction::flush();

		let start = Instant::now();

		loop {
			feed.wake
				.recv()
				.with_timeout(Duration::from_secs(2).saturating_sub(start.elapsed()), ex)
				.await
				.map_err(|_| {
					eyre::eyre!("A changed loupe cell did not wake the stationary HUD")
				})??;

			let (rgb, patch) = feed.pointer_sample(monitor, right, y, Some(side));

			if rgb == Some(white)
				&& patch
					.as_ref()
					.is_some_and(|p| p.pixels().any(|v| v.0[..3] == [0, 0, 0]) == shown)
			{
				let actual =
					source.snapshot().await?.pixels.ok_or_eyre("Missing stationary reference")?;

				eyre::ensure!(
					actual.pointer_sample(monitor, right, y, Some(side)).1 == patch,
					"Stationary patch differs from the reference"
				);

				break;
			}
		}
	}

	Ok(())
}

// Start each route with a fresh stream, so a preceding sweep cannot prefill its crop.
// Wall time determines the current point even when a sample timer wakes late.
async fn fast_sweeps(
	cx: &AsyncApp,
	source: &Source,
	seed: &ScreenPixels,
	monitor: MonitorRect,
	side: u32,
) -> Result<()> {
	let rect = source.window_rect;
	let start = CGPoint::new(rect.origin.x + 20.5, rect.origin.y + 20.5);
	let width = rect.size.width - 41.;
	let height = rect.size.height - 41.;
	let ex = cx.background_executor();
	let interval = Duration::from_secs_f64(1. / 330.);

	for speed in [3_000., 6_000.] {
		for (axis, dx, dy) in [("x", width, 0.), ("y", 0., height), ("xy", width, height)] {
			eyre::ensure!(
				seed.pointer_sample(monitor, start.x as f32, start.y as f32, Some(side))
					!= seed.pointer_sample(
						monitor,
						(start.x + dx) as f32,
						(start.y + dy) as f32,
						Some(side)
					),
				"Fast sweep on {axis} has indistinguishable endpoints"
			);

			let feed = source.pointer_stream(start).await?;
			let travel = dx.hypot(dy) / speed;
			let sample = |fraction: f64| -> Result<bool> {
				let x = (start.x + fraction * dx) as f32;
				let y = (start.y + fraction * dy) as f32;
				let actual = feed.pointer_sample(monitor, x, y, Some(side));

				if actual == (None, None) {
					return Ok(false);
				}

				let expected = seed.pointer_sample(monitor, x, y, Some(side));

				eyre::ensure!(
					expected.1.as_ref().is_some_and(|p| p.dimensions() == (side, side))
						&& actual == expected,
					"Wrong fast-sweep sample at ({x}, {y}) on {axis} at {speed} pt/s"
				);

				Ok(true)
			};

			eyre::ensure!(sample(0.)?, "Fast sweep did not have its initial sample");

			let began = Instant::now();
			let mut missing_since = None;
			let mut samples = 0;
			let mut missing = 0;
			let mut max_gap = Duration::ZERO;
			let mut max_interval = Duration::ZERO;
			let mut previous = began;
			let mut next = began + interval;

			loop {
				ex.timer(next.saturating_duration_since(Instant::now())).await;

				let now = Instant::now();

				max_interval = max_interval.max(now.duration_since(previous));
				previous = now;

				let phase = (now.duration_since(began).as_secs_f64() / travel).min(2.);
				let fraction = 1. - (phase - 1.).abs();

				samples += 1;

				if sample(fraction)? {
					if let Some(since) = missing_since.take() {
						max_gap = max_gap.max(now.duration_since(since));
					}
				} else {
					missing += 1;

					missing_since.get_or_insert(now);
				}
				if phase == 2. {
					break;
				}

				next = now + interval;
			}

			let arrived = Instant::now();

			while missing_since.is_some() && !sample(0.)? {
				eyre::ensure!(
					arrived.elapsed() < Duration::from_secs(2),
					"Fast sweep did not recover"
				);

				ex.timer(Duration::from_millis(1)).await;
			}

			let recovery = missing_since.map_or(Duration::ZERO, |since| {
				max_gap = max_gap.max(since.elapsed());

				arrived.elapsed()
			});
			let millis = |duration: Duration| duration.as_secs_f64() * 1_000.;

			println!(
				"fast_sweep axis={axis} speed_pts_s={speed:.0} samples={samples} unavailable={missing} max_unavailable_ms={:.2} endpoint_recovery_ms={:.2} max_input_interval_ms={:.2}",
				millis(max_gap),
				millis(recovery),
				millis(max_interval),
			);
		}
	}

	Ok(())
}
