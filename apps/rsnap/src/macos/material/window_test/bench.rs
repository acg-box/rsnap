//! Measure production pointer handling and the pixels presented in a background window.
mod compare;
mod input;
mod reference;
mod source;

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::{
	env, process, thread,
	time::{Duration, Instant},
};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use gpui::WindowKind;
use gpui::{
	AppContext as _, Application, AsyncApp, Bounds, WindowBackgroundAppearance, WindowBounds,
	WindowHandle, WindowOptions,
};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSNormalWindowLevel;
use objc2_app_kit::NSWindow;
use objc2_app_kit::{
	NSApplication, NSApplicationActivationPolicy, NSRunningApplication, NSWindowStyleMask,
};
use objc2_foundation::NSPoint;

use crate::macos::material::window_test::bench::source::Source;
use crate::macos::material::window_test::{self, HEIGHT, MONITOR, WIDTH, record::Recorder};
use crate::macos::stream::ScreenPixels;
use crate::macos::{
	capture::DesktopFrame,
	overlay::{Overlay, Phase},
	platform,
	stream::LiveFeed,
};
use input::Replay;
use rsnap_capture_core::GlobalRect;
use rsnap_capture_core::Rgb;
use rsnap_capture_core::{HostEvent, RectPoints, WindowRect};

const TICKS: usize = 96;
const START_X: usize = 16;
const Y: u32 = 50;

pub(in crate::macos) fn run() -> Result<()> {
	let mode = env::args().nth(2).unwrap_or_else(|| "quick".to_owned());

	eyre::ensure!(
		matches!(mode.as_str(), "quick" | "live" | "compare" | "producer"),
		"Expected quick, live, compare, or producer"
	);

	Application::new().run(move |cx| {
		NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"))
			.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

		cx.spawn(async move |cx| {
			if let Err(e) = exercise(cx, &mode).await {
				eprintln!("{e:#}");

				process::exit(1);
			}

			let _ = cx.update(|cx| cx.quit());
		})
		.detach();
	});

	Ok(())
}

fn open_overlay(
	cx: &mut AsyncApp,
	mut frame: DesktopFrame,
	quick: bool,
) -> Result<WindowHandle<Overlay>> {
	if !quick {
		frame.native_image = None;
	}

	cx.update(|cx| {
		cx.open_window(
			WindowOptions {
				kind: WindowKind::PopUp,
				window_bounds: Some(WindowBounds::Windowed(Bounds::new(
					gpui::point(gpui::px(40.), gpui::px(80.)),
					gpui::size(gpui::px(WIDTH as f32), gpui::px(HEIGHT as f32)),
				))),
				focus: false,
				show: false,
				is_resizable: false,
				titlebar: None,
				window_background: WindowBackgroundAppearance::Transparent,
				..Default::default()
			},
			|w, cx| {
				cx.new(|cx| {
					let mut overlay = Overlay::new(frame, None, None, w, cx);

					overlay.set_benchmark_source(quick, None);

					overlay
				})
			},
		)
	})
	.map_err(Error::msg)?
	.map_err(Error::msg)
}

fn p95(values: &mut [f64]) -> f64 {
	values.sort_by(f64::total_cmp);

	values
		.get(((values.len() as f64 * 0.95).ceil() as usize).saturating_sub(1))
		.copied()
		.unwrap_or(f64::NAN)
}

fn refresh_rate(native: &NSWindow) -> Result<isize> {
	let hz = native.screen().ok_or_eyre("Missing test display")?.maximumFramesPerSecond();

	eyre::ensure!(hz > 0, "Display has no refresh rate");

	Ok(hz)
}

fn set_fixture_windows(frame: &mut DesktopFrame, id: u32, mode: &str) {
	let monitor = frame.monitor;
	let hover = env::args()
		.skip(4)
		.find(|arg| matches!(arg.as_str(), "--window-hover" | "--window-boundary"));

	if let Some(hover) = hover {
		let offset = if hover == "--window-boundary" { 76 } else { 8 };

		frame.windows.push(WindowRect {
			window_id: Some(id),
			x: i64::from(monitor.origin.x) + offset,
			y: i64::from(monitor.origin.y) + 8,
			width: i64::from(monitor.width) * 3 / 4,
			height: i64::from(monitor.height) * 3 / 4,
		});
	} else if mode != "compare" {
		frame.windows.push(WindowRect { window_id: Some(1), x: 8, y: 8, width: 300, height: 260 });
	}
}

fn present_overlay(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
) -> Result<Retained<NSWindow>> {
	let (native, layer) = overlay
		.update(cx, |_, w, _| {
			let view = platform::native_view(w)?;

			Some((view.window()?, view.layer()?))
		})
		.map_err(Error::msg)?
		.ok_or_eyre("Missing overlay surface")?;

	native.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
	native.setLevel(NSNormalWindowLevel);
	native.setIgnoresMouseEvents(true);
	native.setHidesOnDeactivate(false);
	native.setHasShadow(false);
	native.orderBack(None);
	overlay.update(cx, |v, w, cx| v.present(w, cx)).map_err(Error::msg)?;
	layer.setNeedsDisplay();
	layer.displayIfNeeded();

	Ok(native)
}

fn verify_sampler(
	cx: &AsyncApp,
	overlay: WindowHandle<Overlay>,
	quick: bool,
	loupe: bool,
	initial_pixels: &ScreenPixels,
	scale: f32,
) -> Result<()> {
	let (visible, color, magnified) =
		overlay.read_with(cx, |v, _| v.benchmark_hud()).map_err(Error::msg)?;

	if quick {
		eyre::ensure!(
			!visible && color.is_none() && !magnified,
			"Quick Screenshot exposed its sampler"
		);
	} else {
		let x =
			((START_X as f64 + 2. * (TICKS - 1) as f64 + 0.5) * f64::from(scale)).floor() as u32;
		let y = ((f64::from(Y) + 0.5) * f64::from(scale)).floor() as u32;
		let pixel = initial_pixels
			.crop(RectPoints::new(x, y, 1, 1))
			.ok_or_eyre("Missing reference pixel")?
			.into_image()[(0, 0)];
		let expected = Rgb::new(pixel[0], pixel[1], pixel[2]);

		eyre::ensure!(
			visible && color == Some(expected) && magnified == loupe,
			"HUD {color:?} differs from source {expected:?}"
		);

		println!("verified_displayed_color={} loupe={loupe}", expected.hex_upper());
	}

	Ok(())
}

async fn exercise(cx: &mut AsyncApp, mode: &str) -> Result<()> {
	let (_fixture, source) = window_test::open_fixture(cx)?;
	let ex = cx.background_executor().clone();
	let screen =
		source.screen().ok_or_eyre("No active display for the background test window")?.frame();

	source
		.setFrameTopLeftPoint(NSPoint::new(screen.origin.x, screen.origin.y + screen.size.height));
	ex.timer(Duration::from_millis(100)).await;

	let source_capture = Source::new(source.windowNumber() as u32).await?;
	let mut frame = source_capture.snapshot().await?;
	let monitor = frame.monitor;

	set_fixture_windows(&mut frame, source.windowNumber() as u32, mode);

	let initial_pixels = frame.pixels.take().ok_or_eyre("Missing fixture pixels")?;
	let moving_source = mode == "producer"
		|| (mode == "compare" && env::args().skip(4).any(|arg| arg == "--live-source"));
	let _source_marker = moving_source.then(|| reference::install(&source)).transpose()?;
	let feed =
		if mode == "live" || moving_source { Some(source_capture.stream().await?) } else { None };
	let source_output = feed.as_ref().filter(|_| moving_source).map(LiveFeed::latest);

	source_capture.verify_trace(&initial_pixels, feed.as_ref())?;

	let quick = mode == "quick";
	let overlay = open_overlay(cx, frame, quick)?;
	let native = present_overlay(cx, overlay)?;

	ex.timer(Duration::from_millis(80)).await;
	// A move can arrive before ScreenCaptureKit delivers the first sample.
	overlay
		.update(cx, |v, w, cx| {
			v.pointer_event(gpui::point(gpui::px(12.), gpui::px(50.)), Phase::Move, w, cx)
		})
		.map_err(Error::msg)?;
	ex.timer(Duration::from_millis(25)).await;
	overlay
		.update(cx, |v, _, cx| {
			v.set_benchmark_source(quick, feed);
			v.benchmark_first_sample(initial_pixels.clone(), cx);
		})
		.map_err(Error::msg)?;
	ex.timer(Duration::from_millis(600)).await;

	if mode == "producer" {
		let hz: u32 = env::args().nth(3).ok_or_eyre("Missing producer Hz")?.parse()?;
		eyre::ensure!(hz > 0, "Producer Hz must be positive");
		let source = source_output.as_ref().expect("producer live source");
		let before = source.received();
		measure_producer(cx, overlay, hz).await?;
		let frames = source.received() - before;
		eyre::ensure!(frames > 1, "Live source stopped updating");
		eyre::ensure!(
			!NSRunningApplication::currentApplication().isActive() && !native.isKeyWindow(),
			"Benchmark took focus"
		);
		println!("live_source_frames={frames} display_hz={}", refresh_rate(&native)?);
		return Ok(());
	}

	let recorder = Recorder::start(native.windowNumber() as u32, mode == "compare")
		.await
		.map_err(Error::msg)?;

	if mode == "compare" {
		let started = Instant::now();
		let first = source_output.as_ref().map_or(0, |source| source.received());
		let input = env::args()
			.skip(4)
			.any(|v| v == "--appkit-input")
			.then(|| Replay::new(cx, overlay, monitor))
			.transpose()?;

		compare::run(
			cx,
			overlay,
			&native,
			&recorder,
			&initial_pixels,
			source_output.as_deref(),
			input.as_ref(),
		)
		.await?;

		if let Some(source) = source_output {
			let count = source.received() - first;

			eyre::ensure!(count > 1, "Live source stopped updating");

			println!("live_source_frames={count} elapsed_s={:.3}", started.elapsed().as_secs_f64());
		}

		return Ok(());
	}

	let _live_watcher =
		overlay.update(cx, |v, w, cx| v.benchmark_live_watcher(w, cx)).map_err(Error::msg)?;
	let period = Duration::from_secs_f64(1. / refresh_rate(&native)? as f64);

	for &loupe in if quick { &[false][..] } else { &[false, true][..] } {
		if quick || loupe {
			overlay
				.update(cx, |v, w, cx| v.dispatch(HostEvent::ToggleLoupe, w, cx))
				.map_err(Error::msg)?;
		}

		measure(cx, overlay, period, &recorder, mode, loupe).await?;
		verify_sampler(cx, overlay, quick, loupe, &initial_pixels, monitor.scale_factor())?;

		if let Some(dir) = env::args_os().nth(3) {
			fs::create_dir_all(&dir)?;

			let image = recorder
				.snapshot(MONITOR)
				.await
				.map_err(Error::msg)?
				.crop(GlobalRect::new(0, 0, WIDTH, HEIGHT))
				.ok_or_eyre("Missing overlay image")?
				.into_image();

			image.save(
				Path::new(&dir).join(format!("{mode}-{}.png", if loupe { "loupe" } else { "hud" })),
			)?;
		}

		eyre::ensure!(
			!NSRunningApplication::currentApplication().isActive() && !native.isKeyWindow(),
			"Benchmark took focus"
		);
	}

	Ok(())
}

// Drive the production update and CA flush on a fixed schedule, independently of
// the panel's display link. These timings describe submission, not presentation.
async fn measure_producer(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	hz: u32,
) -> Result<()> {
	overlay.update(cx, |v, w, cx| v.dispatch(HostEvent::ToggleLoupe, w, cx)).map_err(Error::msg)?;
	let clock = cx.background_executor().clone();
	let period = Duration::from_secs_f64(1. / f64::from(hz));
	let start = Instant::now() + Duration::from_millis(50);
	let mut work = Vec::new();
	let mut missed = 0;
	let mut over_budget = 0;
	for step in 0..(4 * compare::POSITIONS) {
		let due = start + period * step as u32;
		clock.timer(due.saturating_duration_since(Instant::now())).await;
		let x = compare::FIRST + (step % compare::POSITIONS) as i32;
		let point = gpui::point(gpui::px(x as f32 + 0.5), gpui::px(compare::TRACE_Y));
		let began = Instant::now();
		overlay.update(cx, |v, w, cx| v.benchmark_submit(point, w, cx)).map_err(Error::msg)?;
		let end = Instant::now();
		let cost = end - began;
		work.push(cost.as_secs_f64() * 1_000.);
		over_budget += usize::from(cost > period);
		missed += usize::from(end > due + period);
	}
	let (hud, color, loupe) =
		overlay.read_with(cx, |v, _| v.benchmark_hud()).map_err(Error::msg)?;
	eyre::ensure!(hud && color.is_some() && loupe, "Missing expanded sampler");
	println!(
		"producer_hz={hz} frames={} submit_p95_ms={:.3} max_ms={:.3} work_over_budget={over_budget} missed_deadlines={missed}",
		work.len(),
		p95(&mut work),
		work.last().unwrap()
	);
	Ok(())
}

async fn measure(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	period: Duration,
	recorder: &Recorder,
	mode: &str,
	loupe: bool,
) -> Result<()> {
	while recorder.frames.try_recv().is_ok() {}

	let start = Instant::now() + Duration::from_millis(20);
	let rx = recorder.frames.clone();
	let (done, stop) = mpsc::channel();
	let observer = thread::spawn(move || {
		let mut seen = Vec::new();

		while matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
			while let Ok((_, frame)) = rx.try_recv() {
				let at = Instant::now();
				let Some(row) = frame.crop(RectPoints::new(0, Y, 220, 1)) else { continue };
				let im = row.into_image();
				let brightest = im
					.enumerate_pixels()
					.filter(|(_, _, p)| p[0] > 195 && p[1] > 225 && p[2] > 235)
					.map(|(x, _, _)| x)
					.collect::<Vec<_>>();

				if let (Some(a), Some(b)) = (brightest.first(), brightest.last())
					&& b - a <= 5
				{
					let x = (a + b).div_ceil(2);

					if seen.last().is_none_or(|(old, _)| *old != x) {
						seen.push((x, at));
					}
				}
			}

			thread::sleep(Duration::from_millis(1));
		}

		seen
	});
	let ex = cx.background_executor().clone();
	let mut times = Vec::new();
	let mut handlers = Vec::new();

	for i in 0..TICKS {
		let target = start + period * i as u32;

		ex.timer(target.saturating_duration_since(Instant::now())).await;

		let now = Instant::now();

		times.push(now);

		let x = (START_X + i * 2) as f32 + 0.5;

		overlay
			.update(cx, |v, w, cx| {
				v.pointer_event(
					gpui::point(gpui::px(x), gpui::px(Y as f32 + 0.5)),
					Phase::Move,
					w,
					cx,
				)
			})
			.map_err(Error::msg)?;
		handlers.push(now.elapsed().as_secs_f64() * 1_000.);
	}

	ex.timer(Duration::from_millis(130)).await;
	done.send(())?;

	let observed = observer.join().map_err(|_| eyre::eyre!("Observer stopped"))?;
	let mut delays = Vec::new();
	let mut intervals = Vec::new();
	let mut last = None;

	for (x, t) in &observed {
		let i = (*x as usize).saturating_sub(START_X) / 2;

		if i >= TICKS || *t < times[i] || *x < START_X as u32 {
			continue;
		}

		delays.push((*t - times[i]).as_secs_f64() * 1_000.);

		if let Some(prev) = last {
			let dt: Duration = *t - prev;

			intervals.push(dt.as_secs_f64() * 1_000.);
		}

		last = Some(*t);
	}

	println!(
		"mode={mode} loupe={loupe} sent={TICKS} observed={} input_ms_p95={:.3} observed_gap_ms_p95={:.3} input_to_observed_ms_p95={:.3}",
		delays.len(),
		p95(&mut handlers),
		p95(&mut intervals),
		p95(&mut delays)
	);

	eyre::ensure!(delays.len() >= 3, "Could not track the rendered halo");

	Ok(())
}
