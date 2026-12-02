<div align="center">

# Rsnap

A macOS screenshot app built with Rust and GPUI.

[![License](https://img.shields.io/badge/License-GPLv3-blue.svg)](https://www.gnu.org/licenses/gpl-3.0)
[![Language Checks](https://github.com/acg-box/rsnap/actions/workflows/language.yml/badge.svg?branch=main)](https://github.com/acg-box/rsnap/actions/workflows/language.yml)
[![Release](https://github.com/acg-box/rsnap/actions/workflows/release.yml/badge.svg)](https://github.com/acg-box/rsnap/actions/workflows/release.yml)
[![GitHub tag (latest by date)](https://img.shields.io/github/v/tag/acg-box/rsnap)](https://github.com/acg-box/rsnap/tags)
[![GitHub last commit](https://img.shields.io/github/last-commit/acg-box/rsnap?color=red&style=plastic)](https://github.com/acg-box/rsnap)
[![GitHub code lines](https://tokei.rs/b1/github/acg-box/rsnap)](https://github.com/acg-box/rsnap)

https://github.com/user-attachments/assets/ff2fe84f-f551-40e8-919c-66ae8a61f8e7

<img src="assets/readme/rsnap-settings-output.jpg" alt="File settings in Rsnap" width="690">

</div>

## Features in the published macOS app

- Menubar-only app (no Dock icon) on macOS.
- Global hotkey: `Alt+X` (macOS: Option-X).
- Quick screenshot hotkey: `Alt+Shift+X` (macOS: Option-Shift-X) for transient UI
  such as context menus and submenu stacks.
- Transparent capture-session overlay that blocks desktop interaction.
- New Screenshot shows the pointer coordinates and sRGB color as `#RRGGBB`. Quick Screenshot shows a halo at the pointer.
- Left click + drag freezes a selected region; a single left click freezes the hovered window or falls back to the active monitor fullscreen.
- Quick Screenshot preserves the frontmost app during selection. The frozen editor accepts keyboard commands. Closing the editor restores the previous app.
- In Frozen mode, a dragged-region capture can be dragged from inside the bright selection area to reposition it without resizing.
- In Frozen mode, `Space` copies the frozen screenshot to the clipboard and exits.
- In Frozen mode, Cmd+S (macOS) / Ctrl+S saves the screenshot to disk and exits.
- On macOS, Frozen mode can recognize text from the current capture and copy the result to the clipboard from the toolbar.
- Frozen toolbar tools include pointer, pen, arrow, text, mosaic, spotlight, undo, redo,
  auto-center, OCR, Scroll Capture for dragged-region freezes, copy, and save.
- `Esc` cancels capture.
- Glass HUD with Classic Glass fallback and Liquid Glass in release builds on supported macOS.
- Tab-triggered loupe sample and frozen-mode toolbar for quick action access.

## Rust implementation

The macOS application runs one GPUI event loop in `apps/rsnap`. Its capture overlay,
annotation toolbar, and settings use GPUI. The same Rust process calls ScreenCaptureKit
for display images, Core Graphics and AppKit for input and windows, and Sparkle for
updates. Vision text recognition runs in a separate invocation of the same executable.
AppKit composites an `NSGlassEffectView` behind the controls on supported systems.
Quick Screenshot puts the fixed image in an opaque window behind the input window.
The input window moves the halo to the latest AppKit pointer position. In New Screenshot,
the display link updates the halo, coordinate and color readout, and optional loupe together. Both modes preserve the order of mouse presses and releases.
The live overlay can open as soon as Quartz supplies the display geometry and
front-to-back window list. ScreenCaptureKit supplies the first color sample
asynchronously. The HUD displays the first available sRGB value immediately. The
loupe copies a small grid around the pointer from the captured pixel buffer.

`packages/rsnap-capture-core` owns capture-session transitions, selection geometry,
annotations, image export, and scroll stitching. The host passes Rust types directly
to this crate. Display coordinates are in points. The host converts the final selection
to backing pixels at the capture boundary.

Rsnap requires an Apple silicon Mac with macOS 14 or later. Liquid Glass requires macOS 26 or later.

To compare pointer motion against Swift v0.3.8, run
`node scripts/compare-hud-macos.ts`. The test loads the tagged capture view into a
background test window. It replays the same path through both views at twice the
display refresh rate. For a continuously updating source, run
`node scripts/compare-hud-macos.ts target/telemetry/hud-live --live-source`.
The filter includes only the test source window on a display-sized frame.
Add `--rust-only --appkit-input` to replay mouse events through the test
process’s AppKit queue. Add `--window-hover` to highlight a window or
`--window-boundary` to cross its edge on each sweep. The Rust-only replay
uses the cached Rust build and skips the Swift build. Use `--expanded-only` to time
the same pointer path with the loupe open in every round. In `motion.csv`, the Rust
halo and loupe rows count new positions seen at the halo and the sample grid center.

## Usage

### Installation

#### Download macOS Build

Download the latest macOS zip:

<https://github.com/acg-box/rsnap/releases/latest/download/rsnap-aarch64-apple-darwin.zip>

Unzip it and move `Rsnap.app` to `/Applications`. From v0.3.6, the app uses a Developer ID
Application signature from Chang Liu (team `4N949UKQ55`) and contains an Apple notarization ticket.

Open **Settings → About → Check for Updates…** to update with Sparkle. Under
**Automatic updates**, choose **Off**, **Check only**, or **Download**. The default is **Download**.

#### Build from Source

```sh
git clone https://github.com/acg-box/rsnap
cd rsnap

./scripts/build_and_run.sh run
```

### macOS permissions

The first screenshot opens Settings → General if Rsnap needs screen access.
Click **Request Access** under Screen Recording. If access is off,
click **Open System Settings** and turn on Rsnap. If Rsnap is missing, click **+** and
select Rsnap in Applications. If macOS asks, choose **Quit & Reopen**. Then use
your screenshot shortcut again.

The desktop regression driver also
requires permission to send mouse and keyboard input on the test Mac.

### Screenshot shortcuts

- New Screenshot: `Alt+X` (macOS: Option-X). Use this for the normal live capture overlay.
- Quick Screenshot: `Alt+Shift+X` (macOS: Option-Shift-X). Use this for transient UI that
  would disappear when another app activates, such as context menus and submenu stacks.
- In New Screenshot, `Tab` toggles the loupe. Quick Screenshot shows the pointer halo during selection.
- Press `C` to center a frozen selection. Rsnap first tries to move the frame at
  its original size. It can trim background to exclude outside content. If the
  move crosses a display edge or could cut selected detail, it keeps the original
  frame. Use `Cmd+Z` to undo a selection change or annotation and `Cmd+Shift+Z` to redo.
- Select the scrolling content and choose **Scroll**. Keep fixed sidebars outside
  the selection. Rsnap adds rows when it can verify the overlap. If the preview
  stops growing after a jump, return to the last captured section and scroll down.
- In Frozen mode, `Space` copies the frozen screenshot to the clipboard and exits.
- In Frozen mode, Cmd+S (macOS) / Ctrl+S saves the screenshot to disk and exits.
- `Esc` cancels capture.

### Screenshot format

Settings → Files → Screenshot format defaults to **SDR (PNG)**. On Apple silicon
with macOS 15 or later, **HDR (HEIC)** preserves highlights in selections,
annotations, and scrolling screenshots. HDR copies also include an SDR PNG
for apps that accept only PNG. OCR uses SDR in both modes.

### PNG compression

In Settings → Files, choose **Original** for uncompressed PNG, **Fast** for quick
lossless compression (default), or **Compact** for smaller PNG files. The choice
applies to saved and copied screenshots, including scroll captures. All three
preserve the original pixels, transparency, and display density.

## Development

Build on a Mac with Xcode, the Metal compiler, CMake, the repository Rust and Node versions,
and an Apple Development identity. The build script compiles the Rust executable,
checks the pinned Sparkle archive, and signs the app. The default output is
`target/rsnap-native-host/Rsnap.app`. Set `RSNAP_NATIVE_HOST_STAGE_DIR` to stage a second
copy. The bundle identifier is `ink.hack.rsnap`.

```sh
npm ci --ignore-scripts
npm run check
cargo make check-rust
cargo make test-rust
./scripts/build_and_run.sh --verify
python3 scripts/smoke/native-drag-edges-macos.py target/rsnap-native-host/Rsnap.app
```

The edge test drives the staged application on an unlocked desktop. It checks the
size and the outside pixel of 16 exported PNG files. The Rust desktop fixture runs
from the Cargo build cache. Desktop smoke hosts use a separate bundle identifier,
`ink.hack.rsnap.smoke`, for their preferences and macOS permissions. Use
`./scripts/build_and_run.sh smoke` to stage a reusable test app. When you supply a
release bundle, the test signs a temporary copy with the smoke identifier.

The scrolling fixture uses a separate window. The annotation checks run with Liquid Glass enabled.

Run the annotation and scrolling checks with
`python3 scripts/smoke/native-edit-scroll-macos.py target/rsnap-native-host/Rsnap.app`.
The test compares the stitched export with a separate capture of the same document.
For a visual comparison, run `scripts/smoke/native-appearance-macos.py` with the
released app and an output directory. Run it again with the staged app and a
different output directory. Pass `--compare-to` with the first directory and
`--require-identical` to fail the check when a pixel differs. Use
`--classic` on both runs to test Classic Glass. Run each desktop check separately
because it controls the keyboard and pointer. Press Command-Tab to switch apps and
stop the complete test. Physical keyboard and pointer input also stop the test. If macOS cannot
monitor the switch, the test exits before it opens a window.

Run `python3 scripts/smoke/native-glass-window-macos.py` to exercise Clear and Regular
Liquid Glass in a 480 × 292 window. You can keep using another application. The test
records only its own window, checks the rendered pixels and a Quick Screenshot crop,
and writes its images and frame measurements to `target/telemetry/glass-window`.

To measure pointer follow latency in an isolated 480 × 292 window, run
`cargo run --profile final-release -p rsnap --features hud-bench -- --bench-hud-window quick`.
Use `live` to sample a display stream. The benchmark uses the display’s native capture
resolution and one position update per display refresh. It measures the time until ScreenCaptureKit returns
the new halo position. The result includes the window recording delay. The benchmark
uses only its own windows and does not move the system pointer.

The Swift comparison records distinct halo, HUD, and loupe positions in window pixels.
`motion.csv` reports the observed FPS, frame gaps, and input-to-pixel latency.
It lists the longest gap during active input and the longest wait for the final
position separately.
`ticks.csv` records AppKit event receipt, Rust input handling, layer preparation,
and completion of the update. The target timestamp is empty for input-driven
updates and contains the display deadline for display-link callbacks. Compare
these timestamps with the first visible position in `presented.csv`.

Add `--display-witness` to record the same window through a second ScreenCaptureKit
stream. The display filter includes only the test window. Each row of
`observer-comparison.csv` counts input positions seen by one stream or by both
within one trial. During pointer motion, it also counts exact display timestamps
shared by both streams and how often they show different positions at those timestamps.
Use a separate single-stream run to measure FPS. The extra
stream adds compositor work.

To preview all five Settings tabs in both appearances, run
`cargo run -p rsnap -- --preview-settings target/telemetry/settings-redesign`.
The preview captures only its own window and leaves the keyboard and pointer available.

To compare saved images in the background, run
`python3 scripts/smoke/native-appearance-macos.py --offline --compare-to REFERENCE CANDIDATE`.
To check native Liquid Glass view transitions without opening a window, run
`cargo run -p rsnap -- --verify-glass` on macOS 26 or later. These checks,
`cargo make check`, and `scripts/perf/local.sh` leave the desktop free.

New Screenshot takes keyboard focus to display the active Liquid Glass controls.
The HUD samples the live display. Rsnap captures the image when you release the mouse.
Quick Screenshot captures the display before selection and leaves keyboard focus in
the source app while you select. Use it to capture open menus.
The editor uses
the same compositor for the preview and export. Use the menu to open Settings, check
for updates, or quit. Use `cargo run -p rsnap` to launch the unbundled executable
during development.

## Documentation

- Product and development overview: this `README.md`
- Canonical OpenWiki router: `openwiki/quickstart.md`
- Open Knowledge Format v0.1 bundle index: `openwiki/index.md`
- Normative specs: `openwiki/spec/index.md`
- Procedural runbooks: `openwiki/runbook/index.md`
- Current implementation references: `openwiki/reference/index.md`
- Durable design rationale: `openwiki/decisions/index.md`
- Research provenance and drift evidence: `openwiki/research/index.md` and
  `openwiki/evidence/index.md`
- OpenWiki policy and placement rules: `openwiki/policy.md`
- Repository-specific OpenWiki brief: `openwiki/INSTRUCTIONS.md`

## Support Me

If you find this project helpful and would like to support its development, you can buy me a coffee!

Your support is greatly appreciated and motivates me to keep improving this project.

- **Fiat**
    - [Ko-fi](https://ko-fi.com/hack_ink)
    - [Afdian](https://afdian.com/a/hack_ink)
- **Crypto**
    - **Bitcoin**
        - `bc1pedlrf67ss52md29qqkzr2avma6ghyrt4jx9ecp9457qsl75x247sqcp43c`
    - **Ethereum**
        - `0x3e25247CfF03F99a7D83b28F207112234feE73a6`
    - **Polkadot**
        - `156HGo9setPcU2qhFMVWLkcmtCEGySLwNqa3DaEiYSWtte4Y`

Thank you for your support!

## Appreciation

We would like to extend our heartfelt gratitude to the following projects and contributors:

- The Rust community for their continuous support and development of the Rust ecosystem.

## Additional Acknowledgements

- TODO

<div align="right">

### License

<sup>Licensed under [GPL-3.0](LICENSE).</sup>

</div>
