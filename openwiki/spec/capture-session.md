---
title: "Rsnap Capture Session Contract"
description: "Normative requirements and invariants for Rsnap Capture Session Contract."
type: "Spec"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-07
verified:
  - by: openwiki/0.11.0
    at: 2026-12-25T16:56:56.118Z
sources:
  - id: openwiki-source-6523a502b466adc3db6ecdba
    resource: repo://apps/rsnap/src/macos/capture.rs
  - id: openwiki-source-b1a999a33b8f2e928027f156
    resource: repo://apps/rsnap/src/macos/capture/window_image.rs
  - id: openwiki-source-6c2ae84d0642db6366a3b18c
    resource: repo://apps/rsnap/src/macos/capture/windows.rs
  - id: openwiki-source-621b77884dc0e1fff93ed3ce
    resource: repo://apps/rsnap/src/macos/center.rs
  - id: openwiki-source-780f5575b9e81cd6c89beaa0
    resource: repo://apps/rsnap/src/macos/editor.rs
  - id: openwiki-source-e58e4b9690575e5ce49c3aac
    resource: repo://apps/rsnap/src/macos/hover.rs
  - id: openwiki-source-aef67f9cc4fbc36c461c5288
    resource: repo://apps/rsnap/src/macos/hover/sweep.rs
  - id: openwiki-source-9ced39537bb9f4552489be42
    resource: repo://apps/rsnap/src/macos/overlay.rs
  - id: openwiki-source-5e4ceed454d1b898fdeac2f5
    resource: repo://apps/rsnap/src/macos/overlay/chrome.rs
  - id: openwiki-source-872973dd9a88d0c6a9c02b2b
    resource: repo://apps/rsnap/src/macos/overlay/review.rs
  - id: openwiki-source-c5ee662e0763779cae2555f8
    resource: repo://apps/rsnap/src/macos/overlay/view.rs
  - id: openwiki-source-c268bdcf1f74a4d1f2221a6c
    resource: repo://apps/rsnap/src/macos/scroll.rs
  - id: openwiki-source-a1f6f94b41f43c209200b7dd
    resource: repo://apps/rsnap/src/macos/scroll/input.rs
  - id: openwiki-source-a559d90c4643fd3afae58e3b
    resource: repo://apps/rsnap/src/macos/selection.rs
  - id: openwiki-source-b190f13019461e62b45c869f
    resource: repo://apps/rsnap/src/macos/stream.rs
  - id: openwiki-source-fa028fce47030fb1da3e5a7d
    resource: repo://packages/rsnap-capture-core/src/auto_center.rs
  - id: openwiki-source-c4b7a77255b941df436ee763
    resource: repo://packages/rsnap-capture-core/src/frozen_overlay_export.rs
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-a4648eab7f1a0a1162e1e600
    resource: repo://packages/rsnap-capture-core/src/session.rs
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-25T16:56:56.118Z" }
---
# Rsnap Capture Session Contract

Purpose: Define the product-level normative contract for Rsnap capture flow, Frozen-mode
behavior, export readiness, and scroll-capture availability.

Status: normative

Read this when: You are implementing, reviewing, or validating capture behavior, live-mode
feedback, export flow, or scroll-capture availability.

Not this document: Platform window ownership, native host implementation strategy, or historical
macOS shell design. Use [`openwiki/spec/platform-host-boundary.md`](./platform-host-boundary.md) for the host/core boundary,
[`openwiki/reference/host-core-reset.md`](../reference/host-core-reset.md) for active migration context, and `openwiki/reference/` for
descriptive implementation notes.

Defines:
- capture-session entry, live-mode, frozen-mode, and export invariants
- the display-first Frozen contract
- the distinction between display readiness and export readiness
- the scroll-capture exposure gate and internal stitching contract
- the presence of Frozen-mode annotation state in session output
- the existence of a separate Frozen-toolbar layout contract for primary-toolbar anchoring

This repository currently ships macOS-first, but this contract is intentionally written at the
product level rather than binding itself to a particular window toolkit or shell structure.

## Architecture posture

- Rsnap product behavior must remain valid independently from any specific capture-window
  implementation strategy.
- Platform-native ownership of windows, focus, activation, cursor, IME, permissions, clipboard,
  save panels, OCR, and native capture capabilities is governed by
  [`openwiki/spec/platform-host-boundary.md`](./platform-host-boundary.md).
- Superseded implementation details such as passive AppKit shells, dedicated key-focus shells, or
  visible `winit` capture-window ownership are not part of this contract.

## Required behavior

1. Background app shell on macOS: no Dock icon while Settings is closed and no other ordinary app
   window is visible. Opening Settings may temporarily use a normal app/window activation policy;
   closing Settings must return Rsnap to the background menubar shell.
2. Global hotkey starts capture session (default `Alt+X`, macOS: Option-X) and can be customized
   from Settings.
3. The status menu's New Screenshot item must use the configured capture shortcut. Shortcut display
   strings must use platform-native names such as `Option-X`, not raw event names such as
   `alt+KeyX`.
4. The status menu must not expose Cancel Capture or Permissions entries. Capture cancellation is
   owned by in-session input such as `Esc` and secondary click; permission recovery is owned by
   Settings.
5. When the capture session UI is visible, underlying desktop content MUST NOT be interactive.
6. The visible capture UI should be transparent and non-dimming by default.
7. On macOS, Rsnap overlay, HUD, loupe, frozen toolbar, and scroll preview surfaces MUST remain
   externally capturable by system screenshot and screen-recording tools. Internal self-capture
   correctness comes from Rsnap's own capture filters and handoff logic, not window content
   protection.
   External tools being allowed to capture Rsnap UI is only a debugging/export affordance. Rsnap's
   own Frozen first frame MUST NOT capture Rsnap's live mask, dashed selection border, size badge,
   toolbar, loupe, or transitional Frozen UI into the frozen display image.
8. The product contract does not require any specific platform window implementation. Focus,
   cursor, keyboard, and IME correctness are mandatory outcomes, regardless of how the native host
   achieves them.
9. The quick screenshot shortcut (default macOS: Option-Shift-X) is a separate acquisition path for
   capturing transient UI such as right-click menus and submenu stacks. Quick screenshot MUST NOT
   activate Rsnap, make an overlay key/main, take first responder, or otherwise steal focus from the
   target app while the quick selection is armed or dragged. Any quick screenshot cursor feedback
   must be implemented without relying on overlay focus.

## Live mode

- Live mode presents a capture surface for the monitor under the cursor.
- Live mode uses a crosshair cursor immediately after capture activation so users can tell the
  screenshot surface is active before they freeze a selection.
- Live mode shows a HUD near the cursor with:
  - global cursor coordinates `x,y`
  - pixel color `rgb(r,g,b)` under the cursor
- During fast pointer movement, the live HUD and loupe must remain visually coherent; they MUST
  NOT flash through a solid white, blank, or material-only intermediate state.
- Hovering over a window in live mode immediately highlights the current target. The outline and
  the opening in the dimmed area share the target window's rectangle with four square corners.
  A 2.5-point band changes color and travels clockwise at 900 points per second. The band uses
  distinct light and dark palettes. With Reduce Motion, the dimmed surroundings still identify
  the target.
- Moving the pointer to live-mode desktop space with no recognized window MUST clear the window
  targeting outline and mask immediately; the previous recognized window must not remain highlighted
  as a stale target.
- Pressing the primary button in live mode MUST NOT clear, flash, or remove the current
  targeting mask/scrim while the pointer is still below the drag threshold. The hover target may
  be replaced by a drag preview only after the drag preview exists; there must be no blank
  mouse-down interval before release.
- Left click + drag freezes a cropped region on the cursor monitor.
- Live drag preview begins only after the native host has observed enough held-pointer movement to
  distinguish drag intent from ordinary click jitter. After that intent threshold is crossed, thin
  captures down to `1x1` pixels are valid frozen selections.
- Live drag preview chrome is owned by the overlay view that received the primary press. Other
  overlay views must not render the canonical drag preview, and preview strokes/scrims must be
  clipped to their owning overlay bounds; horizontal or vertical lines must never extend past the
  selection or leak toward the desktop edge.
- Releasing the primary button, canceling capture, or failing a freeze request MUST clear all
  host-local live-drag state before the next pointer move. A stale `live_selection_preview` kept
  for request handoff must not continue rendering as an active drag preview after release.
- If the primary-button release is observed by a different overlay view than the one that began
  the drag, the release still owns the whole live interaction: all overlay-local queued drag
  updates must be canceled, the owner preview must stop following the mouse, and no later queued
  `liveDragged` update may recreate the released preview.
- Left click without drag hit-tests the window under the cursor on the same monitor and freezes
  that window bounds.
- When selection starts on an app window, the capture keeps that window's identity. Normal and
  Quick Screenshot exports use the frozen pixels inside the window's native shape. Partially
  transparent contour pixels use the native window's colors to keep the desktop color out of
  the edge. Pixels outside the shape remain transparent or show the selected frame background.
- A one-point symmetric window border change keeps the frozen selection size. The native shape
  aligns to the same screen coordinates and leaves any surrounding pixels transparent.
- If the system cannot supply a matching window shape, the export uses the frozen screen crop.
- If no window is hit, the click path falls back to freezing the current monitor fullscreen.
- Secondary click cancels capture from live mode.
- Capture scope is single-monitor only for now. Cross-monitor region selection and cross-monitor
  window capture remain out of scope.

## Quick screenshot mode

- Quick screenshot mode exists to capture UI that would disappear when focus changes, including
  context menus and nested submenu surfaces.
- Quick screenshot mode MUST preserve the current frontmost app and focus chain while armed,
  selecting, canceling, or completing the quick selection.
- On macOS, quick screenshot overlays MUST remain non-key and non-activating. They may present
  captured pixels, selection chrome, and pointer guide chrome, but they MUST NOT take
  first-responder state, key-window state, application activation, or AppKit mouse delivery.
- The native host may use a platform event tap or equivalent host-owned input acquisition mechanism
  to intercept quick screenshot mouse and keyboard input without activating Rsnap.
- Quick screenshot mode should present the same selection chrome vocabulary as ordinary capture
  where that does not conflict with the no-focus requirement, including crosshair cursor feedback,
  scrim, dashed selection border, and size badge.
- On macOS, ordinary and quick screenshot paths should keep the native system cursor visible and
  render a small Rsnap-owned capture halo overlay from Rsnap-controlled layers. The halo should read
  as screenshot-mode feedback that pairs with the native cursor, not as a second replacement cursor.
- The small capture halo overlay should be shared between ordinary live capture and quick screenshot
  so both entry paths present the same pointer chrome.
- Quick screenshot selection rendering must keep drag updates localized to the active selection
  display and must not perform focus or z-order promotion inside the drag hot path.

## Focus, activation, and session cleanup

- Entering capture MUST NOT leave the target app permanently deactivated after the selection
  completes.
- On macOS, live drag and window-click entry into Frozen mode must restore the pre-capture target
  after selection instead of leaving Rsnap focused.
- Exiting capture must restore the originally captured frontmost application where the platform
  allows that behavior.
- Normal interaction must not require a visible Dock activation or an implementation artifact such
  as a temporary key/main window promotion just to complete ordinary capture flows.
- Session exit cleanup must ensure the next capture session does not inherit stale focus, stale
  key ownership, stale cursor ownership, or missing pointer input.
- When no active capture, live preview, Frozen handoff, scroll capture, or launch prewarm needs
  screen-monitoring streams, macOS live screen-monitoring resources MUST be released after the
  configured grace window, currently `3s`. Starting a new capture during that window may cancel and
  reuse the pending stream, but idle screen monitoring must not keep running indefinitely or appear
  to outlive the grace by multiple seconds without explicit telemetry explaining the delay.

## Frozen mode

- `Esc` and secondary click cancel capture. During scroll startup they cancel only the pending
  request and keep the selection.
- `Space` copies the frozen PNG of the selected region/window/fullscreen to the system clipboard,
  then exits.
- Cmd+S (macOS) / Ctrl+S saves the frozen PNG to disk, then exits.
- On macOS, Frozen mode may expose `Recognize Text`, which runs native OCR on the current frozen
  capture, copies the recognized text to the clipboard, and exits.
- In Frozen mode, the toolbar remains part of the floating HUD set. The live loupe is hidden after
  freeze and may be recreated only when a later live-mode transition needs it.
- In Frozen mode, only drag-created region selections may be repositioned by dragging inside the
  bright selected area and resized from edges and corners.
- Window-click captures and the fullscreen fallback when no window is hit are fixed selections:
  they MUST NOT show move/resize affordances, MUST NOT enter the open-hand/resize cursor state, and
  MUST NOT commit a frozen selection transform when dragged.
- Frozen editability is a property of the committed selection. It is true only for live drag region
  captures and false for point-selected window/fullscreen captures. All edits stay on the current
  monitor, and thin edited captures down to `1x1` remain valid.
- **C** centers the subject horizontally and vertically when both moves fit on the display and
  preserve the original detail. If only one axis can be centered safely, keep the other axis at
  its original position. If neither axis can be centered safely, keep the original selection.
  On a flat background, a color variation counts as background only if it matches the repeating
  pattern at both opposite margins. Each channel can differ from the sampled flat background by
  at most two levels on the 8-bit premultiplied RGBA scale. Isolated detail that differs from the
  background remains protected. The subject detector uses its own threshold for connected pixels.
- Frozen toolbar placement and expansion invariants are governed by
  [`openwiki/spec/frozen-toolbar-layout.md`](./frozen-toolbar-layout.md).
- Pen behavior is governed by [`openwiki/spec/annotation-pen.md`](./annotation-pen.md).

## Display-first Frozen entry

- On macOS, Frozen entry is display-first: entering Frozen mode MUST commit a display image in a
  single visible handoff instead of waiting on a later visible capture swap.
- The live-to-Frozen handoff MUST NOT flash through a blank surface, a mask/scrim-only state, or
  any other intermediate mode-switch artifact.
- The first visible Frozen toolbar MUST be installed with the first Frozen display handoff or
  immediately after it from already prepared display state. A first capture after app launch MUST
  NOT leave the user waiting for a visibly late toolbar while background capture streams warm up.
- The live-to-Frozen handoff MUST NOT show a doubled mask/scrim caused by capturing Rsnap's own
  capture UI into the frozen display image. Frozen-frame streams that were created before capture
  overlay windows became visible must be rebuilt or invalidated before their frames can be used for
  the first Frozen display image.
- Frozen-mode display readiness and export readiness are separate:
  - pointer drag/reposition, pen, arrow, text, spotlight, and toolbar visibility are
    display-driven
  - copy, save, OCR, mosaic, scroll capture when enabled, and any final-byte-dependent action are
    gated on export readiness
- Background region/fullscreen/window-background freezes SHOULD complete directly from a fresh
  live-stream snapshot when one is available.
- If no usable display-first path is available yet, the session may wait briefly for a follow-up
  display candidate before escalating to exceptional fallback behavior.
- Window matte freezes MAY seed display from a live-stream snapshot first and continue preparing
  export authority in the background. A later export-authority response MUST NOT overwrite an
  already-visible display image.
- Normal-path Frozen entry MUST NOT depend on hiding capture UI. Any hidden-window or equivalent
  fallback is exceptional, measurable, and outside the normal path.

## Scroll capture

Use the [Scroll-Capture Recovery Plan](../runbook/scroll-capture-recovery-plan.md) to verify this contract.

- Choose **Scroll** or press **S** on an editable region to start capture. Keep the full overlay
  in place and exclude it from the display capture. Use a fresh filtered image for the first
  viewport before sending wheel input to the source. If the selection already has marks,
  verify that the page is still aligned. On failure, keep the marked selection open.
  A selection with removed rows cannot start scroll capture.
- Wait for the original stream to start and supply a usable frame. Do not switch to separate
  screenshots during startup. See [Scroll Capture Architecture](../decisions/scroll-capture-architecture.md).
- Keep the interface responsive. If the request is still pending after one second, show the
  elapsed time and explain that Rsnap is waiting for macOS to capture the screen.
  **Esc** and the **×** button cancel the wait and preserve the selection.
- Stop waiting after 60 seconds. Distinguish a timeout from an error while preparing the first
  image or enabling scroll input. Keep the selection and tell the user to press **S** to retry.
- With Screen Recording alone, scroll inside the selection. Keep the toolbar interactive.
  With a drawing tool selected, show the **⌥** hint. Hold **⌥** between strokes to
  scroll, then release it to draw again with the selected tool.
- If Rsnap can forward events with existing access, route vertical wheel input to the source
  window below the center of the selection while the overlay is visible and key. Keep the
  pointer in place and allow scrolling during a stroke. If forwarding is unavailable,
  use direct scrolling without a prompt.
- If the identified window moves or changes size, stop gathering rows. Keep the image available
  for copy or save.
- Wheel deltas move the source viewport. Only verified image overlap can extend the stitched image.
- Pairwise image registration plus overlap proof between adjacent ordered frames is the
  source of truth for downward scroll progress, viewport reacquisition, and append eligibility.
- Only downward motion can append rows to the stored image. Keep its start fixed.
  A verified rewind shortens the selected range. Scroll down to restore the excluded
  rows before adding new ones. Keep at least the first viewport and all active marks.
  Fit the side preview to the selected rows and show a single output size in pixels.
  The preview and size must agree at the same verified position in either direction.
- **Pen**, **Arrow**, **Text**, **Spotlight**, and **Mosaic** must keep capture active.
  Anchor each mark to its page coordinates. Preserve undo and redo through review.
  Suspend drawing when the page has no verified position in the image.
- After an upward rewind, growth stays blocked until trustworthy proof reacquires the last
  committed viewport and then re-advances past the resume frontier.
- If pairwise proof is weak, ambiguous, stale, or otherwise not trustworthy, the system must fail
  closed: no append, no position advance, and no best-guess resume.
- The Liquid Glass toolbar must show the captured display on first reveal. Keep its backdrop
  current when the page moves, including when a gap prevents the stitcher from adding rows.
- The scroll preview MUST follow committed scroll progress from the stitched canvas at interactive
  cadence during active wheel input. If overlap proof is unavailable, the preview may pause rather
  than inventing movement, but it MUST NOT wait until the end of the gesture and then jump directly
  to the final viewport.
- Dense wheel input, smooth scroll, or faster-than-default scroll gestures do not weaken the image
  proof contract: Rsnap may skip unprovable intermediate frames, but any visible preview movement
  and any exported growth MUST come from committed stitcher state. The user-visible preview should
  update as proof-backed growth is committed instead of buffering all acceptable growth until the
  end of the gesture.
- Press **Return** outside text entry or choose **Scroll** again to fix the length.
  Keep the current viewport in review. Subsequent scrolling leaves the length unchanged.
  **X** or the scissors also finish capture and activate row removal.
- Use the same selected rows and annotations for preview, review, copy, save, and text
  recognition. Drain pending frames before fixing the range. Preserve edits in review
  if direct output fails.
- Outside text entry, **Space** copies, **⌘S** saves, **R** copies text, and **Esc**
  cancels an active drawing gesture or closes the capture.
- Run the deterministic stitcher tests and the focused native scroll smoke before a release
  acceptance run with a touchpad.

## HUD and control defaults

The current product surface includes three floating widgets:

- Main HUD (live info + action hint)
- Loupe (Tab-held magnified sample)
- Frozen toolbar (only visible in frozen + captured states)

Default settings:

- HUD opacity: `50` (stored `0.5`)
- HUD blur: `50` (stored `0.5`)
- Tint amount: `50` (stored `0.5`)
- Hue: `215` (stored `215.0 / 360.0`)
- Loupe activation: `Hold` (`Tab`)
- Loupe sample size: `Small (15x15)`
- Toolbar placement: `Bottom`

Slider semantics:

- Opacity / Blur / Tint are in `0..100` percentage points.
- Hue input is an integer degree value in `0..360`.
- The HUD widget controls are disabled when `Glass HUD` is off.

## Performance and redraw

- Live RGB/Loupe sampling should be frame-stream based rather than "take a screenshot on cursor
  move".
- Cursor tracking should keep the HUD aligned and keep hover/selection feedback responsive.
- Render cadence, performance scenarios, and tracking requirements are governed by
  [`openwiki/spec/performance.md`](./performance.md).

## Current non-goals

- Cross-monitor selection and cross-monitor window capture behavior.
- Rich editing workflows beyond the current frozen-toolbar tools and bounded annotation set.
