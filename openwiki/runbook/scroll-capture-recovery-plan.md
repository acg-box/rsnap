---
title: "Scroll-Capture Recovery Plan"
description: "Executable procedure and verification guidance for Scroll-Capture Recovery Plan."
type: "Runbook"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.11.0
    at: 2026-12-24T10:23:57.586Z
sources:
  - id: openwiki-source-9ced39537bb9f4552489be42
    resource: repo://apps/rsnap/src/macos/overlay.rs
  - id: openwiki-source-b190f13019461e62b45c869f
    resource: repo://apps/rsnap/src/macos/stream.rs
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-24T10:20:40.740Z" }
---
# Scroll-Capture Recovery Plan

Use this runbook to diagnose scroll input, a stalled preview, or an incorrect stitched export on macOS. The [Capture Session Contract](../spec/capture-session.md) specifies the expected behavior. The [Scroll Capture Architecture](../decisions/scroll-capture-architecture.md) describes the input and frame paths.

## Check entry and input

1. Drag a selection inside one scrollable window.
2. Keep the pointer still and press **S** or choose **Scroll**. Check that the full overlay stays in place and that `capture.scroll_capture_started` reports the input mode.
3. Scroll inside the selection. In `manual` mode, check that the toolbar blocks input to the page. In `anywhere` mode, also scroll over the toolbar and outside the source window.
4. Press **⌘S**. Check that Rsnap saves the stitched image and closes the overlay.

If startup fails, check the Rsnap log for `Scroll capture did not start` and the underlying error.
A slow stream can still supply a usable capture through filtered snapshots. The message
`Scroll capture started with a filtered snapshot` identifies this path. Check that the preview
can grow before the stream is ready and that it does not move backward when live frames arrive.

## Check image growth

The scroll worker starts from a fresh filtered image. The stitcher adds rows after it verifies overlap with the last committed viewport. Wheel deltas only control scrolling.

If Rsnap displays **Scroll back to the last captured area.**, scroll back to recover overlap. Check that upward scrolling and uncertain matches leave the accumulated image unchanged. Growing the image again requires verified downward overlap with the last committed viewport. The preview, copy, and save use the committed result.

## Run validation

Run the stitcher tests, then run the scroll smoke on an unlocked macOS desktop.

```sh
cargo test --locked -p rsnap macos::stream::startup
cargo test --locked -p rsnap-capture-core scroll_stitching
app="$(scripts/build_and_run.sh smoke | tail -n 1)"
python3 scripts/smoke/native-edit-scroll-macos.py "$app" --scroll-only
# Optional forwarding check. This mode requires event-posting permission.
python3 scripts/smoke/native-edit-scroll-macos.py "$app" --scroll-only --scroll-anywhere
```

The startup tests check the first frame, late callbacks, and startup errors. The desktop test checks pointer ownership, recovery after a gap, preview growth, and the saved pixels against an independent reference. It also checks the transition to editing. The optional flag requires wheel forwarding. Use `scripts/smoke/macos.sh` when capture edges, annotations, and Liquid Glass also need testing.

For release validation, use a representative scrolling app to check toolbar entry, slow scrolling, a fast flick, upward rewind, and resumed growth after overlap returns. Observe the preview while scrolling and inspect the saved image for missing rows or seams.

## Stop conditions

Investigate the first failing stage before changing the stitcher.

- Wheel input fails to reach the source window, or pointer movement or clicks reach the background.
- The capture stream fails to produce usable frames of the selected area.
- Ordinary scrolling repeatedly loses overlap.
- The stitcher accepts a false join, changes the export during rewind, or creates a seam.

Keep the last committed image when overlap is uncertain.
