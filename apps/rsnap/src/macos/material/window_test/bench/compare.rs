//! Replay the same logical pointer events through both hosts in one WindowServer surface.
pub(super) mod composition;

use std::{
	array, env,
	fmt::Write as _,
	fs, mem,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	thread,
	time::{Duration, Instant},
};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use gpui::{AsyncApp, WindowHandle};
use objc2::runtime::AnyClass;
use objc2_app_kit::{NSRunningApplication, NSWindow};
use objc2_quartz_core::CACurrentMediaTime;

use crate::macos::{
	material::window_test::{
		WIDTH,
		bench::{host_cpu, input::Replay, reference, source::Source},
		record::Recorder,
	},
	overlay::{Overlay, Phase, display_clock},
	platform,
	stream::{Latest, ScreenPixels},
};
use rsnap_capture_core::{HostEvent, RectPoints};

pub(super) const POSITIONS: usize = 120;
pub(super) const FIRST: i32 = 16;
pub(super) const TRACE_Y: f32 = 50.5;

const STEPS: usize = POSITIONS * 4;
const CALIBRATION_X: i32 = FIRST - 2;
const SETTLE_LIMIT: Duration = Duration::from_millis(500);
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const CPU_HEADER: &str = "round,host,expanded,host_idle_pct\n";

enum Observation {
	Calibration(Option<(f64, ScreenPixels)>),
	Track([Option<(i32, usize)>; 3], Vec<(f64, [i32; 3], Option<usize>)>),
}

struct Observers {
	window: Arc<Mutex<Observation>>,
	witness: Option<Arc<Mutex<Observation>>>,
	reference: bool,
}
impl Observers {
	async fn begin(
		&self,
		cx: &AsyncApp,
		posted: f64,
		dir: &Path,
		host: &str,
		expanded: bool,
	) -> Result<()> {
		begin_observation(cx, &self.window, posted, dir, host, expanded).await?;

		if let Some(witness) = &self.witness {
			begin_observation(cx, witness, posted, dir, host, expanded).await?;
		}

		Ok(())
	}

	async fn save(
		&self,
		cx: &AsyncApp,
		trial: &str,
		components: usize,
		last_post: f64,
		report: &mut Report,
	) -> Result<()> {
		save_frames(
			cx,
			&self.window,
			trial,
			components,
			last_post,
			&mut report.presented,
			self.reference.then_some(&mut report.clock),
		)
		.await?;

		if let Some(witness) = &self.witness {
			save_frames(
				cx,
				witness,
				trial,
				components,
				last_post,
				&mut report.display_pixels,
				None,
			)
			.await?;
		}

		save_ticks(&mut report.ticks, trial)
	}
}

struct Report {
	cpu: String,
	input: String,
	presented: String,
	ticks: String,
	display_pixels: String,
	clock: String,
	controls: String,
}
impl Report {
	fn new() -> Self {
		let input = String::from("round,host,expanded,step,handler_us,input_ms,host_seconds,x\n");
		let presented = String::from("round,host,expanded,display_time,halo_x,hud_x,loupe_x\n");
		let display_pixels = presented.clone();
		let ticks = String::from(
			"round,host,expanded,began,target,ready,completed,pointer_x,applied,moved,received,input_source,event_timestamp\n",
		);
		let clock = String::from("round,host,expanded,display_time,reference_x\n");
		let controls = String::from("round,scene,start,end,display_time,reference_x\n");

		Self { cpu: CPU_HEADER.into(), input, presented, ticks, display_pixels, clock, controls }
	}

	fn save(self, dir: &Path, witness: bool, reference: bool) -> Result<()> {
		fs::write(dir.join("host-cpu.csv"), self.cpu)?;
		fs::write(dir.join("input.csv"), self.input)?;
		fs::write(dir.join("presented.csv"), self.presented)?;
		fs::write(dir.join("ticks.csv"), self.ticks)?;

		if witness {
			fs::write(dir.join("display-witness.csv"), self.display_pixels)?;
		}
		if reference {
			fs::write(dir.join("reference.csv"), self.clock)?;
			fs::write(dir.join("control.csv"), self.controls)?;
		}

		Ok(())
	}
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
	let quick = env::args().skip(4).any(|arg| arg == "--quick");
	let expanded_only = env::args().skip(4).any(|arg| arg == "--expanded-only");

	eyre::ensure!(
		!quick || input.is_some() && !expanded_only,
		"Quick requires --appkit-input and has no loupe"
	);

	let _track = reference.then(|| reference::install(native)).transpose()?;
	let window = observe_window(recorder, reference);
	let display_recorder = display_witness(native.windowNumber() as u32).await?;
	let observers = Observers {
		window,
		witness: display_recorder.as_ref().map(|rec| observe_window(rec, false)),
		reference,
	};
	let mut report = Report::new();
	let mut rust_expanded = false;

	for (round, legacy) in
		[true, false, false, true, false, true, true, false].into_iter().enumerate()
	{
		if legacy && rust_only {
			continue;
		}

		let swift = if legacy { swift } else { None };
		let host = if quick {
			"quick"
		} else if legacy {
			"swift"
		} else {
			"rust"
		};
		let _live_watcher = if legacy {
			None
		} else {
			overlay.update(cx, |v, w, cx| v.benchmark_live_watcher(w, cx)).map_err(Error::msg)?
		};

		if let Some(swift) = swift {
			mount_legacy(cx, overlay, swift, pixels)?;
		}

		for &(expanded, components) in capture_modes(quick, expanded_only) {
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
			let posted = CACurrentMediaTime();

			drive(cx, CALIBRATION_X)?;

			observers.begin(cx, posted, &dir, host, expanded).await?;

			display_clock::start_trace();

			let trial = format!("{round},{host},{expanded}");
			let cpu = host_cpu::ticks();
			let last_post = if env::args().any(|a| a == "--independent-input") {
				let input = input.ok_or_eyre("Independent input requires --appkit-input")?;

				replay_independently(cx, input, period, &trial, &mut report.input).await?
			} else {
				replay(cx, drive, period, &trial, &mut report.input).await?
			};

			writeln!(report.cpu, "{trial},{}", host_cpu::idle_percent_since(cpu))?;

			observers.save(cx, &trial, components, last_post, &mut report).await?;

			if reference && !legacy && expanded {
				measure_controls(cx, native, &observers.window, round, &mut report.controls)
					.await?;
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

	report.save(&dir, observers.witness.is_some(), reference)
}

fn capture_modes(quick: bool, expanded_only: bool) -> &'static [(bool, usize)] {
	if quick {
		&[(false, 1)]
	} else if expanded_only {
		&[(true, 3)]
	} else {
		&[(false, 2), (true, 3)]
	}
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
			"{trial},{:.9},{},{:.9},{:.9},{},{:.9},{},{:.9},{},{}",
			tick.began,
			tick.target.map(|t| format!("{t:.9}")).unwrap_or_default(),
			tick.ready,
			tick.completed,
			tick.pointer_x,
			tick.applied,
			tick.moved,
			tick.received,
			tick.input_source,
			tick.event_at.map(|t| format!("{t:.9}")).unwrap_or_default()
		)?;
	}

	Ok(())
}

fn at_endpoint(pts: f64, positions: [i32; 3], components: usize, last_post: f64) -> bool {
	pts >= last_post && positions[..components].iter().all(|x| *x == FIRST + POSITIONS as i32 - 1)
}

fn observe_window(recorder: &Recorder, reference: bool) -> Arc<Mutex<Observation>> {
	let capture = Arc::new(Mutex::new(Observation::Calibration(None)));
	let sink = capture.clone();

	recorder.observe(move |pts, frame| match &mut *sink.lock().expect("window observer") {
		Observation::Calibration(latest) => *latest = Some((pts, frame)),
		Observation::Track(anchors, samples) => {
			let (positions, clock) = positions(&frame, anchors, reference);

			samples.push((pts, positions, clock));
		},
	});

	capture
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

fn matches(pixel: &[u8], mark: usize) -> bool {
	let (b, g, r) = (pixel[0], pixel[1], pixel[2]);

	// Detect the saturated marks after the window compositor applies its material.
	match mark {
		0 => r >= 224 && g <= 16 && b >= 224,
		1 => r <= 16 && g >= 224 && b <= 16,
		_ => r >= 224 && g >= 224 && b <= 16,
	}
}

fn locate(frame: &ScreenPixels) -> ([Option<(i32, usize)>; 3], f64) {
	frame
		.with_pixels(|p| {
			let scale = (p.width / WIDTH) as usize;
			let anchors = array::from_fn(|mark| {
				for y in 0..p.height as usize {
					let row =
						&p.bytes[y * p.bytes_per_row..y * p.bytes_per_row + p.width as usize * 4];

					if let Some(x) =
						row.as_chunks::<4>().0.iter().position(|rgb| matches(rgb, mark))
					{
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
			});

			(anchors, scale as f64)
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
					((x as i32 - origin) as f64 / f64::from(scale)).round() as i32 + CALIBRATION_X
				})
			});
			let clock = if reference { reference::position(p) } else { None };

			(positions, clock)
		})
		.unwrap_or(([-1; 3], None))
}

fn trace_period(native: &NSWindow, dir: &Path) -> Result<Duration> {
	let screen = native.screen().ok_or_eyre("Missing test display")?;
	let hz = screen.maximumFramesPerSecond();

	eyre::ensure!(hz > 0, "Display has no refresh rate");

	let input_hz = 2 * hz as u64;

	fs::write(
		dir.join("trace.csv"),
		format!(
			"display_hz,input_hz,positions,passes,first_x,min_refresh_interval_s,max_refresh_interval_s\n{hz},{input_hz},{POSITIONS},{},{},{},{}\n",
			STEPS / POSITIONS,
			FIRST,
			screen.minimumRefreshInterval(),
			screen.maximumRefreshInterval()
		),
	)?;

	Ok(Duration::from_secs_f64(1. / input_hz as f64))
}

async fn begin_observation(
	cx: &AsyncApp,
	capture: &Mutex<Observation>,
	posted: f64,
	dir: &Path,
	host: &str,
	expanded: bool,
) -> Result<()> {
	let deadline = Instant::now() + SETTLE_LIMIT;
	let mut inspected = 0.;
	let mut anchors = [None; 3];

	loop {
		let latest = match &*capture.lock().expect("window observer") {
			Observation::Calibration(latest) => latest.clone(),
			Observation::Track(..) => unreachable!(),
		};

		if let Some((pts, frame)) = &latest
			&& *pts >= posted
			&& *pts > inspected
		{
			inspected = *pts;

			let (observed, scale) = locate(frame);

			anchors = observed;

			// Both host fixtures place the halo marker's left edge at the pointer.
			let at_origin = anchors[0].is_some_and(|(x, _)| {
				(f64::from(x) - (f64::from(CALIBRATION_X) + 0.5) * scale).abs() <= 1.
			});

			if at_origin
				&& anchors[1].is_some() == (host != "quick")
				&& expanded == anchors[2].is_some()
			{
				*capture.lock().expect("window observer") = Observation::Track(anchors, Vec::new());

				return Ok(());
			}
		}

		if Instant::now() >= deadline {
			if let Some((_, frame)) = latest {
				frame
					.with_pixels(|pixels| {
						pixels.crop_rgba(RectPoints::new(0, 0, pixels.width, pixels.height))
					})
					.flatten()
					.ok_or_eyre("Missing window image")?
					.into_image()
					.save(dir.join(format!("calibration-{host}-{expanded}.png")))?;
			}

			eyre::bail!(
				"Cannot calibrate {host} expanded={expanded} at x={CALIBRATION_X}: {anchors:?}"
			);
		}

		cx.background_executor().timer(POLL_INTERVAL).await;
	}
}

async fn save_frames(
	cx: &AsyncApp,
	capture: &Mutex<Observation>,
	trial: &str,
	components: usize,
	last_post: f64,
	visual: &mut String,
	mut clocks: Option<&mut String>,
) -> Result<()> {
	let deadline = Instant::now() + SETTLE_LIMIT;
	let samples = loop {
		{
			let mut capture = capture.lock().expect("window observer");
			let Observation::Track(_, samples) = &*capture else { unreachable!() };

			if samples.last().is_some_and(|(pts, positions, _)| {
				at_endpoint(*pts, *positions, components, last_post)
			}) {
				let Observation::Track(_, samples) =
					mem::replace(&mut *capture, Observation::Calibration(None))
				else {
					unreachable!()
				};

				break samples;
			}
			if Instant::now() >= deadline {
				let last = samples.last().map(|(pts, positions, _)| (pts - last_post, positions));

				eyre::bail!(
					"Endpoint missing in {trial} after {} window frames. Last offset in seconds and positions: {last:?}",
					samples.len()
				);
			}
		}

		cx.background_executor().timer(POLL_INTERVAL).await;
	};

	for (pts, [halo, hud, loupe], clock) in samples {
		if let Some(clocks) = &mut clocks {
			let x = clock.ok_or_eyre("Missing server animation marker during replay")?;

			writeln!(clocks, "{trial},{pts:.8},{x}")?;
		}

		writeln!(visual, "{trial},{pts:.8},{halo},{hud},{loupe}")?;
	}

	Ok(())
}

async fn display_witness(id: u32) -> Result<Option<Recorder>> {
	if !env::args().skip(4).any(|v| v == "--display-witness") {
		return Ok(None);
	}

	let source = Source::new(id).await?;

	Ok(Some(source.observe_window(None).await.map_err(Error::msg)?))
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

// Drive the system event queue without waking the application run loop at the input rate.
async fn replay_independently(
	cx: &AsyncApp,
	input: &Replay,
	period: Duration,
	trial: &str,
	report: &mut String,
) -> Result<f64> {
	let send = input.independent_sender();
	let (last, events) = cx
		.background_executor()
		.spawn(async move {
			let mut events = Vec::with_capacity(STEPS);
			let start = Instant::now() + Duration::from_millis(12);
			let mut last = 0.;

			for step in 0..STEPS {
				let x = FIRST + (step % POSITIONS) as i32;

				thread::sleep(
					(start + period * step as u32).saturating_duration_since(Instant::now()),
				);

				let at = Instant::now();

				last = send(x)?;

				events.push((
					x,
					at.elapsed().as_secs_f64() * 1e6,
					at.duration_since(start).as_secs_f64() * 1e3,
					last,
				));
			}

			Ok::<_, Error>((last, events))
		})
		.await?;

	for (step, (x, cost, elapsed, at)) in events.into_iter().enumerate() {
		writeln!(report, "{trial},{step},{cost:.2},{elapsed:.3},{at:.9},{x}")?;
	}

	Ok(last)
}

async fn replay(
	cx: &mut AsyncApp,
	drive: impl Fn(&mut AsyncApp, i32) -> Result<()>,
	period: Duration,
	trial: &str,
	report: &mut String,
) -> Result<f64> {
	let executor = cx.background_executor().clone();
	let start = Instant::now() + Duration::from_millis(12);
	let mut last_post = 0.;

	for step in 0..STEPS {
		executor
			.timer((start + period * step as u32).saturating_duration_since(Instant::now()))
			.await;

		let at = Instant::now();

		last_post = CACurrentMediaTime();

		let x = FIRST + (step % POSITIONS) as i32;

		drive(cx, x)?;

		writeln!(
			report,
			"{trial},{step},{:.2},{:.3},{last_post:.9},{x}",
			at.elapsed().as_secs_f64() * 1e6,
			at.duration_since(start).as_secs_f64() * 1e3
		)?;
	}

	Ok(last_post)
}
