---
title: "Settings and App Shell Contract"
description: "Normative requirements and invariants for Settings and App Shell Contract."
type: "Spec"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-08
verified:
  - by: openwiki/0.11.0
    at: 2026-12-26T14:34:44.382Z
sources:
  - id: openwiki-source-013aad9c90c8a08b77d02da2
    resource: repo://apps/rsnap/assets/Localizable.xcstrings
  - id: openwiki-source-46da2df92a0a43251439750a
    resource: repo://apps/rsnap/Cargo.toml
  - id: openwiki-source-6720d39e4143cffb40ffc6c3
    resource: repo://apps/rsnap/src/macos.rs
  - id: openwiki-source-a56266b6db0e8fcf443eb408
    resource: repo://apps/rsnap/src/macos/export.rs
  - id: openwiki-source-83991a16fe7096a599b1e15e
    resource: repo://apps/rsnap/src/macos/frame_effect.rs
  - id: openwiki-source-f20b73a5c6368b6746075f2c
    resource: repo://apps/rsnap/src/macos/material.rs
  - id: openwiki-source-c29ae7cb44ef79b033879110
    resource: repo://apps/rsnap/src/macos/material/classic.rs
  - id: openwiki-source-12c4f520be8b536707de26cf
    resource: repo://apps/rsnap/src/macos/onboarding.rs
  - id: openwiki-source-c5ee662e0763779cae2555f8
    resource: repo://apps/rsnap/src/macos/overlay/view.rs
  - id: openwiki-source-a1f6f94b41f43c209200b7dd
    resource: repo://apps/rsnap/src/macos/scroll/input.rs
  - id: openwiki-source-31e122e9e10e37e388e47872
    resource: repo://apps/rsnap/src/macos/settings.rs
  - id: openwiki-source-be04fa668d2a7ec4e81d23b9
    resource: repo://apps/rsnap/src/macos/settings/dashboard.rs
  - id: openwiki-source-3d4e678890ff916302289bba
    resource: repo://apps/rsnap/src/macos/settings/dashboard/files.rs
  - id: openwiki-source-ee83df585b1a96576f612a93
    resource: repo://apps/rsnap/src/macos/settings/dashboard/getting_started.rs
  - id: openwiki-source-adff3d3c8ad4a14fa699fcf3
    resource: repo://apps/rsnap/src/macos/settings/dashboard/text_recognition.rs
  - id: openwiki-source-160506cb20bac47c4f462304
    resource: repo://apps/rsnap/src/macos/settings/motion.rs
  - id: openwiki-source-d0a393a6fd899c5663bad355
    resource: repo://apps/rsnap/src/macos/settings/preview.rs
  - id: openwiki-source-2db5a64b6e6f2fc58ccc7cc0
    resource: repo://apps/rsnap/src/macos/settings/sample.rs
  - id: openwiki-source-d39ca36ffbbc9ddcb40c6474
    resource: repo://apps/rsnap/src/macos/settings/segments.rs
  - id: openwiki-source-918b0137947486e209ce5ca6
    resource: repo://apps/rsnap/src/macos/settings/swatches.rs
  - id: openwiki-source-0c9811a65b9e63e6defbd502
    resource: repo://apps/rsnap/src/macos/settings/widgets.rs
  - id: openwiki-source-c421ef106086b833257e7e73
    resource: repo://apps/rsnap/src/macos/settings/window.rs
  - id: openwiki-source-651d1fb6c9e49916a916ab51
    resource: repo://Cargo.toml
  - id: openwiki-source-c8b1a2a9f2113ec43d4066da
    resource: repo://Makefile.toml
  - id: openwiki-source-08f30d78cc21a871f36fe490
    resource: repo://packages/rsnap-capture-core/src/capture_frame.rs
  - id: openwiki-source-9fdd2cb5d2420778c6016ae8
    resource: repo://packages/rsnap-capture-core/src/capture_frame/rendering.rs
  - id: openwiki-source-cab15c5ddc9fa1b90859d34e
    resource: repo://scripts/build-macos.ts
generated: { by: "codex", at: "2026-12-26T14:34:44.382Z" }
---
# Settings and App Shell Contract

Purpose: Define the normative Settings, status-menu, shortcut, permission, and macOS app-shell
behavior for Rsnap.

Status: normative

Read this when: You are implementing, reviewing, or validating Settings, status-menu commands,
shortcut presentation, launch-at-login configuration, permission recovery, Dock activation policy,
or Settings window behavior.

Not this document: Detailed visual styling, implementation-specific AppKit/SwiftUI structure, or
capture-session behavior once capture has started. Use [`openwiki/spec/capture-session.md`](./capture-session.md) for
capture-flow behavior and [`openwiki/spec/platform-host-boundary.md`](./platform-host-boundary.md) for host/core ownership.

Defines:
- Settings window and app-shell behavior
- status-menu command placement
- shortcut configuration and presentation rules
- launch-at-login configuration
- permission recovery placement
- Settings interaction and default-size usability invariants

## App Shell

- Set `LSUIElement` to `true` in the app bundle so macOS keeps Rsnap out of the Dock
  from launch. A change in the app after launch can let the icon appear briefly.
- When Settings opens, use the regular activation policy for normal window and keyboard focus.
- When the user reopens Rsnap from the Dock or Finder, let AppKit restore existing windows.
  This keeps Settings from covering the Sparkle update window. Open Settings only if AppKit
  reports no visible windows. The **Settings** menu command still brings Settings to the front.
- When Settings closes, restore the accessory activation policy to hide the Dock icon.
- Capture sessions must not require visible Dock activation artifacts to begin, complete, cancel,
  copy, save, or restore focus.
- Settings must expose an Open at Login control that registers or unregisters Rsnap with macOS
  Login Items.
- Read the current login item status when the window becomes active and after a change.
  Offload the system query so it cannot delay input or page transitions. Show pending
  approval or an unavailable app when applicable.

In **Settings > General**, the **App** group places the **Language** row with **Open Rsnap at login**. The in-app selector switches the interface immediately. It offers **Follow System** and eight self-named languages. The languages are English, 简体中文, 繁體中文, 日本語, 한국어, Español, Français, and Deutsch. **Follow System** is the default. It uses the first supported language in the macOS language list. Rsnap stores an explicit language choice separately from macOS preferences. Switching languages preserves existing preferences and shortcut identifiers.

## Status Menu

- The status menu must expose New Screenshot, Quick Screenshot, Open Screenshots Folder,
  Getting Started, Check for Updates, Settings, and Quit.
- Open Screenshots Folder must open the configured output directory, creating it first when needed.
- Check for Updates must invoke the same Sparkle-backed update check flow as the About section.
- The status menu must not expose Cancel Capture. Capture cancellation is handled in-session by
  `Esc` and secondary click in both live and Frozen modes.
- The status menu must not expose Permissions as a separate menu item. Permission status and
  recovery live in Settings.
- New Screenshot must use the same configured shortcut as the global capture hotkey.
- Quick Screenshot must use the same configured shortcut as the quick screenshot hotkey.

## Settings Window

- Use a standard AppKit window with NativeShell controls. Keep the animation state for
  the lifetime of the window so a page change can interrupt a transition. Fade the new
  page from 62% to full opacity over 160 ms with cubic easing. Animate selection changes
  over 140 ms. Give a press faster feedback than a hover. When Reduce Motion is active,
  apply the final state immediately and keep the frame samples at their normal size.
- Settings uses one fixed 690 × 430 pt window. The sidebar lists General, Appearance, Capture,
  Files, and About in that order. It opens General until the user selects a different page.
- Use an inset Liquid Glass sidebar when macOS supports it. Keep a solid sidebar on older
  systems. Preserve the position of each row and expose its selected state in both layouts.
- Center a new Settings window in the visible area of the primary display. When the user
  opens Settings, bring the window to the front and give it keyboard focus so the first
  click selects a control. Reuse an open window without changing its position.
- Settings must be selectable by system screenshot/window-picking tools and by Rsnap's own window
  selector so normal selection effects can apply to it.
- Settings must support standard macOS shortcuts: `Command-W` closes the Settings window and
  `Command-Q` quits Rsnap.
- The Settings window background must not globally hijack drag gestures. Draggable controls and
  component hit testing must receive their own pointer gestures.

## Shortcut Settings

- The capture shortcut and quick screenshot shortcut configuration must be present in Settings.
- Shortcut display strings must use canonical platform names such as `Option-X` and
  `Option-Shift-X`.
- Raw event spellings such as `alt+KeyX` must not appear in user-facing shortcut fields,
  summaries, or menu shortcut labels.
- Shortcut controls must use click-to-listen behavior instead of requiring users to type raw
  shortcut strings. Clicking a shortcut value arms capture for the next supported key press,
  commits the canonical platform display string, and persists the result immediately.
- While a shortcut control is listening, `Esc`, the next mouse-down in Settings, or losing
  Settings-window focus must cancel listening without changing the stored shortcut.
- The default capture shortcut is `Option-X`.
- The default quick screenshot shortcut is `Option-Shift-X`.
- In live capture, plain `Tab` toggles the loupe on and off. Hold-to-show Tab behavior is not a
  supported setting.

## Default Configuration

- Capture shortcut: `Option-X`.
- Quick screenshot shortcut: `Option-Shift-X`.
- Open at Login: request macOS Login Items registration on the first production launch from
  Applications. Keep the previous setting on an existing installation.
- Output directory: `~/Desktop`.
- Output filename prefix: `Rsnap`.
- Output naming: timestamp.
- Capture frame preset: Aurora.
- Capture frame apply-to: all screenshots.
- Frozen toolbar placement: bottom.
- Frozen resize handles: outward.
- Live HUD hint keycap: enabled.
- HUD glass: enabled, `liquid_glass`, `clear`.
- `liquid_glass` resolves to Classic Glass when the native host is running before macOS 26 or
  was built without Liquid Glass API support.
- Classic Glass offers Soft and Frosted. Frosted is the default. Soft reduces the opacity of the
  native background material and keeps foreground controls opaque.
- HUD tint starts with no color and 0% strength. Restore defaults clears the tint settings.
- Loupe sample size: 9 × 9 pixels.
- Text recognition engine: Apple Vision.
- Sparkle update mode: install in release builds.

## Appearance Preview

Show the color readout below the tint controls. Update the sample when the user changes
the glass material, style, color or strength. Use the same readout and style settings as
the capture overlay, including the optional Tab hint. Keep the sample position, color and
background fixed within each theme so the user can compare settings without capturing
the desktop. The sample needs no input.

## Output Settings

- Files includes the save location, filename prefix and suffix, image format, frame preset
  and frame scope. Show the PNG compression options for SDR. If HDR is unavailable, give
  the hardware and system requirements the full width of the row.
- Show one row of labeled frame samples. Use the same miniature window in each sample
  so the user can compare backgrounds. Select a preset from its sample or its name.
  **None** shows the window without a frame and disables **Apply to**. Keep the saved scope.
- Use the export renderer for preset backgrounds. For **Wallpaper**, show an illustration
  until the preset is selected. Load the wallpaper thumbnail off the main thread so the
  other samples stay available. If the thumbnail is unavailable, use the same Aurora
  fallback as the exporter. The core crate owns thumbnail decoding and caching.
- The default frame scope covers all known capture sources, including display and scroll capture.
  The file settings also offer narrower scopes for users who want them.

## Permission Settings

- Settings must include a Permissions section.
- Screen Recording permission is required for the current native macOS capture host.
- Settings must present Screen Recording as required for native capture and Scroll Capture.
- Use existing access for scroll capture. When the system permits event posting and the
  source window can receive the events, forward vertical scrolling from the key overlay.
  Otherwise, let the user scroll inside the selection. With a drawing tool selected, hold
  **Option** between strokes for direct scrolling. Never request extra access to scroll.
- Quick Screenshot may use a platform event tap for no-focus shortcut and selection input. If the
  platform refuses that event tap, Quick Screenshot must fail closed and emit diagnostic telemetry;
  Settings must not present event-tap access as a required capture permission unless a dedicated
  recovery flow exists.
- General Settings shows Open Rsnap at login and the current Screen Recording status.
- To recover permission, choose **Open System Settings…**. In **Screen & System Audio Recording**,
  turn on Rsnap. If Rsnap is missing, use **+** to select `Rsnap.app` from Applications. Reopen the
  app if macOS requests it.
- Permission status refresh must be available without restarting Rsnap.

## Getting Started and Text Recognition

- A clean installation shows Getting Started when the user first opens General Settings or when
  the first capture needs permission. The status menu can open the guide again. Existing
  installations keep their preferences and can open the guide from the menu.
- When Screen Recording access is missing, Getting Started uses the Screen Recording card.
  Choose **Request Access…** or **Open System Settings…** to grant access. **Later** closes the
  guide and leaves the card under Permissions.
- **Install and use** downloads and verifies the official PP-OCRv6 Small models before it selects
  PaddleOCR. The download is about 31 MB. The recognition engines process the image on the Mac.
- The engine control can switch to Apple Vision with the models still installed. **Remove models**
  deletes the model files and selects Apple Vision again.

## About Settings

- Settings must include an About section.
- Read the version from `CFBundleVersion` in the running app. If that value is missing or
  is not a string, show the Cargo package version.
- Show the Rsnap icon, version and creator, Yvette Carlisle. Make the entire row
  clickable for each link to the [project](https://github.com/acg-box/rsnap),
  [issue tracker](https://github.com/acg-box/rsnap/issues) and [X account](https://x.com/acgski).
- Release builds must use Sparkle's standard updater UI and appcast format for macOS self-updates.
  GitHub Releases remains the distribution surface, but the Sparkle appcast at
  `https://github.com/acg-box/rsnap/releases/latest/download/appcast.xml` is the update-version
  authority for in-app update checks.
- The appcast must compare against the running app bundle's `CFBundleVersion`. The user-visible
  version should remain `CFBundleShortVersionString`.
- The About section must expose a Check for Updates action backed by Sparkle's standard check
  flow. When an installable update is available, Sparkle owns the native update window, download
  progress, install authorization if needed, and final install-and-relaunch action.
- The Check for Updates action must remain user-available even while Sparkle reports that a
  session is active, downloading, or preparing an update. That state must not gray out the user's
  entry point back into the update flow.
- The About section must expose one Auto Update mode control rather than separate Automatic Checks
  and Automatic Updates rows. The visible modes are Off, Notify, and Install.
- Off must disable Sparkle automatic checks and automatic downloads. Notify must enable Sparkle
  automatic checks without automatic downloads. Install must enable automatic checks and Sparkle's
  `automaticallyDownloadsUpdates` setting when automatic updates are available.
- Sparkle must use a 24-hour scheduled check interval, and each fresh app launch should request one
  immediate background check after the updater starts when the selected mode is Notify or Install.
- Install mode must keep Sparkle's automatic download/install behavior enabled and must invoke
  Sparkle's immediate install-and-relaunch handler after an automatic update is prepared. If a
  capture, quick screenshot, Settings window, or permission recovery guide is active, Rsnap must
  defer that handler until Rsnap returns to its idle menubar state. Rsnap must not add a separate
  custom update prompt for this automatic path.
- The Auto Update secondary text must use sentence case, must not read like download or install
  progress, and should display Sparkle's last successful check time while Notify or Install is
  selected. When Sparkle is not configured in a development build, the secondary text may state
  that the signed appcast is not configured.
- The About section must not display last checked as a separate row.
- The About section must not expose capture defaults or a Restore Defaults action.

## Default-Size Usability

- Each page must show its standard content without scrolling. This includes Files in SDR and
  Getting Started with or without Screen Recording access, even if the login item needs approval.
- Show primary setting labels, selected options, and standard value summaries in full.
  Use an ellipsis for long folder names, parent paths, and example filenames. Keep the
  Change button and the naming options visible.
- Measure localized segment labels before the first layout. Reserve the total width in
  NativeShell and use the same measurements in AppKit. Align adjacent controls to a shared
  column where the labels fit. Expand the click targets without stretching text. Keep each
  control inside its row throughout a page transition.
- Segmented controls and pill-like options must make the full visible option area clickable, not
  only the text glyphs.
- Settings must remain usable and legible in both light and dark macOS appearances.
