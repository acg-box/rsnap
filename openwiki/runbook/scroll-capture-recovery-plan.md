---
title: "Scroll-Capture Recovery Plan"
description: "Executable procedure and verification guidance for Scroll-Capture Recovery Plan."
type: "Runbook"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.9.0
    at: 2026-12-08T16:15:02.865Z
sources:
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-08T16:15:02.865Z" }
---
# Scroll-Capture Recovery Plan

Use this runbook to diagnose scroll input, a stalled preview, or an incorrect stitched export on macOS. The [Capture Session Contract](../spec/capture-session.md) specifies the expected behavior. The [Scroll Capture Architecture](../decisions/scroll-capture-architecture.md) describes the input and frame paths.

## Check entry and input

1. Drag a selection over scrollable content. Keep the center of the selection inside the part of the window you intend to scroll.
2. Choose **Scroll** or press **S**. If macOS requests permission, allow Rsnap to send scroll events in System Settings, then start Scroll Capture again.
3. Check for `capture.scroll_capture_started`. Move the pointer inside the selection, over the toolbar, and outside the selection. At each position, wheel input should scroll the same source window. Moving or clicking the pointer over the capture overlay must leave the background alone.
4. Press **⌘S** with the pointer outside the selection. Rsnap should save the stitched image and close the capture.

## Check image growth

The frozen selection supplies the first frame. The scroll worker uses changed ScreenCaptureKit frames from the selected area. The stitcher adds rows after it verifies overlap with the last committed viewport. Wheel deltas only control scrolling.

If Rsnap displays **Return to the last captured section.**, scroll back to recover overlap. Check that upward scrolling and uncertain matches leave the accumulated image unchanged. Growing the image again requires verified downward overlap with the last committed viewport. The preview, copy, and save use the committed result.

## Run validation

Run the stitcher tests, then run the scroll smoke on an unlocked macOS desktop.

```sh
cargo test -p rsnap-capture-core scroll_stitching
app="$(scripts/build_and_run.sh smoke | tail -n 1)"
python3 scripts/smoke/native-edit-scroll-macos.py "$app" --scroll-only
```

The desktop smoke starts Scroll Capture with **S**. It checks background pointer isolation, downward scrolling from three pointer positions, upward scrolling from outside the selection, and **⌘S** without forcing focus. It compares the stitched export pixel for pixel with an independent reference. Use `scripts/smoke/macos.sh` when capture edges, annotations, and Liquid Glass also need testing.

For release validation, use a representative scrolling app to check toolbar entry, slow scrolling, a fast flick, upward rewind, and resumed growth after overlap returns. Observe the preview while scrolling and inspect the saved image for missing rows or seams.

## Stop conditions

Investigate the first failing stage before changing the stitcher:

- Wheel input fails to reach the source window, or pointer movement or clicks reach the background.
- The capture stream fails to produce usable frames of the selected area.
- Ordinary scrolling repeatedly loses overlap.
- The stitcher accepts a false join, changes the export during rewind, or creates a seam.

Keep the last committed image when overlap is uncertain.
