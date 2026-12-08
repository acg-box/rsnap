---
title: "Scroll Capture Architecture"
description: "Accepted rationale, alternatives, and consequences for Scroll Capture Architecture."
type: "Decision"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.9.0
    at: 2026-12-08T16:15:02.865Z
sources:
  - id: openwiki-source-9ced39537bb9f4552489be42
    resource: repo://apps/rsnap/src/macos/overlay.rs
  - id: openwiki-source-c5ee662e0763779cae2555f8
    resource: repo://apps/rsnap/src/macos/overlay/view.rs
  - id: openwiki-source-c268bdcf1f74a4d1f2221a6c
    resource: repo://apps/rsnap/src/macos/scroll.rs
  - id: openwiki-source-a1f6f94b41f43c209200b7dd
    resource: repo://apps/rsnap/src/macos/scroll/input.rs
generated: { by: "codex", at: "2026-12-08T16:15:02.865Z" }
---
# Scroll Capture Architecture

## Input routing decision

On 2026-05-10, Rsnap adopted a generic scrolling path that paired native wheel input with
ScreenCaptureKit frames and Rust overlap checks. That design forwarded wheel input through short
mouse passthrough windows. It addressed stitching errors such as false joins after a rewind and
large gaps near the end of a page.

The 2026-12-08 input change keeps the capture overlay key and preserves its pointer hit region.
Mouse movement and clicks stay with the overlay. A session event tap handles wheel input while
the overlay is visible and key. At entry, Rsnap chooses the window beneath the center of the
selection. It posts a copy of each wheel event to that window with a window-relative location.
This preserves the deltas and gesture phases. The pointer can stay anywhere, including over the
toolbar or outside the selection.

Scroll Capture uses Screen Recording for its ScreenCaptureKit frames. It also requests macOS
permission to post wheel events to the source app. The routing code uses a private Core Graphics
entry point for the window-relative location. If that entry point is unavailable, Scroll Capture
reports that it is unavailable on that macOS version. If macOS denies event-posting access, the
overlay gives instructions to grant access and try again.

## Frame sampling and export

The toolbar and plain `s` use the same native start path for an editable dragged-region freeze.
The first frozen crop seeds the stitcher. The Rust host opens a scroll feed and observes the latest
ScreenCaptureKit frame on stream wakeups. It skips duplicate crop signatures, crops the SDR frame
or samples the HDR region, and updates the preview after a commit or a change in overlap status.

Pixel overlap determines which rows the stitcher can append. The wheel event moves the source
viewport. The stitcher grows the committed image downward. Moving back up changes the observed
viewport position and preserves the committed image for copy or save.

## Validation

Use the [Scroll-Capture Recovery Plan](../runbook/scroll-capture-recovery-plan.md) to build the
smoke app and run the scoped desktop test. The test checks the pointer guard, wheel routing
inside and outside the selection and over the toolbar, upward motion, saving by keyboard, and
pixel continuity in the stitched image.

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
