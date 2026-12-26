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
use nsh_core::element;
use objc2::runtime::AnyClass;
use objc2_app_kit::{NSRunningApplication, NSWindow};
use objc2_quartz_core::CACurrentMediaTime;
use smol::Timer;

use crate::macos::{
	host::Host,
	material::window_test::{
		WIDTH,
		bench::{host_cpu, input::Replay, reference, source::Source},
		record::Recorder,
	},
	overlay::{Overlay, Phase, display_clock},
	stream::{Latest, ScreenPixels},
};
use rsnap_capture_core::{BgraFrameView, HostEvent, RectPoints};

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
	async fn begin(&self, posted: f64, dir: &Path, host: &str, expanded: bool) -> Result<()> {
		begin_observation(&self.window, posted, dir, host, expanded).await?;

		if let Some(witness) = &self.witness {
			begin_observation(witness, posted, dir, host, expanded).await?;
		}

		Ok(())
	}

	async fn save(
		&self,
		trial: &str,
		components: usize,
		last_post: f64,
		report: &mut Report,
	) -> Result<()> {
		save_frames(
			&self.window,
			trial,
			components,
			last_post,
			&mut report.presented,
			self.reference.then_some(&mut report.clock),
		)
		.await?;

		if let Some(witness) = &self.witness {
			save_frames(witness, trial, components, last_post, &mut report.display_pixels, None)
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
	overlay: &Host<Overlay>,
	native: &NSWindow,
	recorder: &Recorder,
	pixels: &ScreenPixels,
	source: Option<&Latest>,
	input: Option<&Replay>,
) -> Result<()> {
	let (swift, rust_only) = legacy_host()?;
	let dir = PathBuf::from(env::args_os().nth(3).ok_or_eyre("Missing report directory")?);

	fs::create_dir_all(&dir)?;

	overlay.call(|v, _| v.benchmark_marks()).map_err(Error::msg)?;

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
			overlay.call(|v, h| v.benchmark_live_watcher(h)).map_err(Error::msg)?
		};

		if let Some(swift) = swift {
			mount_legacy(overlay, swift, pixels)?;
		}

		for &(expanded, components) in capture_modes(quick, expanded_only) {
			if let Some(swift) = swift {
				let _: () = unsafe { objc2::msg_send![swift, expanded:expanded] };
			} else if rust_expanded != expanded {
				overlay.call(|v, h| v.dispatch(HostEvent::ToggleLoupe, h)).map_err(Error::msg)?;

				rust_expanded = expanded;
			}

			let drive = |x| match input {
				Some(input) => input.post(f64::from(x) + 0.5, f64::from(TRACE_Y)),
				None => drive(overlay, swift, source, x),
			};
			let posted = CACurrentMediaTime();

			drive(CALIBRATION_X)?;

			observers.begin(posted, &dir, host, expanded).await?;

			display_clock::start_trace();

			let trial = format!("{round},{host},{expanded}");
			let cpu = host_cpu::ticks();
			let last_post = if env::args().any(|a| a == "--independent-input") {
				let input = input.ok_or_eyre("Independent input requires --appkit-input")?;

				replay_independently(input, period, &trial, &mut report.input).await?
			} else {
				replay(drive, period, &trial, &mut report.input).await?
			};

			writeln!(report.cpu, "{trial},{}", host_cpu::idle_percent_since(cpu))?;

			observers.save(&trial, components, last_post, &mut report).await?;

			if reference && !legacy && expanded {
				measure_controls(native, &observers.window, round, &mut report.controls).await?;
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

fn mount_legacy(overlay: &Host<Overlay>, swift: &AnyClass, pixels: &ScreenPixels) -> Result<()> {
	overlay
		.call(|_, h| {
			let canvas = &h.view;
			let parent = unsafe { canvas.superview() }.expect("native overlay container");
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
	overlay: &Host<Overlay>,
	swift: Option<&AnyClass>,
	source: Option<&Latest>,
	x: i32,
) -> Result<()> {
	let x = f64::from(x) + 0.5;

	overlay
		.call(|v, h| {
			if let Some(swift) = swift {
				let current = source.and_then(Latest::snapshot);
				let buffer = current.as_ref().map(|p| &*p.0);
				let _: () =
					unsafe { objc2::msg_send![swift,moveX:x,y:f64::from(TRACE_Y),buffer:buffer] };
			} else {
				v.pointer_event(
					element::point(element::px(x as f32), element::px(TRACE_Y)),
					Phase::Move,
					h,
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

// Some display samples extend the edge of a moving mark on a few scanlines.
// Read the solid core of the four-point square. At odd scales a half-point
// origin can leave one fewer fully saturated pixel on each axis.
fn marker_left(p: BgraFrameView<'_>, mark: usize, top: usize) -> Option<i32> {
	let scale = (p.width / WIDTH) as usize;
	let side = 4 * scale;
	let solid = side - scale % 2;

	if solid == 0 || top + solid > p.height as usize {
		return None;
	}

	let row = |y: usize| p.bytes[y * p.bytes_per_row..][..p.width as usize * 4].as_chunks::<4>().0;
	let mut columns = row(top).iter().enumerate().filter_map(|(x, pixel)| {
		(matches(pixel, mark) && (top + 1..top + solid).all(|y| matches(&row(y)[x], mark)))
			.then_some(x)
	});
	let left = columns.next()?;
	let mut width = 1;

	for x in columns {
		if x != left + width || width == side {
			return None;
		}

		width += 1;
	}

	(width >= solid).then_some(left as i32)
}

fn locate(frame: &ScreenPixels) -> ([Option<(i32, usize)>; 3], f64) {
	frame
		.with_pixels(|p| {
			let anchors = array::from_fn(|mark| {
				(0..p.height as usize).find_map(|y| marker_left(p, mark, y).map(|x| (x, y)))
			});

			(anchors, f64::from(p.width / WIDTH))
		})
		.unwrap_or_default()
}

fn marker_positions(p: BgraFrameView<'_>, anchors: &[Option<(i32, usize)>; 3]) -> [i32; 3] {
	let scale = f64::from(p.width / WIDTH);

	array::from_fn(|mark| {
		let Some((origin, y)) = anchors[mark] else { return -1 };

		marker_left(p, mark, y)
			.map_or(-1, |x| (f64::from(x - origin) / scale).round() as i32 + CALIBRATION_X)
	})
}

fn positions(
	frame: &ScreenPixels,
	anchors: &[Option<(i32, usize)>; 3],
	reference: bool,
) -> ([i32; 3], Option<usize>) {
	frame
		.with_pixels(|p| {
			let clock = if reference { reference::position(p) } else { None };

			(marker_positions(p, anchors), clock)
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

		Timer::after(POLL_INTERVAL).await;
	}
}

async fn save_frames(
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

		Timer::after(POLL_INTERVAL).await;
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
	native: &NSWindow,
	capture: &Mutex<Observation>,
	round: usize,
	report: &mut String,
) -> Result<()> {
	let root = native.contentView().ok_or_eyre("Missing window content view")?;
	let visible: Vec<_> = root.subviews().iter().filter(|v| !v.isHidden()).collect();
	let bare_first = round.is_multiple_of(2);

	for bare in [bare_first, !bare_first] {
		for v in &visible {
			v.setHidden(bare);
		}

		Timer::after(Duration::from_millis(75)).await;

		*capture.lock().expect("window observer") = Observation::Track([None; 3], Vec::new());

		let start = CACurrentMediaTime();

		Timer::after(Duration::from_millis(360)).await;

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
	input: &Replay,
	period: Duration,
	trial: &str,
	report: &mut String,
) -> Result<f64> {
	let send = input.independent_sender();
	let (last, events) = smol::unblock(move || {
		let mut events = Vec::with_capacity(STEPS);
		let start = Instant::now() + Duration::from_millis(12);
		let mut last = 0.;

		for step in 0..STEPS {
			let x = FIRST + (step % POSITIONS) as i32;

			thread::sleep((start + period * step as u32).saturating_duration_since(Instant::now()));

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
	drive: impl Fn(i32) -> Result<()>,
	period: Duration,
	trial: &str,
	report: &mut String,
) -> Result<f64> {
	let start = Instant::now() + Duration::from_millis(12);
	let mut last_post = 0.;

	for step in 0..STEPS {
		Timer::after((start + period * step as u32).saturating_duration_since(Instant::now()))
			.await;

		let at = Instant::now();

		last_post = CACurrentMediaTime();

		let x = FIRST + (step % POSITIONS) as i32;

		drive(x)?;

		writeln!(
			report,
			"{trial},{step},{:.2},{:.3},{last_post:.9},{x}",
			at.elapsed().as_secs_f64() * 1e6,
			at.duration_since(start).as_secs_f64() * 1e3
		)?;
	}

	Ok(last_post)
}

#[cfg(test)]
mod tests {
	use crate::macos::material::window_test::bench::compare::{self, CALIBRATION_X, WIDTH};
	use rsnap_capture_core::BgraFrameView;

	fn paint(
		bytes: &mut [u8],
		stride: usize,
		(x, y, w, h): (usize, usize, usize, usize),
		bgra: [u8; 4],
	) {
		for row in bytes.chunks_exact_mut(stride).skip(y).take(h) {
			for pixel in row[x * 4..][..w * 4].as_chunks_mut::<4>().0 {
				pixel.copy_from_slice(&bgra);
			}
		}
	}

	#[test]
	fn measure_each_mark_independently_when_only_some_rows_extend_left() {
		let width = WIDTH * 2;
		let stride = width as usize * 4 + 16;
		let mut bytes = vec![0; stride * 28];
		let magenta = [255, 0, 255, 255];

		// This shape appeared on a Retina display. A scan of row 2 saw
		// eleven magenta pixels instead of the eight in the full square.
		paint(&mut bytes, stride, (71, 0, 8, 8), magenta);
		paint(&mut bytes, stride, (68, 1, 3, 6), magenta);
		paint(&mut bytes, stride, (177, 10, 8, 8), [0, 255, 0, 255]);
		paint(&mut bytes, stride, (273, 20, 8, 8), [0, 255, 255, 255]);

		let p = BgraFrameView { width, height: 28, bytes_per_row: stride, bytes: &bytes };
		let anchors = [Some((29, 0)), Some((135, 10)), Some((231, 20))];

		assert_eq!(compare::marker_positions(p, &anchors), [35, 35, 35]);

		// A loupe that stayed two input positions behind must still fail to align.
		let mut delayed = bytes;

		delayed[20 * stride..].fill(0);

		paint(&mut delayed, stride, (269, 20, 8, 8), [0, 255, 255, 255]);

		let p = BgraFrameView { width, height: 28, bytes_per_row: stride, bytes: &delayed };

		assert_eq!(compare::marker_positions(p, &anchors), [35, 35, 33]);
	}

	#[test]
	fn distinguish_a_single_scale_mark_from_a_partial_or_ambiguous_one() {
		let stride = WIDTH as usize * 4;
		let mut bytes = vec![0; stride * 12];
		let green = [0, 255, 0, 255];

		paint(&mut bytes, stride, (10, 0, 3, 3), green);
		paint(&mut bytes, stride, (10, 4, 4, 1), green);
		paint(&mut bytes, stride, (10, 8, 6, 4), green);

		let p = BgraFrameView { width: WIDTH, height: 12, bytes_per_row: stride, bytes: &bytes };

		assert_eq!(
			compare::marker_positions(p, &[None, Some((10, 0)), None]),
			[-1, CALIBRATION_X, -1]
		);
		assert_eq!(compare::marker_left(p, 1, 4), None);
		assert_eq!(compare::marker_left(p, 1, 8), None);
		assert_eq!(compare::marker_left(p, 1, 11), None);
	}
}
