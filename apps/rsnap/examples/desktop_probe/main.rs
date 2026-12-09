//! Native input and display fixtures for the macOS desktop regression suite.
#![allow(unused_crate_dependencies)]

#[cfg(target_os = "macos")]
mod fixture;
#[cfg(target_os = "macos")]
mod input;
#[cfg(target_os = "macos")]
mod mask;
#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
	match std::env::args().nth(1).as_deref() {
		Some("mask") => mask::mask(),
		Some("check-display") => mask::check(),
		Some("mouse") => input::mouse(),
		Some("wheel") => input::wheel(),
		Some("watch-hit") => input::watch_hit(),
		Some("background") => fixture::background(false),
		Some("scroll-background") => fixture::background(true),
		Some("pasteboard") => fixture::pasteboard(),
		_ => {
			Err("Expected mouse, wheel, watch-hit, background, scroll-background or pasteboard."
				.into())
		},
	}
}
#[cfg(not(target_os = "macos"))]
fn main() {
	eprintln!("The desktop fixture requires macOS.");
}
