---
title: "Scroll Capture Architecture"
description: "How Rsnap adjusts the end of a scrolling screenshot and keeps live annotations on the same rows."
type: "Decision"
tags: [scroll-capture, stitching, rewind, annotation]
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.11.0
    at: 2026-12-25T19:11:18.493Z
sources:
  - id: openwiki-source-6523a502b466adc3db6ecdba
    resource: repo://apps/rsnap/src/macos/capture.rs
  - id: openwiki-source-780f5575b9e81cd6c89beaa0
    resource: repo://apps/rsnap/src/macos/editor.rs
  - id: openwiki-source-505157388f70290ed260266f
    resource: repo://apps/rsnap/src/macos/hdr.rs
  - id: openwiki-source-9ced39537bb9f4552489be42
    resource: repo://apps/rsnap/src/macos/overlay.rs
  - id: openwiki-source-5e4ceed454d1b898fdeac2f5
    resource: repo://apps/rsnap/src/macos/overlay/chrome.rs
  - id: openwiki-source-1c9c7fe9fed570c091d27ceb
    resource: repo://apps/rsnap/src/macos/overlay/layers.rs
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
  - id: openwiki-source-c4b7a77255b941df436ee763
    resource: repo://packages/rsnap-capture-core/src/frozen_overlay_export.rs
  - id: openwiki-source-ee01d7c3f8b9065fb0fd7e97
    resource: repo://packages/rsnap-capture-core/src/mosaic.rs
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-792c485732cb4e5e42584bdb
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching/registration.rs
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-25T19:11:18.493Z" }
---
# Scroll Capture Architecture

## Input routing decision

On 2026-05-10, Rsnap adopted a generic scrolling path that paired native wheel input with
ScreenCaptureKit frames and Rust overlap checks. That design forwarded wheel input through short
mouse passthrough windows. It addressed stitching errors such as false joins after a rewind and
large gaps near the end of a page.

Press **S** or choose **Scroll** on an editable selection. The full overlay stays in place.
Rsnap looks for the window below the center of the selection. It starts routing wheel input only
after it has a fresh image for the stitcher.

With permission to post events and a working event tap, Rsnap forwards vertical wheel input
to the source window while the overlay is visible and key. This requires the private Core Graphics
entry point for the window-relative location. The overlay keeps the pointer, so a user can hold
a pen stroke and scroll at the same time.

If forwarding is unavailable, Rsnap uses direct input without a permission prompt. With
**Pointer** active, scroll inside the selection. While a drawing tool is active, the overlay
receives the mouse input. Hold **⌥** between strokes to let the page receive gestures. Release
**⌥** to use the same tool again. The toolbar stays interactive.

## Frame sampling and export

The page can change after the user freezes the selection. Rsnap excludes the overlay from the
display filter. It waits for ScreenCaptureKit to confirm startup and deliver a complete frame.
A slow start keeps the same request active. This keeps wheel input and stitching on the same
timeline and avoids a switch between separate image sources.

macOS can take tens of seconds to supply the first frame. After one second the overlay shows
the elapsed time and explains what it is waiting for. A delay alone cannot identify the cause.
The 60-second limit allows a slow start to finish and bounds the wait if the request stalls.
Press **Esc** or click **×** to cancel the request and keep the selection. A timeout or an
error also keeps the selection available for another attempt.

The stream reader skips duplicate crop signatures. It sends cropped SDR frames or HDR samples
to a separate worker. The reader can collect the next overlap while the worker verifies the
previous frame. If the source window moves or changes size, Rsnap stops collecting rows and
lets the user save the capture so far.

ScreenCaptureKit already supplies frames at the display's pace. When the selection moves,
the overlay submits the verified position without waiting for another display tick. One Core
Animation transaction updates the size label, visible marks, toolbar glass and side preview.
A change under the toolbar alone can refresh the glass without replacing a pending position.
Repeated frames from the source do not add rows.

Only verified overlap with the last committed viewport can add rows. The stitcher tracks
the visible position separately. During a rewind it checks the adjacent viewport first.
This avoids a second search on most frames. A repeating section near the end of the page
could otherwise look like a new append while the user scrolls up.
If a fast scroll skips all overlap, Rsnap can still recognize a unique viewport in the stored
image. This moves the selected end without adding rows. If several positions match, or if the
page has changed, keep the last verified end. Suspend new marks until the visible rows align.

## Adjust the end of a scrolling screenshot

**Accepted and revised on 2026-12-25.**

Keep the full stitched image for the session. Use scrolling alone to set the end of the
capture. The user can correct an overshoot with the same gesture that caused it. The
bottom edge stays fixed, with no drag handle or hidden resize action.

- Scroll up to shorten the selected range. Scroll down to restore rows before adding new ones.
  Keep the first viewport and every active mark. The selected end is the lower of the
  verified viewport bottom and the bottom of the last mark. To shorten the image past
  that mark, undo the mark or use the scissors.
- Fit the side preview to the selected rows. Clip the stored thumbnail on the original
  sample grid. Show only the output dimensions so the user does not have to subtract a
  second pixel count. Returning to the same row restores the same preview and size.
  If overlap fails, keep the last verified range.
- **Pen**, **Arrow**, **Text**, **Spotlight**, and **Mosaic** keep capture active. The initial
  design stopped capture on tool selection. This prevented users from marking a row and
  continuing down the page. The editor now maps marks and undo history to page coordinates.
  If a user marks the first selection before starting, check alignment against the fresh
  frame before transferring those marks. On a mismatch, keep the original selection available.
- Press **Return** outside text entry or choose **Scroll** again to fix the length and
  review the same rows. Scrolling in review moves through the image. **X** finishes capture
  and selects the scissors for explicit row removal.

For example, mark line 30 of a log. Capture through line 120 and scroll back until line 100
is at the bottom. Scroll down to line 110 and save. The image includes the mark on line 30
and ends at line 110.

## Rendering and delivery

During capture the editor keeps the page dimensions and the visible offset. Sharing a full
snapshot at each step would force the stitcher to copy earlier rows on each append. A worker
renders a transparent annotation layer for the visible rows and a separate marked thumbnail.
Pixelation uses the same grid as export. Filtered masks include adjacent rows so viewport
edges do not become visible filter boundaries.

Review, copy, save, and text recognition stop input and drain pending frames. Each path uses
the same selected rows. Direct HDR output without annotations can end partway through the last
strip. Edited scroll images use the flattened image for PNG and text recognition. If direct
output fails, the user can continue in review with the edits intact.

## Validation

Use the [Scroll-Capture Recovery Plan](../runbook/scroll-capture-recovery-plan.md) to build the
smoke app and run the scoped desktop test. The test checks pointer ownership, reversible
shortening, live tools, and pixel agreement with an independent reference.
Use `--scroll-anywhere` to require forwarding.

## Prior-Art Findings

These findings informed the May 2026 design. The dated
[research record](../research/scroll-capture-prior-art-2026-05-10.md) preserves its provenance.

| Source | What matters | Rsnap decision |
| --- | --- | --- |
| ScrollSnap | Open-source Swift uses ScreenCaptureKit region screenshots, overlay mouse passthrough, a repeating capture timer, and Vision translational registration. | Copy the macOS shape: region capture, temporary overlay passthrough, and Vision as an offset proposal. Do not copy its correctness model: it advances the previous frame after failed registration and crops committed output on upward motion. |
| wayscrollshot | Captures the selected region continuously while the user scrolls, skips duplicate signatures, and appends only the new bottom slice after overlap proof. | Copy the universal loop: user scrolls naturally; capture runs continuously; stitching is fail-closed and append-only. |
| ShareX | Uses repeated rectangle captures, configurable scroll methods, duplicate-image stopping, best-match overlap, and bottom-edge ignore for sticky chrome. | Copy the idea that scroll capture is a loop with explicit stop/failure status and overlap search that ignores unstable edges. Do not make a platform-specific message/scrollbar path the only product path. |
| Xnip public guide | Documents same-portion matching and pausing when matching fails; warns about fast, dynamic, nonvertical, and upward scrolls. | Bad input must pause/no-op, not guess. Downward growth is the only committed direction. |
| CleanShot URL API | Exposes scrolling capture as a first-class mode, including auto-scroll parameters. | Product entry should be direct and obvious, but proprietary internals are not evidence for a required AX design. |

## Sources

- ScrollSnap: https://github.com/Brkgng/ScrollSnap
- wayscrollshot: https://github.com/jswysnemc/wayscrollshot
- ShareX scrolling capture: https://github.com/ShareX/ShareX
- Xnip scrolling capture guide: https://www.xnipapp.com/scrolling-capture/
- CleanShot URL API: https://cleanshot.com/docs-api

## Related concepts

The [Capture Session Contract](../spec/capture-session.md) defines visible behavior.
The [Scroll-Capture Recovery Plan](../runbook/scroll-capture-recovery-plan.md) defines the test procedure.
