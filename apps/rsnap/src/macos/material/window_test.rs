//! Exercise production glass views under an NSH surface in a background window.
#[cfg(feature = "hud-bench")] pub(in crate::macos) mod bench;

mod observe;
mod record;

use std::{
	env, fs, iter,
	path::{Path, PathBuf},
	ptr,
	rc::Rc,
	time::{Duration, Instant},
};

use color_eyre::eyre::{self, Error, OptionExt as _, Result};
use image::RgbaImage;
use nsh_core::prelude::{self, Hsla, IntoElement, ParentElement as _, Rgba, Styled};
use objc2::{AnyThread as _, MainThreadMarker, MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{
	NSBackingStoreType, NSColor, NSImage, NSImageScaling, NSImageView, NSNormalWindowLevel,
	NSPanel, NSRunningApplication, NSView, NSWindow, NSWindowAnimationBehavior,
	NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{
	CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
	CGImageAlphaInfo, CGWindowLevelForKey, CGWindowLevelKey,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::CATransaction;
use smol::Timer;

use crate::macos::{
	capture::DesktopFrame,
	foreground::{self, Chrome},
	host::{self, Host},
	material::{Backdrop, Frame, Material},
	overlay::{chrome, chrome::Loupe},
	selection::{self, Selection},
	stream::ScreenPixels,
	surface::Surface,
};
use observe::Report;
use record::Recorder;
use rsnap_capture_core::{GlobalPoint, GlobalRect, MonitorRect, RectPoints, Rgb};

const WIDTH: u32 = 480;
const HEIGHT: u32 = 292;
const ROW: Frame = (16., 32., 192., 30.);
const MOVED: Frame = (32., 52., 192., 30.);
const EXPANDED: Frame = (16., 4., 192., 58.);
const MONITOR: MonitorRect = MonitorRect {
	id: 0,
	origin: GlobalPoint::new(0, 0),
	width: WIDTH,
	height: HEIGHT,
	scale_factor_x1000: 1_000,
};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Scene {
	Bare,
	Hud,
	Moved,
	Waiting,
	Loupe,
	Drag,
	Toolbar,
	Expanded,
	Collapsed,
	Scroll,
	Scrolled,
	BareScrolled,
	TintOnly,
}
impl Scene {
	const ALL: [Self; 13] = [
		Self::Bare,
		Self::Hud,
		Self::Moved,
		Self::Waiting,
		Self::Loupe,
		Self::Drag,
		Self::Toolbar,
		Self::Expanded,
		Self::Collapsed,
		Self::Scroll,
		Self::Scrolled,
		Self::BareScrolled,
		Self::TintOnly,
	];

	fn at(tick: usize) -> Self {
		Self::ALL[tick % Self::ALL.len()]
	}

	fn name(self) -> &'static str {
		match self {
			Self::Bare => "bare",
			Self::Hud => "hud",
			Self::Moved => "moved",
			Self::Waiting => "loupe-waiting",
			Self::Loupe => "loupe",
			Self::Drag => "drag",
			Self::Toolbar => "toolbar",
			Self::Expanded => "expanded",
			Self::Collapsed => "collapsed",
			Self::Scroll => "scroll",
			Self::Scrolled => "scrolled",
			Self::BareScrolled => "bare-scrolled",
			Self::TintOnly => "tint-only",
		}
	}

	fn primary_frame(self) -> Frame {
		match self {
			Self::Moved | Self::Waiting | Self::Loupe => MOVED,
			Self::Expanded => EXPANDED,
			_ => ROW,
		}
	}

	fn primary_visible(self) -> bool {
		!matches!(self, Self::Bare | Self::Drag | Self::BareScrolled)
	}

	fn primary_glass(self) -> bool {
		self.primary_visible() && self != Self::TintOnly
	}

	fn loupe(self) -> bool {
		matches!(self, Self::Waiting | Self::Loupe)
	}
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Controls {
	tick: usize,
	panel: Option<(Frame, (Hsla, Rgba, f32))>,
}
impl Controls {
	fn render(self) -> impl IntoElement {
		let mut out = prelude::view().size_full();

		if let Some((frame, style)) = self.panel {
			out = out.child(chrome::surface(frame, style));
		}

		for i in 0..8 {
			let value = if self.tick & (1 << i) != 0 { 0xffffff } else { 0 };

			out = out
				.child(chrome::frame((8. + i as f32 * 8., 270., 8., 8.)).bg(prelude::rgb(value)));
		}

		out
	}
}

struct Fixture {
	ui: Surface<Controls>,
	quick: Option<DesktopFrame>,
	tick: usize,
	material: Option<Material>,
	pattern: CFRetained<CGImage>,
	next: CFRetained<CGImage>,
	source: Option<Retained<NSImageView>>,
	marks: Vec<Retained<NSView>>,
	pixels: Option<ScreenPixels>,
}
impl Fixture {
	fn present(&mut self, window: &NSView) -> Result<()> {
		let mat = Material::new(window, None).ok_or_eyre("Cannot attach native material")?;

		eyre::ensure!(mat.style.liquid, "Select Liquid Glass for the fixture");

		let mtm = MainThreadMarker::new().ok_or_eyre("Expected the main thread")?;
		let source = NSImageView::initWithFrame(NSImageView::alloc(mtm), mat.backing.frame());

		source.setImageScaling(NSImageScaling::ScaleAxesIndependently);

		let pattern = NSImage::initWithCGImage_size(
			NSImage::alloc(),
			&self.pattern,
			mat.backing.bounds().size,
		);

		source.setImage(Some(&pattern));

		let parent = unsafe { mat.backing.superview() }.ok_or_eyre("Missing backing superview")?;

		parent.addSubview_positioned_relativeTo(
			&source,
			NSWindowOrderingMode::Below,
			Some(&mat.backing),
		);

		for i in 0..8 {
			let view = NSView::initWithFrame(
				NSView::alloc(mtm),
				mat.local((8. + i as f32 * 8., 282., 8., 8.)),
			);

			view.setWantsLayer(true);
			parent.addSubview_positioned_relativeTo(
				&view,
				NSWindowOrderingMode::Below,
				Some(window),
			);
			self.marks.push(view);
		}

		self.source = Some(source);
		self.material = Some(mat);

		Ok(())
	}
}
impl host::Content for Fixture {
	fn sync(&mut self, _: &Host<Self>) {
		let Some(mat) = &self.material else { return };
		let tick = self.tick;
		let scene = Scene::at(tick);
		let primary = scene.primary_visible().then(|| scene.primary_frame());
		let frozen = matches!(
			scene,
			Scene::Toolbar | Scene::Expanded | Scene::Collapsed | Scene::Scroll | Scene::Scrolled
		);
		// Keep the window behind the toolbar still. Only the live crop can
		// reverse the stripe colors during the scroll and return sequence.
		let source_image = if scene == Scene::BareScrolled { &self.next } else { &self.pattern };

		CATransaction::begin();
		CATransaction::setDisableActions(true);

		if let Some(view) = &self.source {
			view.setImage(Some(&NSImage::initWithCGImage_size(
				NSImage::alloc(),
				source_image,
				mat.backing.bounds().size,
			)));
		}

		let desktop = match scene {
			Scene::Toolbar | Scene::Expanded | Scene::Collapsed => {
				mat.freeze(&self.pattern);

				Backdrop::Frozen(&self.pattern)
			},
			Scene::Scroll | Scene::Scrolled => Backdrop::Scrolling(
				&self.pattern,
				self.pixels.clone().map(|s| (s, RectPoints::new(0, 0, WIDTH, HEIGHT))),
			),
			_ => Backdrop::Live,
		};
		let loupe = if scene.loupe() {
			let sample = self.quick.as_ref().and_then(|quick| reference_grid(quick, tick));

			Some(Loupe::new(MOVED, (10., 10.), (WIDTH as f32, HEIGHT as f32), sample))
		} else {
			None
		};

		mat.place(
			primary.filter(|_| scene.primary_glass()),
			loupe.as_ref().map(|l| l.frame),
			desktop,
		);
		// Leave the reference stripes inside the selection and both glass panes outside it.
		mat.selection.update(loupe.as_ref().map(|l| Selection {
			rect: mat.local((WIDTH as f32 / 2., 0., WIDTH as f32 / 2., HEIGHT as f32)),
			glass: primary.map(|f| mat.local(f)),
			loupe: Some(mat.local(l.frame)),
			handles: false,
			inward: false,
			dimensions: None,
			scale: 1.,
		}));

		if let Some(frame) = primary {
			let content = if frozen {
				crate::macos::foreground::Content::Toolbar {
					items: vec![
						("\u{e1dc}", false, true),
						("\u{e3b4}", true, true),
						("\u{e092}", false, true),
					],
					above: true,
				}
			} else {
				crate::macos::foreground::Content::Hud {
					position: (32, 40),
					rgb: Some(Rgb::new(114, 156, 202)),
					hint: false,
				}
			};

			mat.foreground.update(mat.foreground_frame(frame), Chrome { content, dark: false });
		} else {
			mat.foreground.hide();
		}

		for (bit, mark) in self.marks.iter().enumerate() {
			if let Some(layer) = mark.layer() {
				let color = if tick & (1 << bit) == 0 {
					NSColor::blackColor()
				} else {
					NSColor::whiteColor()
				};

				layer.setBackgroundColor(Some(&color.CGColor()));
			}
		}

		let panel = if !frozen && scene.primary_glass() {
			mat.live_chrome.show(mat, primary, loupe, (-100., -100.), false);

			None
		} else {
			mat.live_chrome.hide();

			primary.map(|f| (f, chrome::surface_style(Some(&mat.style), false)))
		};

		self.ui.publish(Controls { tick, panel });

		CATransaction::commit();
	}
}

pub(in crate::macos) fn run() -> Result<()> {
	let path = env::args_os()
		.nth(2)
		.map(PathBuf::from)
		.ok_or_eyre("Expected an output directory after --verify-glass-window")?;

	fs::create_dir_all(&path)?;

	host::run_probe(async move { exercise(&path).await })
}

fn loupe_point(tick: usize) -> (f32, f32) {
	let right = WIDTH as f32 - 0.5;
	let bottom = HEIGHT as f32 - 0.5;

	[
		(90., 110.),
		(0.5, 0.5),
		(right, 0.5),
		(right, bottom),
		(0.5, bottom),
		(90., 146.),
		(180., 145.),
		(240., 220.),
	][(tick / Scene::ALL.len()) % 8]
}

fn pattern(shift: usize) -> Result<CFRetained<CGImage>> {
	let space = CGColorSpace::new_device_rgb().ok_or_eyre("Missing RGB space")?;
	let ctx = unsafe {
		CGBitmapContextCreate(
			ptr::null_mut(),
			WIDTH as usize,
			HEIGHT as usize,
			8,
			0,
			Some(&space),
			CGImageAlphaInfo::PremultipliedLast.0,
		)
	}
	.ok_or_eyre("Cannot create test pattern")?;

	for x in (0..WIDTH).step_by(6) {
		let c = match ((x as usize / 60 + shift) % 2, x / 6 % 2) {
			(0, 0) => [0.61, 0.16, 0.16],
			(0, _) => [0.96, 0.80, 0.55],
			(_, 0) => [0.09, 0.25, 0.52],
			_ => [0.50, 0.86, 0.99],
		};

		CGContext::set_rgb_fill_color(Some(&ctx), c[0], c[1], c[2], 1.);
		CGContext::fill_rect(Some(&ctx), selection::rect(x.into(), 0., 6., HEIGHT.into()));
	}

	// Give the loupe a vertical reference as well as the existing vertical stripes.
	CGContext::set_rgb_fill_color(Some(&ctx), 0.1, 0.4, 0.2, 0.18);
	CGContext::fill_rect(Some(&ctx), selection::rect(0., 0., WIDTH.into(), f64::from(HEIGHT) / 2.));

	CGBitmapContextCreateImage(Some(&ctx)).ok_or_eyre("Cannot create pattern image")
}

fn reference_grid(snapshot: &DesktopFrame, tick: usize) -> Option<RgbaImage> {
	if Scene::at(tick) != Scene::Loupe {
		return None;
	}

	let (x, y) = loupe_point(tick);

	snapshot.pixels.as_ref()?.pointer_sample(snapshot.monitor, x, y, Some(Loupe::CELLS)).1
}

fn set_test_level(native: &NSWindow) {
	if env::args().any(|arg| arg == "--behind-desktop") {
		native.setLevel((CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) - 1) as _);
	} else {
		native.setLevel(NSNormalWindowLevel);
	}
}

fn open_fixture() -> Result<Rc<Host<Fixture>>> {
	foreground::register_fonts()?;

	let mtm = host::main_thread();
	let bounds = NSRect::new(NSPoint::new(40., 80.), NSSize::new(WIDTH as f64, HEIGHT as f64));
	let native = NSPanel::initWithContentRect_styleMask_backing_defer(
		NSPanel::alloc(mtm),
		bounds,
		NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
		NSBackingStoreType::Buffered,
		false,
	);
	let native = Retained::into_super(native);

	// Compare a frozen image and a stream at identical pixel coordinates.
	// A window opening animation moves the source stripes between captures.
	native.setAnimationBehavior(NSWindowAnimationBehavior::None);
	native.setOpaque(false);
	native.setBackgroundColor(Some(&NSColor::clearColor()));

	let ui = Surface::new(
		(WIDTH as i32, HEIGHT as i32),
		true,
		Controls::default(),
		|_| {},
		|state| {
			prelude::view()
				.size_full()
				.child(prelude::dynamic(move || state.get().render()))
				.into_element()
		},
	);
	let canvas = ui.view();
	let content =
		NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, bounds.size));

	content.setWantsLayer(true);
	canvas.setFrame(content.bounds());
	content.addSubview(&canvas);
	native.setContentView(Some(&content));

	let a = pattern(0)?;
	let b = pattern(1)?;
	let handle = Host::new(native.clone(), canvas, |_| Fixture {
		ui,
		quick: None,
		material: None,
		tick: 0,
		pattern: a,
		next: b,
		source: None,
		marks: Vec::new(),
		pixels: None,
	});

	set_test_level(&native);

	native.setHasShadow(false);
	native.setHidesOnDeactivate(false);
	native.setIgnoresMouseEvents(true);
	handle
		.call(|view, h| {
			view.present(&h.view)?;
			h.changed();

			Ok::<_, Error>(())
		})
		.map_err(Error::msg)??;
	native.orderBack(None);

	Ok(handle)
}

async fn exercise(dir: &Path) -> Result<()> {
	let handle = open_fixture()?;
	let native = &handle.window;

	Timer::after(Duration::from_millis(90)).await;

	let recorder =
		Recorder::start(native.windowNumber() as u32, false).await.map_err(Error::msg)?;
	let mut report = Report::new(dir);
	// The bare second pattern is also a real, isolated ScreenCaptureKit source for scrolling.
	let mut seed = None;
	let mut original = None;
	let mut quick = None;

	for tick in iter::once(11).chain((0..8).flat_map(|cycle| {
		[0, 1, 2, 3, 4, 3, 4, 5, 6, 7, 8, 9, 10, 9, 11, 12]
			.map(move |step| cycle * Scene::ALL.len() + step)
	})) {
		handle
			.call(|v, h| {
				v.tick = tick;
				v.pixels =
					if Scene::at(tick) == Scene::Scroll { original.clone() } else { seed.clone() };
				v.quick = quick.clone();

				h.changed();
			})
			.map_err(Error::msg)?;

		let start = Instant::now();
		let mut found = false;
		let mut last = None;

		loop {
			while let Ok((_, pixels)) = recorder.frames.try_recv() {
				let image = pixels
					.crop(RectPoints::new(0, 0, WIDTH, HEIGHT))
					.ok_or_eyre("Could not decode window pixels")?
					.into_image();
				let native_tick = observe::tick(&image, 286);
				let control_tick = observe::tick(&image, 274);

				if native_tick == tick && control_tick == tick {
					found = true;

					if tick == Scene::Bare as usize && original.is_none() {
						original = Some(pixels);
					} else if tick == Scene::BareScrolled as usize && seed.is_none() {
						seed = Some(pixels);
						quick = Some(recorder.snapshot(MONITOR).await.map_err(Error::msg)?);
					}
				}
				if seed.is_some() {
					let reference =
						quick.as_ref().and_then(|snap| reference_grid(snap, native_tick));

					report.sample(native_tick, control_tick, &image, reference.as_ref())?;
				}

				last = Some((native_tick, control_tick, image));
			}

			if found && start.elapsed() > Duration::from_millis(40) {
				break;
			}
			if start.elapsed() > Duration::from_secs(3) {
				if let Some((a, b, im)) = last {
					im.save(dir.join("timeout.png"))?;

					eyre::bail!(
						"Step {tick} timed out reading native {a}, NSH {b}, frame {:?}",
						native.frame()
					);
				}

				eyre::bail!("Step {tick} did not receive a window image");
			}

			Timer::after(Duration::from_millis(4)).await;
		}

		report
			.step(!NSRunningApplication::currentApplication().isActive() && !native.isKeyWindow());
	}

	let quick = quick.ok_or_eyre("Missing Quick Screenshot")?;
	let crop = quick
		.crop(GlobalRect::new(0, 100, 120, 40))
		.ok_or_eyre("Quick Screenshot crop failed")?
		.into_image();
	let cool = crop.get_pixel(27, 20);
	let warm = crop.get_pixel(87, 20);

	eyre::ensure!(
		crop.dimensions() == (120, 40) && cool[2] > cool[0] && warm[0] > warm[2],
		"Quick Screenshot lost the original window image"
	);

	crop.save(dir.join("quick-crop.png"))?;

	println!("Quick Screenshot retained the window image and exported the expected 120x40 crop");

	report.finish()
}
