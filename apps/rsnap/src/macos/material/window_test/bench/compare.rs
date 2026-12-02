//! Replay the same logical pointer events through both hosts in one WindowServer surface.
use std::mem;
use std::{
	array,
	path::Path,
	sync::{Arc, Mutex},
};
use std::{
	env,
	fmt::Write as _,
	fs,
	path::PathBuf,
	time::{Duration, Instant},
};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use gpui::{AsyncApp, WindowHandle};
use objc2::runtime::AnyClass;
use objc2_app_kit::{NSRunningApplication, NSWindow};
use objc2_quartz_core::CACurrentMediaTime;

use crate::macos::material::window_test::WIDTH;
use crate::macos::material::window_test::bench::{input::Replay, reference, source::Source};
use crate::macos::overlay::display_clock;
use crate::macos::{
	material::window_test::record::Recorder,
	overlay::{Overlay, Phase},
	platform,
	stream::{Latest, ScreenPixels},
};
use rsnap_capture_core::HostEvent;
use rsnap_capture_core::RectPoints;

pub(super) const POSITIONS: usize = 120;
pub(super) const FIRST: i32 = 16;
pub(super) const TRACE_Y: f32 = 50.5;

const STEPS: usize = POSITIONS * 4;

enum Observation {
	Calibration(Option<ScreenPixels>),
	Track([Option<(i32, usize)>; 3], Vec<(f64, [i32; 3], Option<usize>)>),
}

pub(super) async fn run(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	native: &NSWindow,
	recorder: &Recorder,
	pixels: &ScreenPixels,
	source: Option<&Latest>,
	input: Option<&Replay>,
) -> Result<()> {
	let (swift, rust_only) = legacy_host()?;
	let dir = PathBuf::from(env::args_os().nth(3).ok_or_eyre("Missing report directory")?);

	fs::create_dir_all(&dir)?;

	overlay.update(cx, |v, _, _| v.benchmark_marks()).map_err(Error::msg)?;

	let period = trace_period(native, &dir)?;
	let reference = env::args().skip(4).any(|arg| arg == "--reference");
	let expanded_only = env::args().skip(4).any(|arg| arg == "--expanded-only");
	let _track = reference.then(|| reference::install(native)).transpose()?;
	let capture = observe_window(recorder, reference);
	let display_recorder = display_witness(native.windowNumber() as u32).await?;
	let witness = display_recorder.as_ref().map(|rec| observe_window(rec, false));
	let mut report = String::from("round,host,expanded,step,handler_us,input_ms,host_seconds,x\n");
	let mut visual = String::from("round,host,expanded,display_time,halo_x,hud_x,loupe_x\n");
	let mut display_pixels = visual.clone();
	let mut ticks = String::from(
		"round,host,expanded,began,target,ready,completed,pointer_x,applied,moved,received\n",
	);
	let mut clocks = String::from("round,host,expanded,display_time,reference_x\n");
	let mut controls = String::from("round,scene,start,end,display_time,reference_x\n");
	let mut rust_expanded = false;

	for (round, legacy) in
		[true, false, false, true, false, true, true, false].into_iter().enumerate()
	{
		if legacy && rust_only {
			continue;
		}

		let swift = if legacy { swift } else { None };
		let host = if legacy { "swift" } else { "rust" };
		let _live_watcher = if legacy {
			None
		} else {
			overlay.update(cx, |v, w, cx| v.benchmark_live_watcher(w, cx)).map_err(Error::msg)?
		};

		if let Some(swift) = swift {
			mount_legacy(cx, overlay, swift, pixels)?;
		}

		for &expanded in if expanded_only { &[true][..] } else { &[false, true][..] } {
			if let Some(swift) = swift {
				let _: () = unsafe { objc2::msg_send![swift, expanded:expanded] };
			} else if rust_expanded != expanded {
				overlay
					.update(cx, |v, w, cx| v.dispatch(HostEvent::ToggleLoupe, w, cx))
					.map_err(Error::msg)?;

				rust_expanded = expanded;
			}

			let drive = |cx: &mut AsyncApp, x| match input {
				Some(input) => input.post(f64::from(x) + 0.5, f64::from(TRACE_Y)),
				None => drive(cx, overlay, swift, source, x),
			};

			drive(cx, FIRST - 2)?;

			cx.background_executor().timer(Duration::from_millis(180)).await;

			begin_observation(&capture, &dir, host, expanded)?;

			if let Some(witness) = &witness {
				begin_observation(witness, &dir, host, expanded)?;
			}

			display_clock::start_trace();

			let trial = format!("{round},{host},{expanded}");

			replay(cx, drive, period, &trial, &mut report).await?;

			cx.background_executor().timer(Duration::from_millis(95)).await;

			save_frames(&capture, &trial, expanded, &mut visual, reference.then_some(&mut clocks))?;

			if let Some(witness) = &witness {
				save_frames(witness, &trial, expanded, &mut display_pixels, None)?;
			}

			save_ticks(&mut ticks, &trial)?;

			if reference && !legacy && expanded {
				measure_controls(cx, native, &capture, round, &mut controls).await?;
			}

			eyre::ensure!(
				!NSRunningApplication::currentApplication().isActive() && !native.isKeyWindow(),
				"Window took focus"
			);

			println!(
				"window={} round={round} host={host} expanded={expanded} background=true",
				native.windowNumber()
			);
		}

		if let Some(swift) = swift {
			let _: () = unsafe { objc2::msg_send![swift, unmount] };
		}
	}

	fs::write(dir.join("input.csv"), report)?;
	fs::write(dir.join("presented.csv"), visual)?;
	fs::write(dir.join("ticks.csv"), ticks)?;

	if witness.is_some() {
		fs::write(dir.join("display-witness.csv"), display_pixels)?;
	}
	if reference {
		fs::write(dir.join("reference.csv"), clocks)?;
		fs::write(dir.join("control.csv"), controls)?;
	}

	Ok(())
}

fn legacy_host() -> Result<(Option<&'static AnyClass>, bool)> {
	let swift = AnyClass::get(c"RsnapLegacyBenchmark");
	let rust_only = env::args().skip(4).any(|arg| {
		matches!(
			arg.as_str(),
			"--rust-only" | "--appkit-input" | "--window-hover" | "--window-boundary"
		)
	});

	eyre::ensure!(
		rust_only || swift.is_some(),
		"Load the tagged Swift fixture or select --rust-only"
	);

	Ok((swift, rust_only))
}

fn mount_legacy(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	swift: &AnyClass,
	pixels: &ScreenPixels,
) -> Result<()> {
	overlay
		.update(cx, |_, w, _| {
			let metal = platform::native_view(w).expect("Metal view");
			let parent = unsafe { metal.superview() }.expect("native overlay container");
			let _: () = unsafe { objc2::msg_send![swift, mount:&*parent, buffer:&*pixels.0] };
		})
		.map_err(Error::msg)
}

fn save_ticks(ticks: &mut String, trial: &str) -> Result<()> {
	for tick in display_clock::finish_trace() {
		writeln!(
			ticks,
			"{trial},{:.9},{},{:.9},{:.9},{},{:.9},{},{:.9}",
			tick.began,
			tick.target.map(|t| format!("{t:.9}")).unwrap_or_default(),
			tick.ready,
			tick.completed,
			tick.pointer_x,
			tick.applied,
			tick.moved,
			tick.received
		)?;
	}

	Ok(())
}

fn begin_observation(
	capture: &Mutex<Observation>,
	dir: &Path,
	host: &str,
	expanded: bool,
) -> Result<()> {
	let mut capture = capture.lock().expect("window observer");
	let Observation::Calibration(Some(frame)) = &*capture else {
		eyre::bail!("No window calibration frame");
	};
	let anchors = calibrate(frame, dir, host, expanded)?;

	*capture = Observation::Track(anchors, Vec::new());

	Ok(())
}

fn observe_window(recorder: &Recorder, reference: bool) -> Arc<Mutex<Observation>> {
	let capture = Arc::new(Mutex::new(Observation::Calibration(None)));
	let sink = capture.clone();

	recorder.observe(move |pts, frame| match &mut *sink.lock().expect("window observer") {
		Observation::Calibration(latest) => *latest = Some(frame),
		Observation::Track(anchors, samples) => {
			let (positions, clock) = positions(&frame, anchors, reference);

			samples.push((pts, positions, clock));
		},
	});

	capture
}

fn save_frames(
	capture: &Mutex<Observation>,
	trial: &str,
	expanded: bool,
	visual: &mut String,
	mut clocks: Option<&mut String>,
) -> Result<()> {
	let Observation::Track(_, samples) = mem::replace(
		&mut *capture.lock().expect("window observer"),
		Observation::Calibration(None),
	) else {
		unreachable!()
	};
	let (_, last, _) = samples.last().ok_or_eyre("No presented frames")?;

	eyre::ensure!(
		last[..if expanded { 3 } else { 2 }].iter().all(|x| *x == FIRST + POSITIONS as i32 - 1),
		"Trace did not reach the last position in {trial}: {last:?}"
	);

	for (pts, [halo, hud, loupe], clock) in samples {
		if let Some(clocks) = &mut clocks {
			let x = clock.ok_or_eyre("Missing server animation marker during replay")?;

			writeln!(clocks, "{trial},{pts:.8},{x}")?;
		}

		writeln!(visual, "{trial},{pts:.8},{halo},{hud},{loupe}")?;
	}

	Ok(())
}

fn drive(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	swift: Option<&AnyClass>,
	source: Option<&Latest>,
	x: i32,
) -> Result<()> {
	let x = f64::from(x) + 0.5;

	overlay
		.update(cx, |v, w, cx| {
			if let Some(swift) = swift {
				let current = source.and_then(Latest::snapshot);
				let buffer = current.as_ref().map(|p| &*p.0);
				let _: () =
					unsafe { objc2::msg_send![swift,moveX:x,y:f64::from(TRACE_Y),buffer:buffer] };
			} else {
				v.pointer_event(
					gpui::point(gpui::px(x as f32), gpui::px(TRACE_Y)),
					Phase::Move,
					w,
					cx,
				);
			}
		})
		.map_err(Error::msg)
}

fn calibrate(
	frame: &ScreenPixels,
	dir: &Path,
	host: &str,
	expanded: bool,
) -> Result<[Option<(i32, usize)>; 3]> {
	let anchors = locate(frame);

	if anchors[0].is_none() || anchors[1].is_none() || expanded != anchors[2].is_some() {
		frame
			.with_pixels(|pixels| {
				pixels.crop_rgba(RectPoints::new(0, 0, pixels.width, pixels.height))
			})
			.flatten()
			.ok_or_eyre("Missing window image")?
			.into_image()
			.save(dir.join(format!("calibration-{host}-{expanded}.png")))?;

		eyre::bail!("Cannot calibrate {host} expanded={expanded}: {anchors:?}");
	}

	Ok(anchors)
}

fn matches(pixel: &[u8], mark: usize) -> bool {
	let (b, g, r) = (pixel[0], pixel[1], pixel[2]);

	match mark {
		0 => r >= 240 && g <= 16 && b >= 240,
		1 => r <= 16 && g >= 240 && b <= 16,
		_ => r >= 240 && g >= 240 && b <= 16,
	}
}

fn locate(frame: &ScreenPixels) -> [Option<(i32, usize)>; 3] {
	frame
		.with_pixels(|p| {
			array::from_fn(|mark| {
				for y in 0..p.height as usize {
					let row =
						&p.bytes[y * p.bytes_per_row..y * p.bytes_per_row + p.width as usize * 4];

					if let Some(x) =
						row.as_chunks::<4>().0.iter().position(|rgb| matches(rgb, mark))
					{
						let scale = (p.width / WIDTH) as usize;
						let y = (y + scale).min(p.height as usize - 1);
						let row = &p.bytes
							[y * p.bytes_per_row..y * p.bytes_per_row + p.width as usize * 4];
						let mid = row
							.as_chunks::<4>()
							.0
							.iter()
							.position(|rgb| matches(rgb, mark))
							.unwrap_or(x);

						return Some((mid as i32, y));
					}
				}

				None
			})
		})
		.unwrap_or_default()
}

fn positions(
	frame: &ScreenPixels,
	anchors: &[Option<(i32, usize)>; 3],
	reference: bool,
) -> ([i32; 3], Option<usize>) {
	frame
		.with_pixels(|p| {
			let scale = (p.width / WIDTH) as i32;
			let row = |y: usize| {
				p.bytes[y * p.bytes_per_row..y * p.bytes_per_row + p.width as usize * 4]
					.as_chunks::<4>()
					.0
			};
			let positions = array::from_fn(|mark| {
				let Some((origin, y)) = anchors[mark] else { return -1 };

				row(y).iter().position(|rgb| matches(rgb, mark)).map_or(-1, |x| {
					((x as i32 - origin) as f64 / f64::from(scale)).round() as i32 + FIRST - 2
				})
			});
			let clock = if reference { reference::position(p) } else { None };

			(positions, clock)
		})
		.unwrap_or(([-1; 3], None))
}

fn trace_period(native: &NSWindow, dir: &Path) -> Result<Duration> {
	let hz = super::refresh_rate(native)?;
	let input_hz = 2 * hz as u64;

	fs::write(
		dir.join("trace.csv"),
		format!(
			"display_hz,input_hz,positions,passes,first_x\n{hz},{input_hz},{POSITIONS},{},{}\n",
			STEPS / POSITIONS,
			FIRST
		),
	)?;

	Ok(Duration::from_secs_f64(1. / input_hz as f64))
}

async fn display_witness(id: u32) -> Result<Option<Recorder>> {
	if !env::args().skip(4).any(|v| v == "--display-witness") {
		return Ok(None);
	}

	let source = Source::new(id).await?;

	Ok(Some(source.observe_window().await.map_err(Error::msg)?))
}

async fn measure_controls(
	cx: &AsyncApp,
	native: &NSWindow,
	capture: &Mutex<Observation>,
	round: usize,
	report: &mut String,
) -> Result<()> {
	let root = native.contentView().ok_or_eyre("Missing window content view")?;
	let visible: Vec<_> = root.subviews().iter().filter(|v| !v.isHidden()).collect();
	let executor = cx.background_executor();
	let bare_first = round.is_multiple_of(2);

	for bare in [bare_first, !bare_first] {
		for v in &visible {
			v.setHidden(bare);
		}

		executor.timer(Duration::from_millis(75)).await;

		*capture.lock().expect("window observer") = Observation::Track([None; 3], Vec::new());

		let start = CACurrentMediaTime();

		executor.timer(Duration::from_millis(360)).await;

		let end = CACurrentMediaTime();
		let data = mem::replace(
			&mut *capture.lock().expect("window observer"),
			Observation::Calibration(None),
		);

		for v in &visible {
			v.setHidden(false);
		}

		let Observation::Track(_, samples) = data else { unreachable!() };
		let scene = if bare { "bare" } else { "idle" };

		eyre::ensure!(samples.len() > 1, "Missing {scene} control frames");

		for (pts, _, x) in samples {
			let x = x.ok_or_eyre("Missing control marker")?;

			writeln!(report, "{round},{scene},{start:.9},{end:.9},{pts:.9},{x}")?;
		}
	}

	Ok(())
}

async fn replay(
	cx: &mut AsyncApp,
	drive: impl Fn(&mut AsyncApp, i32) -> Result<()>,
	period: Duration,
	trial: &str,
	report: &mut String,
) -> Result<()> {
	let executor = cx.background_executor().clone();
	let start = Instant::now() + Duration::from_millis(12);

	for step in 0..STEPS {
		executor
			.timer((start + period * step as u32).saturating_duration_since(Instant::now()))
			.await;

		let at = Instant::now();
		let host_seconds = CACurrentMediaTime();
		let x = FIRST + (step % POSITIONS) as i32;

		drive(cx, x)?;

		writeln!(
			report,
			"{trial},{step},{:.2},{:.3},{host_seconds:.9},{x}",
			at.elapsed().as_secs_f64() * 1e6,
			at.duration_since(start).as_secs_f64() * 1e3
		)?;
	}

	Ok(())
}
