---
title: "Scroll-Capture Recovery Plan"
description: "Executable procedure and verification guidance for Scroll-Capture Recovery Plan."
type: "Runbook"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.9.0
    at: 2026-12-09T02:03:07.426Z
sources:
  - id: openwiki-source-79d9b10438446e2566065c9c
    resource: repo://apps/rsnap/examples/desktop_probe/input.rs
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-09T02:03:07.426Z" }
---
# Scroll-Capture Recovery Plan

Use this runbook to diagnose scroll input, a stalled preview, or an incorrect stitched export on macOS. The [Capture Session Contract](../spec/capture-session.md) specifies the expected behavior. The [Scroll Capture Architecture](../decisions/scroll-capture-architecture.md) describes the input and frame paths.

## Check entry and input

1. Drag a selection inside one scrollable window.
2. Keep the pointer still and press **S**. Check that the chooser appears and the capture overlay keeps the mouse hit target.
3. Choose **Scroll in Original Window**. Check for `capture.scroll_capture_started` with `mode=manual`. The chooser becomes a compact panel at the same position. Move the pointer to a scrollable part of the source window, then scroll. The pointer can be outside the selected crop while it remains over the source's scrollable area.
4. Click **Save** in the compact panel. Rsnap should save the stitched image and close the capture.

To test **Scroll from Anywhere**, choose that option in step 3. Grant event-posting access if macOS asks. Check wheel input inside the selection, over the toolbar, and outside the source window. Check that **⌘S** saves without changing focus.

## Check image growth

The frozen selection supplies the first frame. The scroll worker uses changed ScreenCaptureKit frames from the selected area. The stitcher adds rows after it verifies overlap with the last committed viewport. Wheel deltas only control scrolling.

If Rsnap displays **Return to the last captured section.**, scroll back to recover overlap. Check that upward scrolling and uncertain matches leave the accumulated image unchanged. Growing the image again requires verified downward overlap with the last committed viewport. The preview, copy, and save use the committed result.

## Run validation

Run the stitcher tests, then run the scroll smoke on an unlocked macOS desktop.

```sh
cargo test -p rsnap-capture-core scroll_stitching
app="$(scripts/build_and_run.sh smoke | tail -n 1)"
python3 scripts/smoke/native-edit-scroll-macos.py "$app" --scroll-only
# Optional forwarding check. This mode requires event-posting permission.
python3 scripts/smoke/native-edit-scroll-macos.py "$app" --scroll-only --scroll-anywhere
```

The default desktop smoke samples the WindowServer hit target around **S** and while the chooser becomes the compact panel. It checks that the panel receives wheel input over its own controls and the source scrolls directly when the pointer is over the source. It tests scroll and rewind from outside the selection and saves through the panel. The optional test checks wheel forwarding outside the source window and **⌘S** without forcing focus. Both tests compare the stitched export pixel for pixel with an independent reference. Use `scripts/smoke/macos.sh` when capture edges, annotations, and Liquid Glass also need testing.

For release validation, use a representative scrolling app to check toolbar entry, slow scrolling, a fast flick, upward rewind, and resumed growth after overlap returns. Observe the preview while scrolling and inspect the saved image for missing rows or seams.

## Stop conditions

Investigate the first failing stage before changing the stitcher:

- Wheel input fails to reach the source window, or pointer movement or clicks reach the background.
- The capture stream fails to produce usable frames of the selected area.
- Ordinary scrolling repeatedly loses overlap.
- The stitcher accepts a false join, changes the export during rewind, or creates a seam.

Keep the last committed image when overlap is uncertain.
