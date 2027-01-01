---
tags: [rsnap, runbook, scroll-capture-recovery-plan]
title: "Scroll-Capture Recovery Plan"
description: "Executable procedure and verification guidance for Scroll-Capture Recovery Plan."
type: "Runbook"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.11.0
    at: 2027-01-01T06:35:54.935Z
sources:
  - id: openwiki-source-79d9b10438446e2566065c9c
    resource: repo://apps/rsnap/examples/desktop_probe/input.rs
  - id: openwiki-source-780f5575b9e81cd6c89beaa0
    resource: repo://apps/rsnap/src/macos/editor.rs
  - id: openwiki-source-9ced39537bb9f4552489be42
    resource: repo://apps/rsnap/src/macos/overlay.rs
  - id: openwiki-source-5e4ceed454d1b898fdeac2f5
    resource: repo://apps/rsnap/src/macos/overlay/chrome.rs
  - id: openwiki-source-872973dd9a88d0c6a9c02b2b
    resource: repo://apps/rsnap/src/macos/overlay/review.rs
  - id: openwiki-source-c268bdcf1f74a4d1f2221a6c
    resource: repo://apps/rsnap/src/macos/scroll.rs
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-792c485732cb4e5e42584bdb
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching/registration.rs
  - id: openwiki-source-a4648eab7f1a0a1162e1e600
    resource: repo://packages/rsnap-capture-core/src/session.rs
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-25T19:23:12.606Z" }
---
# Scroll-Capture Recovery Plan

Use this runbook to diagnose scroll input, a stalled preview, or an incorrect stitched export on macOS. The [Capture Session Contract](../spec/capture-session.md) specifies the expected behavior. The [Scroll Capture Architecture](../decisions/scroll-capture-architecture.md) describes the input and frame paths.

## Check entry and input

1. Drag a selection inside one scrollable window.
2. Keep the pointer still and press **S** or choose **Scroll**. Check that the full overlay stays in place and that `capture.scroll_capture_started` reports the input mode.
3. Scroll inside the selection. In `manual` mode, check that the toolbar blocks input to the page. In `anywhere` mode, also scroll over the toolbar and outside the source window.
4. Press **⌘S**. Check that Rsnap saves the stitched image and closes the overlay.

## Check live annotations and the selected end

1. Mark a row with **Pen** before you start scroll capture. Start capture on the same page.
   Check that the stroke stays on that row. Repeat with the first stroke after startup.
2. Keep **Pen** selected. In `anywhere` mode, scroll during a stroke. In `manual` mode,
   release the mouse button and hold **⌥** to scroll inside the selection. Release **⌥**
   and draw again. Check that no drawing click reaches the source.
3. Cover a detail on a later row with **Mosaic → Solid**. Scroll down several more rows.
   Note the preview and output dimensions. Scroll past the last wanted row. Scroll back up
   to the same row and check that the preview and dimensions match the first reading.
   Scroll down partway to restore rows.
4. Scroll up past the mask. Check that the output still includes it. Press **⌘Z** to undo
   the mask and **⇧⌘Z** to restore it. The first viewport always stays in the output.
5. Save and inspect the image. Check the final row and both marks. Repeat with **Return**
   outside text entry to review the image. Scrolling in review must leave the length fixed.
6. Start a new scroll capture and point to the scissors. Check that the hint explains
   how to shorten the image by scrolling up and that cutting ends capture. Press **X**
   and remove a band of rows. Point to the disabled **Scroll** button. Check that its
   hint explains how to review the image.

## Diagnose a slow start

After one second, check that the overlay shows the elapsed time while it waits for macOS.
Press **Esc** or click **×** to cancel the wait. Check that the selection stays in place.
Press **S** to try again. On success, check `elapsed_ms` in `capture.scroll_capture_started`.

If startup fails, match the message to the log. Check the elapsed time and any system error.
A long wait alone does not establish high system load.

| Message | Log entry | What to check |
| --- | --- | --- |
| Screen capture timed out. | `Scroll capture startup timed out` | The request was still pending at 60 seconds. |
| Could not capture the selected area. | `Could not prepare the first scroll frame` | Check the stream and the first image of the selection. |
| Could not enable scrolling. | `Could not enable scroll input` | Check input routing after the first image arrived. |

In each case, press **S** to retry with the same selection.

## Check image growth

The scroll worker starts from a fresh filtered image. The stitcher adds rows after it verifies overlap with the last committed viewport. Wheel deltas only control scrolling.

If Rsnap displays **Scroll back to the last captured area.**, return to a known row.
Check that an uncertain match preserves the last verified range. A verified rewind
shortens the output and retains the excluded rows. New growth requires verified downward
overlap with the last committed viewport. Check that the preview, copy, and save agree.

Scroll up by more than one viewport inside a long capture. A unique match with saved rows
can restore the visible position. Check a repeating list too. If several positions match,
the output must stay at the last verified end.

## Run validation

Run the stitcher tests, then run the scroll smoke on an unlocked macOS desktop.

```sh
cargo test --locked -p rsnap macos::scroll::tests
cargo test --locked -p rsnap macos::editor::tests
cargo test --locked -p rsnap-capture-core scroll_stitching
app="$(scripts/build_and_run.sh smoke | tail -n 1)"
python3 scripts/smoke/native-edit-scroll-macos.py "$app" --scroll-only
# Optional forwarding check. This mode requires event-posting permission.
python3 scripts/smoke/native-edit-scroll-macos.py "$app" --scroll-only --scroll-anywhere
```

The startup tests simulate a frame after 42 seconds, a timeout at 60 seconds, and immediate
success or failure. The desktop test checks pointer ownership, recovery after a gap, preview
growth, and the saved pixels against an independent reference. It checks both a cut in the
middle and a trim from the bottom point of a Retina image.

Check the Pen stroke on screen after scrolling, after Undo and after Redo. If both clicks
fail, the saved image alone cannot reveal the failure. The input probe waits for the
primary button to be up before it exits.

The optional flag requires wheel forwarding. Use `scripts/smoke/macos.sh` when capture
edges, annotations, and Liquid Glass also need testing.

For release validation, use a representative scrolling app to check toolbar entry, slow scrolling, a fast flick, upward rewind, and resumed growth after overlap returns. Observe the preview while scrolling and inspect the saved image for missing rows or seams.

## Stop conditions

Investigate the first failing stage before changing the stitcher.

- Wheel input fails to reach the source window, or a drawing click reaches the background.
- The capture stream fails to produce usable frames of the selected area.
- Ordinary scrolling repeatedly loses overlap.
- The stitcher accepts a false join, discards stored rows during rewind, or creates a seam.
- A mark moves to another row, or the saved rows differ from the preview or size label.

Keep the last verified range when overlap is uncertain.
