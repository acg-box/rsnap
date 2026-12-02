//! Sample the actual composited desktop in a five-point square.
use std::{
	env,
	error::Error,
	fs::{self, File},
	io::{BufWriter, Write as _},
	process::Command,
	slice,
	sync::{
		Mutex,
		mpsc::{self, Receiver},
	},
	time::{Duration, Instant},
};

use block2::RcBlock;
use objc2::{
	AnyThread as _, DefinedClass as _,
	rc::Retained,
	runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGMainDisplayID;
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
	CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
	CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
	CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
	SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamOutput,
	SCStreamOutputType,
};
objc2::define_class!(
	#[unsafe(super(NSObject))]
	#[name="RsnapMaskSampler"]
	#[ivars=(mpsc::Sender<(Instant,f64)>,Mutex<Option<f64>>)]
	struct Sampler;
	unsafe impl NSObjectProtocol for Sampler {}
	unsafe impl SCStreamOutput for Sampler{
		#[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
		unsafe fn sample(&self, _stream: &SCStream, buffer: &CMSampleBuffer, kind: SCStreamOutputType) {
			if kind == SCStreamOutputType::Screen {
				self.record(buffer);
			}
		}
	}
);

impl Sampler {
	fn record(&self, buffer: &CMSampleBuffer) {
		let (tx, last) = self.ivars();
		let mut last = last.lock().expect("sample lock");

		if let Some(pixel) = unsafe { buffer.image_buffer() } {
			let flags = CVPixelBufferLockFlags::ReadOnly;

			unsafe {
				if CVPixelBufferLockBaseAddress(&pixel, flags) != 0 {
					return;
				}

				let ptr = CVPixelBufferGetBaseAddress(&pixel).cast::<u8>();
				let width = CVPixelBufferGetWidth(&pixel);
				let height = CVPixelBufferGetHeight(&pixel);
				let stride = CVPixelBufferGetBytesPerRow(&pixel);

				if !ptr.is_null() && width * height > 0 {
					let bytes = slice::from_raw_parts(ptr, stride * height);
					let sum: f64 = bytes
						.chunks_exact(stride)
						.flat_map(|row| row[..width * 4].as_chunks::<4>().0)
						.map(|p| {
							0.0722 * f64::from(p[0])
								+ 0.7152 * f64::from(p[1])
								+ 0.2126 * f64::from(p[2])
						})
						.sum();

					*last = Some(sum / (255. * (width * height) as f64));
				}

				CVPixelBufferUnlockBaseAddress(&pixel, flags);
			}
		}
		if let Some(value) = *last {
			let _ = tx.send((Instant::now(), value));
		}
	}
}

pub(super) fn check() -> Result<(), Box<dyn Error>> {
	if unsafe { content()?.displays() }.is_empty() {
		return Err("No shareable display".into());
	}

	Ok(())
}

pub(super) fn mask() -> Result<(), Box<dyn Error>> {
	let content = content()?;
	let displays = unsafe { content.displays() };
	let display = displays
		.iter()
		.find(|d| unsafe { d.displayID() } == CGMainDisplayID())
		.ok_or("No main display")?;
	let point = env::var("MASK_PROBE_POINT")?;
	let (x, y) = point.split_once(',').ok_or("Expected x,y")?;
	let (tx, rx) = mpsc::channel();
	let sampler: Retained<Sampler> = unsafe {
		objc2::msg_send![super(Sampler::alloc().set_ivars((tx, Mutex::default()))), init]
	};
	let stream = unsafe {
		let filter = SCContentFilter::initWithDisplay_excludingWindows(
			SCContentFilter::alloc(),
			&display,
			&NSArray::new(),
		);
		let config = SCStreamConfiguration::new();
		let origin = display.frame().origin;

		config.setSourceRect(CGRect::new(
			CGPoint::new(x.parse::<f64>()? - origin.x - 2., y.parse::<f64>()? - origin.y - 2.),
			CGSize::new(5., 5.),
		));
		config.setWidth(5);
		config.setHeight(5);
		config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
		config.setMinimumFrameInterval(CMTime::new(1, input("MASK_PROBE_RATE_HZ", 60) as i32));

		let stream = SCStream::initWithFilter_configuration_delegate(
			SCStream::alloc(),
			&filter,
			&config,
			None,
		);

		stream
			.addStreamOutput_type_sampleHandlerQueue_error(
				ProtocolObject::from_ref(&*sampler),
				SCStreamOutputType::Screen,
				None,
			)
			.map_err(|e| e.localizedDescription().to_string())?;
		stream.startCaptureWithCompletionHandler(None);

		stream
	};
	let result = record(&rx);

	unsafe {
		stream.stopCaptureWithCompletionHandler(None);
	}

	result
}

fn content() -> Result<Retained<SCShareableContent>, Box<dyn Error>> {
	let (tx, rx) = mpsc::channel();
	let callback = RcBlock::new(move |ptr: *mut SCShareableContent, e: *mut NSError| {
		// Transfer one retained reference from the callback to the waiting caller.
		let value = unsafe { Retained::retain(ptr) }
			.map(|c| Retained::into_raw(c) as usize)
			.ok_or_else(|| {
				unsafe { e.as_ref() }.map_or_else(
					|| "No shareable display".to_owned(),
					|e| e.localizedDescription().to_string(),
				)
			});
		let _ = tx.send(value);
	});

	unsafe {
		SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false,true,&callback);
	}

	let ptr = rx.recv()??;

	unsafe { Retained::from_raw(ptr as *mut SCShareableContent) }.ok_or("No display".into())
}

fn input(key: &str, default: u64) -> u64 {
	env::var(key).ok().and_then(|x| x.parse().ok()).unwrap_or(default)
}

fn record(rx: &Receiver<(Instant, f64)>) -> Result<(), Box<dyn Error>> {
	let phase_path = env::var("MASK_PROBE_PHASE_PATH")?;
	let mut output = BufWriter::new(File::create(env::var("MASK_PROBE_OUTPUT")?)?);

	writeln!(output, "phase,uptime,luminance")?;

	let start = Instant::now();
	let mut ready = env::var_os("MASK_PROBE_READY_PATH");
	let mut pictures = [
		env::var_os("MASK_PROBE_SCREENSHOT_PATH"),
		env::var_os("MASK_PROBE_RELEASED_SCREENSHOT_PATH"),
	];
	let mut counts = [0, 0];
	let mut phase = String::new();
	let mut since = start;

	while start.elapsed() < Duration::from_millis(input("MASK_PROBE_DURATION_MS", 1_400)) {
		let Ok((at, value)) = rx.recv_timeout(Duration::from_millis(20)) else { continue };
		let now = fs::read_to_string(&phase_path).unwrap_or_else(|_| "pre".into());

		if phase != now {
			phase = now;
			since = at;
		}

		writeln!(
			output,
			"{phase},{:.6},{value:.6}",
			at.saturating_duration_since(start).as_secs_f64()
		)?;

		if let Some(path) = ready.take() {
			fs::write(path, "ready\n")?;
		}

		let index = match phase.trim() {
			"dragging" | "holding" => 0,
			"released" => 1,
			_ => continue,
		};

		counts[index] += 1;

		if phase != "dragging"
			&& at.saturating_duration_since(since)
				>= Duration::from_millis(input("MASK_PROBE_SCREENSHOT_DELAY_MS", 120))
			&& let Some(path) = pictures[index].take()
			&& !Command::new("/usr/sbin/screencapture")
				.args(["-x", "-D", "1"])
				.arg(path)
				.status()?
				.success()
		{
			return Err("Desktop screenshot failed".into());
		}
		if counts.iter().all(|&n| n >= input("MASK_PROBE_MIN_PHASE_SAMPLES", 3))
			&& pictures.iter().all(Option::is_none)
		{
			return Ok(());
		}
	}

	Err("Insufficient drag or release samples".into())
}
