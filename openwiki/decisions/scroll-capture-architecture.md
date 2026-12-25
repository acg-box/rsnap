---
title: "Scroll Capture Architecture"
description: "How Rsnap captures and stitches a scrolling region, and why the selected end should move independently of the stored image."
type: "Decision"
tags: [scroll-capture, stitching, rewind, annotation]
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.11.0
    at: 2026-12-25T14:54:12.902Z
sources:
  - id: openwiki-source-6523a502b466adc3db6ecdba
    resource: repo://apps/rsnap/src/macos/capture.rs
  - id: openwiki-source-780f5575b9e81cd6c89beaa0
    resource: repo://apps/rsnap/src/macos/editor.rs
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
  - id: openwiki-source-b190f13019461e62b45c869f
    resource: repo://apps/rsnap/src/macos/stream.rs
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-25T14:54:12.902Z" }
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

With Screen Recording alone, macOS delivers input directly to the application under the pointer
inside the selection. The toolbar keeps its controls. If Rsnap already has access to post events
and can install the event tap, the pointer can stay anywhere. Rsnap forwards vertical wheel input
to the source window while the overlay is visible and key. This requires the private Core Graphics
entry point for the window-relative location. If forwarding is unavailable, Rsnap uses direct input
without a permission prompt.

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

The worker reads the latest frame on each wakeup. It skips duplicate crop signatures, crops the
SDR frame or samples the HDR region, and updates the preview after a commit or a change in overlap
or viewport position. If the identified window moves or changes size, Rsnap stops gathering rows
and lets the user save the capture so far.

Pixel overlap determines which rows the stitcher can append. The stitcher records the last
verified viewport position separately from the full image. In v0.5.1, a user who scrolls up
and saves still gets the full image. Selecting an editing tool stops capture and opens the
stitched image at the top.

## Adjust the end of a scrolling screenshot

**Accepted on 2026-12-25. Implementation pending.**

Keep the full stitched image for the session. Let the user change the last row to include.
Scrolling can correct an overshoot of several screens without a new capture. A drag handle
gives precise control when the last line is already in view.

- **Capture.** Keep the start fixed. Scroll up to shorten the selected range. Scroll down
  to restore stored rows before adding new ones. During scrolling, use the verified position
  of the page to move the end. Ignore elastic rebound. If matching fails, keep the last
  verified range and show the recovery hint.
- **Fine adjustment.** Drag the bottom edge of the capture area to align it with a line of
  text. Show the boundary at full size. Dim excluded rows in the side preview. Keep the
  preview scale stable during a rewind so the user can see how much content is available.
- **Review and annotate.** Choose **Pointer**, press **Return**, or select an editing tool
  to finish capture at the current position. Keep the same content in view and activate the
  chosen tool immediately. Scrolling now moves through the image and leaves its length
  unchanged. Keep the scissors for explicit row removal, including cuts in the middle.
- **Output.** Use the same selected rows for the editor, copy, save, and text recognition.
  Keep **Space** and **⌘S** available during capture without an extra confirmation.

For example, capture through line 120 of a log. Scroll back until line 100 is at the bottom.
Scrolling down to line 110 restores ten lines. Selecting **Pen** there and scrolling up to
mark line 30 must leave line 110 as the last line in the saved image.

## Validation

Use the [Scroll-Capture Recovery Plan](../runbook/scroll-capture-recovery-plan.md) to build the
smoke app and run the scoped desktop test. The test checks pointer ownership during startup, preview growth, and
pixel agreement with an independent reference. Use `--scroll-anywhere` to require forwarding.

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
