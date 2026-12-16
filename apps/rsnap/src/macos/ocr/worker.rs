//! Reuse one local OCR worker. A timeout, cancellation or pipe error
//! drops the process and its partial response without closing the editor.
use std::env;
use std::ffi::c_void;
use std::io::{self, BufRead as _, Error, ErrorKind, Read as _, Write as _};
use std::iter;
use std::ops::Range;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use color_eyre::eyre::{self, OptionExt as _, Result};
use dispatch2::dispatch_source_memorypressure_flags_t;
use dispatch2::{
	_dispatch_source_type_memorypressure, DispatchObject as _, DispatchRetained, DispatchSource,
};
use image::RgbaImage;
use objc2::rc;
use smol::io::{AsyncReadExt as _, AsyncWriteExt as _};
use smol::lock::Mutex;
use smol::process::{Child, Command};
use smol::{Timer, future};

use crate::macos::ocr::{
	self, ARGUMENT, Job, Page,
	layout::{HEIGHT, OVERLAP},
	paddle::{self, Engine},
};

const TIMEOUT_MESSAGE: &str = "Text recognition timed out. Try a smaller selection.";
const IDLE: Duration = Duration::from_secs(15);
const QUEUE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_WIDTH: u32 = 16_384;

static CACHE: Mutex<Option<(Child, Instant)>> = Mutex::new(None);
static PRESSURE_SOURCE: LazyLock<DispatchRetained<DispatchSource>> = LazyLock::new(|| {
	let mask = <dispatch_source_memorypressure_flags_t>::DISPATCH_MEMORYPRESSURE_WARN.0
		| <dispatch_source_memorypressure_flags_t>::DISPATCH_MEMORYPRESSURE_CRITICAL.0;
	// Memory pressure sources have no system handle. Use the default global queue.
	let source = unsafe {
		DispatchSource::new(
			&raw const _dispatch_source_type_memorypressure as *mut _,
			0,
			mask as usize,
			None,
		)
	};
	source.set_event_handler_f(release);
	source.activate();
	source
});

pub(in crate::macos) fn worker() -> Result<()> {
	let mut args = env::args().skip(2);
	let width = args.next().ok_or_eyre("Missing OCR image width.")?;

	if width == "--stream" {
		return stream();
	}

	// Keep the one-shot RGBA-in, text-out command for CLI clients.
	let width = width.parse::<u32>()?;
	let height = args.next().ok_or_eyre("Missing OCR image height.")?.parse::<u32>()?;
	let job = if args.next().as_deref() == Some("paddle") { Job::Paddle } else { Job::Vision };
	let mut pixels = Vec::new();

	io::stdin().read_to_end(&mut pixels)?;

	eyre::ensure!(
		(1..=MAX_WIDTH).contains(&width)
			&& height > 0
			&& pixels.len() == width as usize * height as usize * 4,
		"Invalid OCR image size."
	);

	let image = RgbaImage::from_raw(width, height, pixels).ok_or_eyre("Invalid OCR image.")?;
	let mut engine = None;
	let mut page = Page::default();

	for (rows, pixels) in strips(&image) {
		let strip = RgbaImage::from_raw(width, rows.len() as u32, pixels.to_vec())
			.ok_or_eyre("Invalid OCR strip.")?;

		page.append(infer(strip, job, &mut engine)?, rows.start);
	}

	page.sort();

	io::stdout().write_all(page.text().as_bytes())?;

	Ok(())
}

pub(super) async fn request(image: &RgbaImage, job: Job) -> Result<Page> {
	eyre::ensure!(
		(1..=MAX_WIDTH).contains(&image.width()) && image.height() > 0,
		"Invalid OCR image size."
	);

	if is_solid(image.as_raw()) {
		return Ok(Page::default());
	}

	LazyLock::force(&PRESSURE_SOURCE);

	// Keep the lock for the whole request. If the future is dropped, the
	// child exits and the next request cannot read a partial response.
	let queue_deadline = Instant::now() + QUEUE_TIMEOUT;
	let mut cache = future::or(timeout(queue_deadline), async { Ok(CACHE.lock().await) }).await?;
	let mut child = if let Some((mut child, expiry)) = cache.take()
		&& Instant::now() < expiry
		&& child.try_status()?.is_none()
	{
		child
	} else {
		start_worker()?
	};
	let mut page = Page::default();

	for (rows, pixels) in strips(image) {
		// On a cold system Vision can take nearly a minute to compile a model.
		let seconds = if rows.start == 0 && matches!(job, Job::Vision) { 60 } else { 12 };
		let deadline = Instant::now() + Duration::from_secs(seconds);
		let strip = exchange(&mut child, job, image.width(), rows.len(), pixels, deadline).await?;

		page.append(strip, rows.start);
	}

	page.sort();

	let expiry = Instant::now() + IDLE;

	*cache = Some((child, expiry));
	smol::spawn(async move {
		Timer::at(expiry).await;

		let mut cache = CACHE.lock().await;

		// A newer request sets its own expiry.
		if cache.as_ref().is_some_and(|(_, deadline)| *deadline == expiry) {
			cache.take();
		}
	})
	.detach();

	Ok(page)
}

fn start_worker() -> Result<Child> {
	Ok(Command::new(env::current_exe()?)
		.args([ARGUMENT, "--stream"])
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.kill_on_drop(true)
		.spawn()?)
}

extern "C" fn release(_: *mut c_void) {
	// If inference is in progress, let it finish and release the worker immediately afterwards.
	smol::spawn(async {
		CACHE.lock().await.take();
	})
	.detach();
}

fn strips(image: &RgbaImage) -> impl Iterator<Item = (Range<u32>, &[u8])> {
	let stride = image.width() as usize * 4;
	let mut top = 0;

	iter::from_fn(move || {
		if top == image.height() {
			return None;
		}

		let bottom = top.saturating_add(HEIGHT).min(image.height());
		let rows = top..bottom;
		let pixels = &image.as_raw()[top as usize * stride..bottom as usize * stride];

		top = if bottom == image.height() { bottom } else { bottom - OVERLAP };

		Some((rows, pixels))
	})
}

fn is_solid(pixels: &[u8]) -> bool {
	let (pixels, _) = pixels.as_chunks::<4>();

	pixels.split_first().is_some_and(|(first, rest)| rest.iter().all(|pixel| pixel == first))
}

fn infer(image: RgbaImage, job: Job, engine: &mut Option<Engine>) -> Result<Page> {
	if is_solid(image.as_raw()) {
		return Ok(Page::default());
	}
	if matches!(job, Job::Paddle) {
		let model = match engine {
			Some(model) => model,
			None => engine.insert(paddle::engine()?),
		};

		return model.recognize(image);
	}

	rc::autoreleasepool(|_| ocr::vision(&image))
}

fn stream() -> Result<()> {
	let mut input = io::stdin().lock();
	let mut output = io::stdout().lock();
	let mut engine = None;
	let mut header = String::new();

	while input.read_line(&mut header)? != 0 {
		let (job, width, height): (Job, u32, u32) = serde_json::from_str(&header)?;

		header.clear();

		eyre::ensure!(
			(1..=MAX_WIDTH).contains(&width) && (1..=HEIGHT).contains(&height),
			"Invalid OCR strip."
		);

		let mut image = RgbaImage::new(width, height);

		input.read_exact(image.as_mut())?;

		let page = infer(image, job, &mut engine)?;
		let payload = serde_json::to_vec(&page)?;

		output.write_all(&u32::try_from(payload.len())?.to_le_bytes())?;
		output.write_all(&payload)?;
		output.flush()?;
	}

	Ok(())
}

async fn timeout<T>(deadline: Instant) -> Result<T> {
	Timer::at(deadline).await;

	Err(Error::new(ErrorKind::TimedOut, TIMEOUT_MESSAGE).into())
}

async fn exchange(
	child: &mut Child,
	job: Job,
	width: u32,
	height: usize,
	pixels: &[u8],
	deadline: Instant,
) -> Result<Page> {
	// Include backpressure on stdin and partial replies on stdout. Prefer
	// the deadline if the timer and a late response are both ready.
	future::or(timeout(deadline), async {
		let input = child.stdin.as_mut().expect("piped worker stdin");
		let output = child.stdout.as_mut().expect("piped worker stdout");
		let mut header = serde_json::to_vec(&(job, width, height))?;

		header.push(b'\n');
		input.write_all(&header).await?;
		input.write_all(pixels).await?;

		let mut size = [0; 4];

		output.read_exact(&mut size).await?;

		let bytes = u32::from_le_bytes(size) as usize;

		eyre::ensure!(bytes <= 16 * 1_024 * 1_024, "Invalid OCR response length.");

		let mut payload = vec![0; bytes];

		output.read_exact(&mut payload).await?;

		Ok(serde_json::from_slice(&payload)?)
	})
	.await
}

#[cfg(test)]
mod tests {
	use std::process::Stdio;
	use std::time::{Duration, Instant};

	use image::RgbaImage;
	use smol::future;
	use smol::process::{Child, Command};

	use crate::macos::ocr::{
		Job,
		layout::{HEIGHT, OVERLAP},
		worker,
	};

	#[test]
	fn solid_detection_keeps_even_one_changed_pixel() {
		let mut image = RgbaImage::from_pixel(20, 12, image::Rgba([26, 40, 100, 255]));

		assert!(worker::is_solid(image.as_raw()));

		image.get_pixel_mut(19, 11)[0] += 1;

		assert!(!worker::is_solid(image.as_raw()));
		assert!(!worker::is_solid(&[]));
	}

	#[test]
	fn strips_overlap_without_leaving_a_tiny_tail() {
		let image = RgbaImage::new(4, HEIGHT + 1);
		let strips: Vec<_> = worker::strips(&image).collect();

		assert_eq!(strips.len(), 2);
		assert_eq!(strips[0].0, 0..HEIGHT);
		assert_eq!(strips[1].0, HEIGHT - OVERLAP..HEIGHT + 1);
		assert_eq!(strips[1].1.len(), (OVERLAP as usize + 1) * 4 * 4);
	}

	fn stalled_worker() -> Child {
		Command::new("/bin/sleep")
			.arg("60")
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.kill_on_drop(true)
			.spawn()
			.expect("test process")
	}

	#[test]
	fn stalled_worker_times_out_on_full_stdin_and_missing_stdout() {
		for (job, side) in [(Job::Vision, 512), (Job::Paddle, 1)] {
			let result = smol::block_on(worker::exchange(
				&mut stalled_worker(),
				job,
				side,
				side as usize,
				&vec![0; (side * side * 4) as usize],
				Instant::now() + Duration::from_millis(100),
			));

			assert_eq!(result.err().expect("deadline").to_string(), worker::TIMEOUT_MESSAGE);
		}
	}

	#[test]
	fn canceled_request_releases_the_queue_without_reusing_a_partial_reply() {
		let mut image = RgbaImage::new(4, HEIGHT + 1);

		image.get_pixel_mut(1, 1)[0] = 1;
		smol::block_on(async {
			*worker::CACHE.lock().await = Some((stalled_worker(), Instant::now() + worker::IDLE));

			let mut request = Box::pin(worker::request(&image, Job::Vision));

			assert!(future::poll_once(request.as_mut()).await.is_none());
			assert!(worker::CACHE.try_lock().is_none());

			let queued = worker::request(&image, Job::Paddle).await;

			assert_eq!(queued.err().expect("queue timeout").to_string(), worker::TIMEOUT_MESSAGE);

			drop(request);

			assert!(worker::CACHE.try_lock().expect("released worker queue").is_none());
		});
	}
}
