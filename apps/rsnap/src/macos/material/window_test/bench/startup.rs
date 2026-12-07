//! Drive the normal capture command from its first frame in a background window.
use std::io::Write as _;
use std::mem;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::{
	env,
	fs::{self, File},
	path::PathBuf,
	time::Duration,
};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use gpui::AsyncApp;
use objc2::MainThreadMarker;
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGPreflightScreenCaptureAccess};
use objc2_quartz_core::CACurrentMediaTime;

use crate::macos::material::window_test::bench::compare::TRACE_Y;
use crate::macos::material::window_test::bench::{self, input::Replay};
use crate::macos::material::window_test::record::Recorder;
use crate::macos::platform::hover;
use crate::macos::{
	capture::{self, StreamPurpose},
	material::window_test::WIDTH,
	overlay::display_clock,
};
use rsnap_capture_core::HostEvent;

const INITIAL_X: i32 = 16;

pub(super) async fn run(cx: &mut AsyncApp) -> Result<()> {
	let dir = PathBuf::from(env::args_os().nth(3).ok_or_eyre("Missing startup output directory")?);

	fs::create_dir_all(&dir)?;

	let expanded = env::args().any(|arg| arg == "--expanded");
	let clock = cx.background_executor().clone();
	let mtm = MainThreadMarker::new().ok_or_eyre("Missing app main thread")?;
	let runs = if env::args().any(|arg| arg == "--first-only") { 1 } else { 3 };

	// Compare the first shortcut in an idle process separately from an immediate launch.
	if env::args().any(|arg| arg == "--settled") {
		clock.timer(Duration::from_millis(750)).await;
	}

	for run in 0..runs {
		measure_startup(cx, &dir, mtm, expanded, run).await?;

		clock.timer(Duration::from_millis(150)).await;
	}

	Ok(())
}

fn write_motion_trace(
	dir: &Path,
	run: usize,
	scale: f64,
	inputs: Vec<(usize, i32, f64)>,
	observed: &[(f64, i32)],
) -> Result<()> {
	let last_x = inputs.last().expect("startup trajectory").1;

	eyre::ensure!(
		observed
			.last()
			.is_some_and(|(_, x)| { (*x as f64 / scale - (f64::from(last_x) + 0.5)).abs() <= 1. }),
		"Startup recording did not reach the final pointer position"
	);
	eyre::ensure!(
		observed.windows(2).any(|pair| pair[0].1 >= 0 && pair[1].1 >= 0 && pair[0].1 != pair[1].1),
		"Startup recording did not show pointer motion"
	);

	let mut events = File::create(dir.join(format!("input-{run}.csv")))?;

	writeln!(events, "step,x,posted")?;

	for (step, x, t) in inputs {
		writeln!(events, "{step},{x},{t:.9}")?;
	}

	let mut visible = File::create(dir.join(format!("frames-{run}.csv")))?;

	writeln!(visible, "display_time,marker_pixel_x")?;

	for &(t, x) in observed {
		writeln!(visible, "{t:.9},{x}")?;
	}

	Ok(())
}

async fn measure_startup(
	cx: &mut AsyncApp,
	dir: &Path,
	mtm: MainThreadMarker,
	expanded: bool,
	run: usize,
) -> Result<()> {
	let clock = cx.background_executor().clone();
	let start = CACurrentMediaTime();

	eyre::ensure!(CGPreflightScreenCaptureAccess(), "Screen Recording unavailable");

	let (frame, prepare) = capture::begin_selection(false, mtm).map_err(Error::msg)?;
	let monitor = frame.monitor;
	let metadata = CACurrentMediaTime();
	let overlay = bench::open_overlay(cx, frame, false)?;
	let opened = CACurrentMediaTime();
	// Replay moves its own pointer. Its first crop must follow that same input device.
	let seed = CGPoint::new(f64::from(INITIAL_X) + 0.5, f64::from(TRACE_Y));

	overlay
		.update(cx, |v, w, cx| v.start_live_samples(StreamPurpose::Pointer(Some(seed)), w, cx))
		.map_err(Error::msg)?;

	let frame = prepare.await.map_err(Error::msg)?;
	let ready = CACurrentMediaTime();

	overlay.update(cx, |v, _, _| v.prepare_selection(frame, None)).map_err(Error::msg)?;

	let before = CGEvent::location(CGEvent::new(None).as_deref());
	let (native, first) = bench::present_overlay(cx, overlay, false)?;
	let attached = CACurrentMediaTime();
	let point = hover::position(&native, monitor);

	if before == CGEvent::location(CGEvent::new(None).as_deref()) {
		eyre::ensure!(first == point, "The first halo used a stale pointer position");
	}

	let output = Arc::new(Mutex::new(Vec::<(f64, i32)>::new()));
	let frames = output.clone();
	let id = native.windowNumber() as u32;
	let recording = cx.spawn(async move |_| record_markers(id, frames).await);
	let input = Replay::new(cx, overlay, monitor)?;

	display_clock::start_trace();

	overlay
		.update(cx, |v, w, cx| {
			v.benchmark_marks();

			if expanded {
				v.dispatch(HostEvent::ToggleLoupe, w, cx);
			}
		})
		.map_err(Error::msg)?;

	let hz = super::refresh_rate(&native)? as usize;
	let rate = 2 * hz;
	let motion = CACurrentMediaTime();
	let send = input.independent_sender();
	let emitter = clock.spawn(async move {
		let mut inputs = Vec::with_capacity(3 * rate);

		for step in 0..3 * rate {
			let due = motion + step as f64 / rate as f64;

			thread::sleep(Duration::from_secs_f64((due - CACurrentMediaTime()).max(0.)));

			let x = INITIAL_X + (step % 120) as i32;

			inputs.push((step, x, send(x)?));
		}

		Ok::<_, Error>(inputs)
	});
	let mut first_color = None;

	while CACurrentMediaTime() < motion + 3. && first_color.is_none() {
		clock.timer(Duration::from_millis(4)).await;

		if overlay.read_with(cx, |v, _| v.benchmark_hud().1.is_some()).map_err(Error::msg)? {
			first_color = Some(CACurrentMediaTime());
		}
	}

	let inputs = emitter.await?;

	clock.timer(Duration::from_millis(60)).await;

	let recorder = recording.await?;

	eyre::ensure!(
		!native.isKeyWindow() && !NSRunningApplication::currentApplication().isActive(),
		"Startup test took focus"
	);

	display_clock::write_trace(dir.join(format!("updates-{run}.csv")).as_os_str())?;

	drop(recorder);
	drop(input);

	let observed = mem::take(&mut *output.lock().expect("startup frame observer"));
	let scale = native.backingScaleFactor();

	write_motion_trace(dir, run, scale, inputs, &observed)?;

	let first_color = first_color.ok_or_eyre("No live color in three seconds")?;
	let initial_halo_to_replay_pt =
		(f64::from(f32::from(first.x)) - seed.x).hypot(f64::from(f32::from(first.y)) - seed.y);

	println!(
		"run={run} command={start:.9} metadata={metadata:.9} opened={opened:.9} targets_ready={ready:.9} attached={attached:.9} motion={motion:.9} first_color={first_color:.9} initial_halo_to_replay_pt={initial_halo_to_replay_pt:.2} hz={hz} scale={}",
		native.backingScaleFactor()
	);

	overlay.update(cx, |_, w, _| w.remove_window()).map_err(Error::msg)?;

	Ok(())
}

async fn record_markers(id: u32, frames: Arc<Mutex<Vec<(f64, i32)>>>) -> Result<Recorder> {
	let rec = bench::motion_recorder(id, true).await?;

	rec.observe(move |at, pixels| {
		let x = pixels
			.with_pixels(|p| {
				let scale = (p.width / WIDTH) as usize;
				let y = 49 * scale;
				let row =
					p.bytes.get(y * p.bytes_per_row..y * p.bytes_per_row + p.width as usize * 4)?;

				row.as_chunks::<4>()
					.0
					.iter()
					.position(|&[b, g, r, _]| r >= 240 && g <= 16 && b >= 240)
					.map(|x| x as i32)
			})
			.flatten()
			.unwrap_or(-1);

		frames.lock().expect("startup frame observer").push((at, x));
	});

	Ok(rec)
}
