//! Measure production pointer handling and the pixels presented in a background window.
mod compare;
mod host_cpu;
mod input;
mod reference;
mod regions;
mod source;
mod startup;

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::{
	env, process, thread,
	time::{Duration, Instant},
};

use color_eyre::eyre::{self, OptionExt as _, Result};
use gpui::Pixels;
use gpui::Point;
use gpui::WindowKind;
use gpui::{
	AppContext as _, AsyncApp, Bounds, WindowBackgroundAppearance, WindowBounds, WindowHandle,
	WindowOptions,
};
use objc2::Message;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSColor;
use objc2_app_kit::NSWindow;
use objc2_app_kit::{
	NSApplication, NSApplicationActivationPolicy, NSRunningApplication, NSWindowStyleMask,
};
use objc2_core_foundation::CGPoint;
use objc2_foundation::NSPoint;
use objc2_quartz_core::CALayer;

use crate::macos::capture::StreamPurpose;
use crate::macos::material::window_test::bench::source::Source;
use crate::macos::material::window_test::{self, HEIGHT, MONITOR, WIDTH, record::Recorder};
use crate::macos::selection;
use crate::macos::stream::{Latest, ScreenPixels};
use crate::macos::{
	capture::DesktopFrame,
	overlay::{Overlay, Phase},
	platform,
	stream::LiveFeed,
};
use compare::FIRST;
use compare::POSITIONS;
use compare::TRACE_Y;
use compare::composition;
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
		matches!(
			mode.as_str(),
			"quick" | "live" | "compare" | "producer" | "startup" | "regions" | "composition"
		),
		"Expected quick, live, compare, producer, startup, regions, or composition"
	);

	gpui_platform::application().run(move |cx| {
		NSApplication::sharedApplication(MainThreadMarker::new().expect("main thread"))
			.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

		cx.spawn(async move |cx| {
			if let Err(e) = exercise(cx, &mode).await {
				eprintln!("{e:#}");

				process::exit(1);
			}

			cx.update(|cx| cx.quit());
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
		let display_sized = env::args().nth(2).as_deref() == Some("startup")
			&& env::args().any(|arg| arg == "--display-sized")
			&& env::args().any(|arg| arg == "--behind-desktop");
		let (origin, width, height) = if display_sized {
			(Default::default(), frame.monitor.width, frame.monitor.height)
		} else {
			(gpui::point(gpui::px(40.), gpui::px(80.)), WIDTH, HEIGHT)
		};
		let display_id = cx
			.displays()
			.into_iter()
			.find(|d| u64::from(d.id()) == u64::from(frame.monitor.id))
			.ok_or_else(|| std::io::Error::other("The test display disconnected"))?
			.id();

		cx.open_window(
			WindowOptions {
				kind: WindowKind::PopUp,
				display_id: Some(display_id),
				window_bounds: Some(WindowBounds::Windowed(Bounds::new(
					origin,
					gpui::size(gpui::px(width as f32), gpui::px(height as f32)),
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
					let mut overlay = Overlay::new(frame, quick, None, w, cx);

					overlay.set_benchmark_source(quick, None);

					overlay
				})
			},
		)
	})
	.map_err(color_eyre::eyre::Error::msg)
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
	start_samples: bool,
) -> Result<(Retained<NSWindow>, Point<Pixels>)> {
	let (native, surface, layer) = overlay
		.update(cx, |v, w, cx| {
			if start_samples {
				v.start_live_samples(StreamPurpose::Pointer(None), w, cx);
			}

			let view = platform::native_view(w)?;

			Some((view.window()?, Message::retain(view), view.layer()?))
		})
		.map_err(color_eyre::eyre::Error::msg)?
		.ok_or_eyre("Missing overlay surface")?;

	native.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);

	window_test::set_test_level(&native);

	if env::args().any(|arg| arg == "--behind-desktop")
		&& env::args().any(|arg| arg == "--display-sized")
	{
		platform::size_overlay(&native, &surface);
	}

	native.setIgnoresMouseEvents(true);
	native.setHidesOnDeactivate(false);
	native.setHasShadow(false);
	native.orderBack(None);

	let first = overlay
		.update(cx, |v, w, cx| {
			v.present(w, cx);

			v.benchmark_initial_pointer()
		})
		.map_err(color_eyre::eyre::Error::msg)?
		.ok_or_eyre("Initial HUD and window highlight do not match the pointer")?;

	layer.setNeedsDisplay();
	layer.displayIfNeeded();

	Ok((native, first))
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
		overlay.read_with(cx, |v, _| v.benchmark_hud()).map_err(color_eyre::eyre::Error::msg)?;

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

		let drawn = overlay
			.read_with(cx, |v, _| v.benchmark_rendered_color())
			.map_err(color_eyre::eyre::Error::msg)?;

		eyre::ensure!(
			drawn == Some(expected),
			"Drawn HUD sample {drawn:?} differs from {expected:?}"
		);

		println!("verified_displayed_color={} loupe={loupe}", expected.hex_upper());
	}

	Ok(())
}

// Read a fixed crop of the private window, including when it spans the entire display.
async fn motion_recorder(id: u32, native_resolution: bool) -> Result<Recorder> {
	if env::args().any(|arg| arg == "--behind-desktop") {
		Source::new(id)
			.await?
			.observe_window(Some((WIDTH, HEIGHT)))
			.await
			.map_err(color_eyre::eyre::Error::msg)
	} else {
		Recorder::start(id, native_resolution).await.map_err(color_eyre::eyre::Error::msg)
	}
}

async fn exercise(cx: &mut AsyncApp, mode: &str) -> Result<()> {
	if mode == "startup" {
		return startup::run(cx).await;
	}

	let (_fixture, source) = window_test::open_fixture(cx)?;

	if mode == "regions" {
		return check_regions(cx, &source).await;
	}

	let source_capture = fixture_capture(cx, &source).await?;
	let mut frame = source_capture.snapshot().await?;
	let monitor = frame.monitor;

	set_fixture_windows(&mut frame, source.windowNumber() as u32, mode);

	let initial_pixels = frame.pixels.take().ok_or_eyre("Missing fixture pixels")?;
	let quick = mode == "quick"
		|| matches!(mode, "compare" | "producer") && env::args().skip(4).any(|s| s == "--quick");
	let moving_source = mode == "producer" && !quick
		|| (mode == "compare" && env::args().skip(4).any(|arg| arg == "--live-source"));
	let _source_marker = moving_source.then(|| reference::install(&source)).transpose()?;
	let still_source = mode == "compare" && env::args().any(|s| s == "--still-source");
	let feed = if mode == "live" || moving_source || still_source {
		Some(sampler_feed(&source_capture, mode).await?)
	} else {
		None
	};
	let source_output = feed.as_ref().map(LiveFeed::latest);

	source_capture.verify_trace(&initial_pixels, feed.as_ref())?;

	eyre::ensure!(
		!quick || !(moving_source || still_source),
		"Quick Screenshot uses a static source"
	);

	let overlay = open_overlay(cx, frame, quick)?;
	let (native, _) = present_overlay(cx, overlay, false)?;

	prepare_sampler(cx, overlay, quick, feed, &initial_pixels).await?;

	if mode == "composition" {
		let _source_clock = reference::install(&source)?;
		let input = Replay::new(cx, overlay, monitor)?;

		return composition::run(cx, overlay, &native, &source_capture, &input).await;
	}
	if mode == "producer" {
		return check_producer(cx, overlay, &native, quick, source_output.as_deref()).await;
	}

	let recorder = motion_recorder(native.windowNumber() as u32, mode == "compare").await?;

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

			eyre::ensure!(!moving_source || count > 1, "Live source stopped updating");

			println!("live_source_frames={count} elapsed_s={:.3}", started.elapsed().as_secs_f64());
		}

		return Ok(());
	}

	let _live_watcher = overlay
		.update(cx, |v, w, cx| v.benchmark_live_watcher(w, cx))
		.map_err(color_eyre::eyre::Error::msg)?;
	let period = Duration::from_secs_f64(1. / refresh_rate(&native)? as f64);

	for &loupe in if quick { &[false][..] } else { &[false, true][..] } {
		if quick || loupe {
			overlay
				.update(cx, |v, w, cx| v.dispatch(HostEvent::ToggleLoupe, w, cx))
				.map_err(color_eyre::eyre::Error::msg)?;
		}

		measure(cx, overlay, period, &recorder, mode, loupe).await?;
		verify_sampler(cx, overlay, quick, loupe, &initial_pixels, monitor.scale_factor())?;

		if mode == "live" {
			verify_stationary_sample(cx, overlay, &source, period).await?;
		}

		save_preview(cx, overlay, &recorder, mode, loupe, period).await?;

		eyre::ensure!(
			!NSRunningApplication::currentApplication().isActive() && !native.isKeyWindow(),
			"Benchmark took focus"
		);
	}

	Ok(())
}

async fn fixture_capture(cx: &AsyncApp, source: &NSWindow) -> Result<Source> {
	let screen =
		source.screen().ok_or_eyre("No active display for the background test window")?.frame();

	source
		.setFrameTopLeftPoint(NSPoint::new(screen.origin.x, screen.origin.y + screen.size.height));
	cx.background_executor().timer(Duration::from_millis(100)).await;

	Source::new(source.windowNumber() as u32).await
}

async fn sampler_feed(capture: &Source, mode: &str) -> Result<LiveFeed> {
	if mode == "compare" && !env::args().any(|v| v == "--rust-only") {
		return capture.stream().await;
	}

	let start = CGPoint::new(START_X as f64 + 0.5, Y as f64 + 0.5);

	capture.pointer_stream(start).await
}

async fn save_preview(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	recorder: &Recorder,
	mode: &str,
	loupe: bool,
	period: Duration,
) -> Result<()> {
	if let Some(dir) = env::args_os().nth(3) {
		fs::create_dir_all(&dir)?;

		if mode != "quick" && loupe {
			// Show a stripe boundary so the preview reveals the grid size and center cell.
			let point = gpui::point(gpui::px(60.5), gpui::px(TRACE_Y));

			overlay
				.update(cx, |v, w, cx| v.benchmark_submit(point, w, cx))
				.map_err(color_eyre::eyre::Error::msg)?;
			cx.background_executor().timer(period * 3).await;
		}

		let image = recorder
			.snapshot(MONITOR)
			.await
			.map_err(color_eyre::eyre::Error::msg)?
			.crop(GlobalRect::new(0, 0, WIDTH, HEIGHT))
			.ok_or_eyre("Missing overlay image")?
			.into_image();

		image.save(
			Path::new(&dir).join(format!("{mode}-{}.png", if loupe { "loupe" } else { "hud" })),
		)?;
	}

	Ok(())
}

async fn check_regions(cx: &AsyncApp, source: &NSWindow) -> Result<()> {
	let screen = source.screen().ok_or_eyre("Missing fixture display")?.visibleFrame();

	source.setFrameOrigin(NSPoint::new(
		screen.origin.x + (screen.size.width - source.frame().size.width) / 2.,
		screen.origin.y + (screen.size.height - source.frame().size.height) / 2.,
	));
	cx.background_executor().timer(Duration::from_millis(100)).await;

	let capture = Source::new(source.windowNumber() as u32).await?;

	regions::check(cx, &capture, source).await?;

	eyre::ensure!(
		!NSRunningApplication::currentApplication().isActive() && !source.isKeyWindow(),
		"Region fixture took focus"
	);

	Ok(())
}

async fn prepare_sampler(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	quick: bool,
	feed: Option<LiveFeed>,
	initial_pixels: &ScreenPixels,
) -> Result<()> {
	let ex = cx.background_executor().clone();

	ex.timer(Duration::from_millis(80)).await;
	// A move can arrive before ScreenCaptureKit delivers the first sample.
	overlay
		.update(cx, |v, w, cx| {
			v.pointer_event(gpui::point(gpui::px(12.), gpui::px(50.)), Phase::Move, w, cx)
		})
		.map_err(color_eyre::eyre::Error::msg)?;
	ex.timer(Duration::from_millis(25)).await;
	overlay
		.update(cx, |v, _, cx| {
			v.set_benchmark_source(quick, feed);
			v.benchmark_first_sample(initial_pixels.clone(), cx);
		})
		.map_err(color_eyre::eyre::Error::msg)?;
	ex.timer(Duration::from_millis(600)).await;

	Ok(())
}

async fn check_producer(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	native: &NSWindow,
	quick: bool,
	source_output: Option<&Latest>,
) -> Result<()> {
	let hz: u32 = env::args().nth(3).ok_or_eyre("Missing producer Hz")?.parse()?;

	eyre::ensure!(hz > 0, "Producer Hz must be positive");

	let collapsed = env::args().skip(4).any(|s| s == "--collapsed");

	eyre::ensure!(!quick || !collapsed, "Quick Screenshot has no HUD");

	let before = source_output.map_or(0, |s| s.received());
	let _watch = overlay
		.update(cx, |v, w, cx| v.benchmark_live_watcher(w, cx))
		.map_err(color_eyre::eyre::Error::msg)?;

	measure_producer(cx, overlay, hz, quick, !quick && !collapsed).await?;

	let frames = source_output.map_or(0, |s| s.received() - before);

	eyre::ensure!(quick || frames > 1, "Live source stopped updating");
	eyre::ensure!(
		!NSRunningApplication::currentApplication().isActive() && !native.isKeyWindow(),
		"Benchmark took focus"
	);

	println!("live_source_frames={frames} display_hz={}", refresh_rate(native)?);

	Ok(())
}

// Change the fixture under a stationary pointer, then restore the original stripe.
async fn verify_stationary_sample(
	cx: &AsyncApp,
	overlay: WindowHandle<Overlay>,
	source: &NSWindow,
	period: Duration,
) -> Result<()> {
	let color =
		|| overlay.read_with(cx, |v, _| v.benchmark_hud().1).map_err(color_eyre::eyre::Error::msg);
	let original = color()?.ok_or_eyre("Missing initial color")?;
	let root = source.contentView().and_then(|v| v.layer()).ok_or_eyre("Missing source layer")?;
	let stripe = CALayer::layer();
	let x = (START_X + 2 * (TICKS - 1)) as f64;

	stripe.setFrame(selection::rect(x - 5., 0., 11., root.bounds().size.height));
	stripe.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
	stripe.setZPosition(1_000.);

	let wait_for = async |expected: Rgb| -> Result<()> {
		let start = Instant::now();

		while color()? != Some(expected) {
			eyre::ensure!(
				start.elapsed() < Duration::from_secs(1),
				"Stationary sample did not update to {expected:?}"
			);

			cx.background_executor().timer(period).await;
		}

		Ok(())
	};

	root.addSublayer(&stripe);

	wait_for(Rgb::new(0, 0, 0)).await?;

	stripe.removeFromSuperlayer();

	wait_for(original).await
}

// Drive the production update and CA flush on a fixed schedule, independently of
// the panel's display link. These timings describe submission, not presentation.
async fn measure_producer(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	hz: u32,
	quick: bool,
	expanded: bool,
) -> Result<()> {
	if expanded {
		overlay
			.update(cx, |v, w, cx| v.dispatch(HostEvent::ToggleLoupe, w, cx))
			.map_err(color_eyre::eyre::Error::msg)?;
	}

	let clock = cx.background_executor().clone();
	let period = Duration::from_secs_f64(1. / f64::from(hz));
	let start = Instant::now() + Duration::from_millis(50);
	let mut work = Vec::new();
	let mut preparation = Vec::new();
	let mut flush = Vec::new();
	let mut wake = Vec::new();
	let mut late = Vec::new();
	let mut missed = 0;
	let mut over_budget = 0;
	let cpu = host_cpu::ticks();

	for step in 0..(4 * POSITIONS) {
		let due = start + period * step as u32;

		clock.timer(due.saturating_duration_since(Instant::now())).await;

		let x = FIRST + (step % POSITIONS) as i32;
		let point = gpui::point(gpui::px(x as f32 + 0.5), gpui::px(TRACE_Y));
		let began = Instant::now();
		let ready = overlay
			.update(cx, |v, w, cx| v.benchmark_submit(point, w, cx))
			.map_err(color_eyre::eyre::Error::msg)?;
		let end = Instant::now();
		let prepare_ms = (ready - began).as_secs_f64() * 1_000.;
		let wake_ms = began.saturating_duration_since(due).as_secs_f64() * 1_000.;
		let flush_ms = (end - ready).as_secs_f64() * 1_000.;

		preparation.push(prepare_ms);
		wake.push(wake_ms);
		flush.push(flush_ms);

		let cost = end - began;

		work.push(cost.as_secs_f64() * 1_000.);

		over_budget += usize::from(cost > period);

		if end > due + period {
			missed += 1;

			late.push((step, wake_ms, prepare_ms, flush_ms));
		}
	}

	let idle = host_cpu::idle_percent_since(cpu);

	for (step, wake, prepare, flush) in late {
		println!("late_step={step} wake_ms={wake:.3} prepare_ms={prepare:.3} flush_ms={flush:.3}");
	}

	let (hud, color, loupe) =
		overlay.read_with(cx, |v, _| v.benchmark_hud()).map_err(color_eyre::eyre::Error::msg)?;

	eyre::ensure!(
		hud != quick && color.is_some() != quick && loupe == expanded,
		"Unexpected sampler state"
	);

	let mode = if quick {
		"quick"
	} else if expanded {
		"expanded"
	} else {
		"collapsed"
	};

	println!(
		"mode={mode} producer_hz={hz} frames={} prepare_p95_ms={:.3} flush_return_p95_ms={:.3} wake_p95_ms={:.3} submit_p95_ms={:.3} max_ms={:.3} work_over_budget={over_budget} missed_deadlines={missed} host_idle_pct={idle}",
		work.len(),
		p95(&mut preparation),
		p95(&mut flush),
		p95(&mut wake),
		p95(&mut work),
		work.last().expect("producer replay contains pointer positions")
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
			.map_err(color_eyre::eyre::Error::msg)?;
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
