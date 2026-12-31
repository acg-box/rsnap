<div align="center">

<img src="apps/rsnap/assets/app-icon/generated/app-icon-default-preview.png" alt="" width="72">

# Rsnap

Capture a long page on your Mac. Keep the lines that matter and optionally mark the gaps.

**[Download for macOS](https://github.com/acg-box/rsnap/releases/latest/download/rsnap-aarch64-apple-darwin.zip)** ·
[Watch the 12s edit](https://acg-box.github.io/rsnap/#edit) ·
[Watch the 31s narrated walkthrough](https://acg-box.github.io/rsnap/#demo) ·
[Quick start](#quick-start) · [Development](#development)

[![License](https://img.shields.io/badge/License-GPLv3%20or%20later-blue.svg)](LICENSE)

[<img src="site/media/scroll.webp" alt="The side preview grows as Rsnap captures a scrolling page. Watch the full walkthrough." width="720">](https://acg-box.github.io/rsnap/#demo)

**⌥X** to start · **S** to scroll · **X** to cut · **Space** to copy · **⌘S** to save · **R** to copy text

</div>

## Quick Start

<a id="status"></a>

Rsnap runs on Apple silicon with macOS 14 or later. Liquid Glass requires macOS 26 or later.

<a id="usage"></a>
<a id="take-your-first-screenshot"></a>

1. Download the ZIP, open it, and move **Rsnap.app** to **Applications**. Open Rsnap from there. Its icon appears in the menu bar.
2. Press **⌥X**. If Rsnap needs screen access, follow the instructions in **Settings → General → Screen Recording**. In macOS, this permission is under **Privacy & Security → Screen & System Audio Recording**. If macOS asks you to quit and reopen Rsnap, do that before trying again.
3. Drag to select an area or click a window. Press **Space** to copy the image, **⌘S** to save it, or **R** to copy its text.

Open **Getting Started…** from the Rsnap menu bar icon to see these steps and your current capture shortcut.

## Capture and Edit

<a id="feature-highlights"></a>

| Action | How to use it |
| --- | --- |
| Area, window, or display | Press **⌥X**. Drag to select a rectangle. Click a highlighted window to keep its native outline when available. To capture the display, click the desktop with no window highlighted. |
| Pixel inspection | In **New Screenshot**, read the sRGB hex code under the pointer or press **Tab** for the 9 × 9 magnifier. The on-screen controls support Liquid Glass on macOS 26. |
| Capture an open menu | Open the menu, press **⌥X**, then drag around the menu. |
| Mark up a capture | Use the toolbar to add arrows, pen strokes, text, or a spotlight. Use **⌘Z** and **⌘⇧Z** to undo and redo. |
| Style an annotation | Select Pen, Arrow, Text, or Spotlight and choose a color. Drag the size value left or right, or click **−** or **+** for a smaller adjustment. |
| Hide a detail | Click **Mosaic**, select **Solid**, **Pixelate**, or **Blur**, then drag over the area. Drag a mask to move it. Use **Solid** (the default) for confidential information. |
| Refine the selection | Move or resize a dragged selection after capture. Press **C** to center the subject on each axis where it fits. |
| Capture a scrolling area | Drag to select the content, then press **S** or click **Scroll**. Scroll down inside the selection. The side preview shows the stitched image. Keep fixed sidebars outside the selection. |
| Shorten a scrolling screenshot | Scroll up until the last row you want is at the bottom. The preview shows the rows you will keep. The size label shows their width and height in pixels. Scroll down to restore rows. Rsnap keeps the first screen and all annotations. |
| Edit while scrolling | Use **Pen**, **Arrow**, **Text**, **Spotlight**, or **Mosaic** before or during scroll capture. Keep the tool selected as you scroll. Each mark stays on its original content. Press **⌘Z** to undo a mark. |
| Review a scrolling screenshot | Press **Return** or click **Scroll** again to fix the length. Scroll to review the image. Use **Space**, **⌘S**, or **R** at any time outside text entry. |
| Trim a screenshot | Press **X** or click the scissors, even while scrolling. Drag over the rows to remove. Release to shorten the image. Press **⌘Z** to undo. |
| Mark a cut | In **Settings → Capture**, turn on **Mark cuts in the middle of the image**. A divider shows where you removed content. Trimming the top or bottom leaves no divider. The setting is off by default. |
| Copy or save | Use **Space** or **⌘S**. Press **Esc** to close the capture. |

Scroll capture works with Screen Recording access. If the toolbar shows **Hold ⌥ to scroll**, hold **⌥** and scroll inside the selection. Release **⌥** to draw again. With permission to send scroll events, you can scroll anywhere, even during a pen stroke.

Edited scrolling captures and images with rows removed export as PNG, even if you selected HDR.

New installations save to the **Desktop** and apply the **Aurora** frame. Change the folder, file naming, and frame in **Settings → Files**. **Original**, **Fast**, and **Compact** PNG all preserve the captured pixels. **Fast** is the default. On macOS 15 or later, choose **HDR (HEIC)** to retain highlights on compatible displays. The default is **SDR (PNG)**.

### What’s new in v0.6.3

Rsnap now starts in the menu bar without flashing an icon in the Dock. Open **Settings** to show the Dock icon. Close the window to hide it.

### Scrolling screenshots and live previews

1. **Scroll back to shorten a screenshot.** If you go past the last line you want, scroll up. The preview and pixel dimensions change together. Scroll down to restore rows or capture more.
2. **Keep drawing as you scroll.** Use **Pen**, **Arrow**, **Text**, **Spotlight**, or **Mosaic** without ending the capture. Your annotations move with the page.
3. **Preview changes in Settings.** Try glass styles and tints in **Appearance**. Compare screenshot backgrounds in **Files**.

For a build log, cover your username with **Mosaic → Solid**, then scroll to the error. If you go too far, scroll back until the error is the last line in the preview. To remove lines in the middle, press **X** and drag across them. Press **Space** to copy or **⌘S** to save.

### App language

Open **Rsnap → Settings → General**. Use **Language** in the **App** section to select English, Simplified Chinese, Traditional Chinese, Japanese, Korean, Spanish, French, or German. The change takes effect immediately. Rsnap remembers your selection without changing the system language or text recognition.

Select **Follow System** to use the first supported language in your macOS language list. This is the default.

### Copy text from screenshots

Press **R** or use the text recognition button in the frozen toolbar. Rsnap copies the recognized text to your clipboard. Apple Vision is the default engine.

For screenshots with Japanese, simplified or traditional Chinese, English, French, Spanish, or other supported languages, try **PaddleOCR** in **Settings → General → Text recognition**. **Install and use** downloads and verifies about 31 MB of official PP-OCRv6 Small models. Both engines process the image on your Mac. You can switch back to Vision at any time. **Remove models** also deletes the downloaded files. See the [PaddleOCR language list](https://www.paddleocr.ai/latest/en/version3.x/algorithm/PP-OCRv6/PP-OCRv6.html).

### Updates and help

Check for updates in the menu bar or in **Settings → About**. Current releases are Developer ID signed and notarized. You can change updates and **Open Rsnap at login** in Settings.

- Read the [release notes](https://github.com/acg-box/rsnap/releases).
- [Report a problem](https://github.com/acg-box/rsnap/issues/new).
- View the [quick start](https://acg-box.github.io/rsnap/#getting-started).

## Development

Use `cargo make lint` to apply automatic fixes and `cargo make fmt` to format the source.

Run `cargo make check-deps` to check Rust dependencies with `cargo-machete` and
`cargo-deny` and to audit the npm lockfile without running install scripts.

Use Xcode, CMake, and an Apple Development signing identity for staged builds. Use the Rust, Node.js, and npm versions in `rust-toolchain.toml`, `.node-version`, and `package.json`. Follow the [local installation rules](AGENTS.md#local-macos-installations) for an installed copy.

For `cargo make test-release`, put OpenSSL 3 first on `PATH`. The release tests use it to generate Ed25519 keys.

```sh
npm ci --ignore-scripts
cargo make typecheck
cargo make lint
cargo make fmt
cargo make test-rust
./scripts/build_and_run.sh --verify
```

Run `./scripts/build_and_run.sh run` to build and open the app. The default staging path is `target/rsnap-native-host/Rsnap.app`. Use `RSNAP_NATIVE_HOST_STAGE_DIR` to set another output path. Desktop smoke tests use a separate app identity. The [performance runbook](openwiki/runbook/performance-validation.md) lists the tests that drive desktop input and the tests that run in background windows.

Run `cargo run -p rsnap -- --preview-settings target/telemetry/settings-preview` for light and dark images of the Settings panes. Use the [release runbook](openwiki/runbook/release.md) for the signed macOS build. See [OpenWiki](openwiki/quickstart.md) for the architecture, specifications, and test evidence.

Use `t!("English text")` for macOS interface text. Add the same English key and its translations to [Localizable.xcstrings](apps/rsnap/assets/Localizable.xcstrings). Keep shortcut identifiers and stored preference values separate from display text. To check a translation, build the app bundle and set the language for the preview process only.

```sh
./scripts/build_and_run.sh stage
target/rsnap-native-host/Rsnap.app/Contents/MacOS/RsnapNativeHost --preview-settings target/telemetry/settings-zh -interfaceLanguage zh-Hans
```

<a id="workspace-posture"></a>

### Project Layout

`apps/rsnap` contains the Rust macOS app, its assets, and the Sparkle configuration. NativeShell (NSH) renders the toolbar and Settings. AppKit hosts the windows, Liquid Glass, and native controls. The capture canvas uses Core Animation layers to update the selection, annotations, and preview together. A display link follows the active screen so that motion can use its available refresh rate. Image registration and export run outside the UI thread.

`packages/rsnap-capture-core` contains platform-neutral selection, annotations, image export, and scroll stitching. `tools/rsnap-perf` runs local performance checks against that library. Text recognition runs in a separate process.

<a id="appreciation"></a>
<a id="additional-acknowledgements"></a>

## Acknowledgements

[Native Shell](https://nsh.dev/) renders the toolbar and settings. [Sparkle](https://sparkle-project.org/) delivers app updates.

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

---

<div align="right">

### License

<sup>Licensed under [GPL-3.0-or-later](LICENSE).</sup>

</div>
