//! Alternate the live source and optical recorder while Instruments observes the same window.
use std::{env, fmt::Write as _, fs, path::PathBuf, time::Duration};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use gpui::{AsyncApp, WindowHandle};
use objc2_app_kit::{NSRunningApplication, NSWindow, NSWindowOcclusionState};
use objc2_core_foundation::CGPoint;
use objc2_quartz_core::CACurrentMediaTime;

use super::{
	CALIBRATION_X, TRACE_Y, begin_observation, observe_window, replay, replay_independently,
	save_frames, save_ticks, trace_period,
};
use crate::macos::{
	material::window_test::bench::{input::Replay, motion_recorder, source::Source},
	overlay::{Overlay, display_clock},
};
use rsnap_capture_core::HostEvent;

pub(in super::super) async fn run(
	cx: &mut AsyncApp,
	overlay: WindowHandle<Overlay>,
	native: &NSWindow,
	source: &Source,
	input: &Replay,
) -> Result<()> {
	let dir =
		PathBuf::from(env::args_os().nth(3).ok_or_eyre("Missing composition report directory")?);
	fs::create_dir_all(&dir)?;
	let period = trace_period(native, &dir)?;
	let clock = cx.background_executor().clone();
	let mut inputs = String::from("round,host,expanded,step,handler_us,input_ms,host_seconds,x\n");
	let mut cpu = super::CPU_HEADER.to_owned();
	let mut optical = String::from("round,host,expanded,display_time,halo_x,hud_x,loupe_x\n");
	let mut ticks = String::from(
		"round,host,expanded,began,target,ready,completed,pointer_x,applied,moved,received,input_source,event_timestamp\n",
	);
	let mut trials =
		String::from("round,live,recording,start,end,source_frames,visible_start,visible_end\n");
	let id = native.windowNumber() as u32;
	overlay
		.update(cx, |v, w, cx| {
			v.benchmark_marks();
			v.dispatch(HostEvent::ToggleLoupe, w, cx);
		})
		.map_err(Error::msg)?;
	let visible = || native.occlusionState().contains(NSWindowOcclusionState::Visible);
	// Reverse the first four conditions to give every condition an early and late observation.
	for (round, (live, recording)) in [
		(false, false),
		(true, true),
		(true, false),
		(false, true),
		(false, true),
		(true, false),
		(true, true),
		(false, false),
	]
	.into_iter()
	.enumerate()
	{
		let feed = if live {
			Some(
				source
					.pointer_stream(CGPoint::new(
						f64::from(CALIBRATION_X) + 0.5,
						f64::from(TRACE_Y),
					))
					.await?,
			)
		} else {
			None
		};
		let latest = feed.as_ref().map(|f| f.latest());
		let watcher = overlay
			.update(cx, |v, w, cx| {
				v.set_benchmark_source(false, feed);
				v.benchmark_live_watcher(w, cx)
			})
			.map_err(Error::msg)?;
		let recorder = if recording { Some(motion_recorder(id, true).await?) } else { None };
		let observation = recorder.as_ref().map(|r| observe_window(r, false));
		clock.timer(Duration::from_millis(115)).await;
		let posted = CACurrentMediaTime();
		input.post(f64::from(CALIBRATION_X) + 0.5, f64::from(TRACE_Y))?;
		if let Some(samples) = &observation {
			begin_observation(cx, samples, posted, &dir, "rust", true).await?;
		}
		let trial = format!("{round},rust,true");
		display_clock::start_trace();
		let first = latest.as_ref().map_or(0, |l| l.received());
		let start = CACurrentMediaTime();
		let was_visible = visible();
		let before = super::host_cpu::ticks();
		let last = if env::args().any(|a| a == "--independent-input") {
			replay_independently(cx, input, period, &trial, &mut inputs).await?
		} else {
			replay(
				cx,
				|_, x| input.post(f64::from(x) + 0.5, f64::from(TRACE_Y)),
				period,
				&trial,
				&mut inputs,
			)
			.await?
		};
		writeln!(cpu, "{trial},{}", super::host_cpu::idle_percent_since(before))?;
		let now_visible = visible();
		let frames = latest.as_ref().map_or(0, |l| l.received() - first);
		eyre::ensure!(!live || frames > 1, "Regional source stopped in round {round}");
		if let Some(samples) = &observation {
			save_frames(cx, samples, &trial, 3, last, &mut optical, None).await?;
		}
		clock.timer(Duration::from_millis(45)).await;
		eyre::ensure!(
			!native.isKeyWindow() && !NSRunningApplication::currentApplication().isActive(),
			"Composition test took focus"
		);
		save_ticks(&mut ticks, &trial)?;
		writeln!(
			trials,
			"{round},{live},{recording},{start:.9},{last:.9},{frames},{was_visible},{now_visible}"
		)?;
		drop(watcher);
	}
	fs::write(dir.join("trials.csv"), trials)?;
	fs::write(dir.join("host-cpu.csv"), cpu)?;
	fs::write(dir.join("input.csv"), inputs)?;
	fs::write(dir.join("presented.csv"), optical)?;
	fs::write(dir.join("ticks.csv"), ticks)?;
	Ok(())
}
