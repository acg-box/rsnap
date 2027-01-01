---
tags: [rsnap, spec, performance]
title: "Rsnap Performance Contract"
description: "Normative requirements and invariants for Rsnap Performance Contract."
type: "Spec"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.11.0
    at: 2027-01-01T06:35:54.935Z
sources:
  - id: openwiki-source-6720d39e4143cffb40ffc6c3
    resource: repo://apps/rsnap/src/macos.rs
  - id: openwiki-source-6523a502b466adc3db6ecdba
    resource: repo://apps/rsnap/src/macos/capture.rs
  - id: openwiki-source-a199ad02e4615c90ebb788fa
    resource: repo://apps/rsnap/src/macos/host.rs
  - id: openwiki-source-9ced39537bb9f4552489be42
    resource: repo://apps/rsnap/src/macos/overlay.rs
  - id: openwiki-source-5e4ceed454d1b898fdeac2f5
    resource: repo://apps/rsnap/src/macos/overlay/chrome.rs
  - id: openwiki-source-b56870552fee6f0ed99ad428
    resource: repo://apps/rsnap/src/macos/overlay/display_clock.rs
  - id: openwiki-source-c5ee662e0763779cae2555f8
    resource: repo://apps/rsnap/src/macos/overlay/view.rs
  - id: openwiki-source-524f05cd36d21b9a28db22b6
    resource: repo://apps/rsnap/src/macos/platform.rs
  - id: openwiki-source-c268bdcf1f74a4d1f2221a6c
    resource: repo://apps/rsnap/src/macos/scroll.rs
  - id: openwiki-source-160506cb20bac47c4f462304
    resource: repo://apps/rsnap/src/macos/settings/motion.rs
  - id: openwiki-source-918b0137947486e209ce5ca6
    resource: repo://apps/rsnap/src/macos/settings/swatches.rs
  - id: openwiki-source-b190f13019461e62b45c869f
    resource: repo://apps/rsnap/src/macos/stream.rs
  - id: openwiki-source-fbe750afe6367c830c89ca8d
    resource: repo://scripts/compare-hud-macos.ts
  - id: openwiki-source-a0077d2389ee311b71042b22
    resource: repo://scripts/perf/hud-report.ts
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
generated: { by: "codex", at: "2026-12-25T19:11:18.493Z" }
---
# Rsnap Performance Contract

Purpose: Define the normative performance-tracking contract for Rsnap so render cadence,
measurement surfaces, thresholds, and known contract gaps are explicit and shared across code,
benchmarks, smoke harnesses, and tracker issues.

Status: normative

Read this when: You are implementing, reviewing, or validating render scheduling, overlay redraw,
live/loupe responsiveness, component render benchmarks, or scroll-capture performance tracking.

Not this document: Step-by-step benchmark procedures, smoke-run instructions, or descriptive
implementation notes. Use `openwiki/runbook/` for procedures and `openwiki/reference/` for current
implementation context.

Primary procedures:
- [`openwiki/runbook/performance-validation.md`](../runbook/performance-validation.md) for repo-native performance command entrypoints
- [`openwiki/runbook/scroll-capture-benchmarks.md`](../runbook/scroll-capture-benchmarks.md) for scroll-capture benchmark fixtures and baseline
  use

Defines:
- the active render cadence contract for Rsnap UI and overlay paths
- the tracked performance scenarios and their primary metrics
- the distinction between target cadence, diagnostic thresholds, and coarse smoke gates
- the current cadence implementation status and any known gap against the agreed contract

## Scope

This contract applies to performance tracking for actively rendered Rsnap surfaces:

- live overlay redraw
- HUD and loupe movement while live
- frozen-mode floating UI that redraws in response to active interaction
- render-heavy component paths that should be benchmarked against the same frame-budget family
- scroll-capture hot paths that need deterministic benchmark coverage even when they are not
  driven by live GUI cadence

This contract does not require idle surfaces to redraw continuously when there is no interaction
or animation.

## Cadence classes

Measure presentation and source updates separately. A display refresh is an opportunity to
present a frame. It does not prove that the application displayed new content.

### Display presentation

Target the maximum refresh rate of the screen that contains the capture. Calculate the
frame budget as 1,000 ms divided by that rate. If the rate is unavailable, let macOS
choose the display-link schedule.

| Screen | Time per refresh |
| --- | --- |
| 165 Hz | 6.06 ms |
| 120 Hz | 8.33 ms |
| 60 Hz | 16.67 ms |

Apply this target to the pointer, HUD, loupe, selection, toolbar and animated controls.
Use the capture screen's display link to combine pointer updates. Pause it when there is no
work. NativeShell drives animations for the controls. Preserve the system Reduce Motion
preference in Settings.

### Source updates

The color readout and loupe in a normal capture use the initial image. The performance
harness can also exercise a live pointer stream. The scroll stream requests the selected
region plus space for both toolbar positions. Let ScreenCaptureKit deliver available frames.
A source app can update more slowly than the display.

Keep the stream reader available while a worker matches the cropped image. On each display
update, show the latest verified position. Do not add rows to meet a frame rate.

### One-shot handoff latency

Use the original still for the handoff from live to frozen selection. A window click can
request the native window contour. The visible pixels must stay those of the original
selection. A region selection must not wait for a second screenshot.

Present the selection, toolbar and surrounding scrim together. Check first use as well as
repeated captures. Measure the time from selection release to the first visible, usable
toolbar. A submission timestamp alone cannot establish that the controls accepted input.

This cadence contract is normative even when current logs or smoke harnesses use coarser warning
thresholds.

## Measurement model

The performance contract distinguishes three layers:

1. Target cadence
   - The per-surface target frame interval defined by the active render cadence contract.
   - This is the standard that implementation and benchmark work should aim to satisfy.
2. Diagnostic thresholds
   - Structured timing or warning thresholds emitted by the runtime.
   - These are useful for localizing regressions, but they do not by themselves prove cadence
     compliance.
3. Smoke gates
   - Coarse pass/fail thresholds used by automated GUI smoke.
   - These catch gross regressions and instability, but they are not a substitute for direct
     cadence-aware benchmarks or phase timing.

## Tracked scenarios

### Scenario 1: live overlay, HUD, and loupe interaction

Surface:
- live overlay redraw
- HUD movement
- loupe movement
- live cursor sample apply path

Primary metrics:
- effective active redraw cadence against the display-bound target frame budget
- phase timings for redraw-related work
- time from input to the corresponding visible pixels
- consecutive repeated frames and the time to display the final input

Run `node scripts/compare-hud-macos.ts OUTPUT --check`. Check Quick Screenshot,
the live HUD and the expanded loupe separately. The same command checks both Liquid Glass
styles in test windows.

### Scenario 2: render-heavy component paths

Surface:
- native host chrome, loupe, and toolbar paths that remain visible to users during live or frozen
  capture
- any future deterministic UI benchmark surfaces added for native-host rendering hot spots

Primary metrics:
- live frame timing and redraw stability for representative component render scenarios
- phase timings where benchmark design can isolate UI build, tessellation, upload, or command
  encoding work

Required measurement style:
- dedicated macOS smoke today, with deterministic component baselines added only when they measure
  the native-host path directly

Use `scripts/smoke/macos.sh` to exercise the actual app. Compare the appearance of two
builds with `scripts/smoke/native-appearance-macos.py`. Repeat with `--classic` for both
builds when the material or window hierarchy changes.

### Scenario 2a: frozen selection transform drag

Surface:
- frozen selection chrome while moving or resizing an editable frozen selection
- the frozen toolbar and its material/content views while they follow the active selection

Required behavior:
- repeated transform samples that clamp to the same selection rectangle must not refresh the overlay
- pointer dispatch must keep drag delivery independent from hover delivery and must drop stale
  queued hover work when active drag input arrives
- toolbar movement caused by pure frame translation should move existing AppKit views/layers; it
  should not synchronously redraw toolbar content, relayout Liquid Glass, or resample scroll toolbar
  backdrops unless content, size, material settings, or first-visible state changed
- the active overlay window invalidates only its local dirty region during a transform; selection
  movement outside a given window must not force that window to perform a full redraw or imply
  cross-screen selection transform support

### Scenario 3: scroll-capture and image-processing hot paths

Surface:
- scroll stitching
- overlap or fingerprint matching
- image-helper hot paths used in scroll capture

Primary metrics:
- deterministic benchmark results on fixed fixtures
- instruction-count or stable wall-clock comparisons, depending on the selected benchmark surface

Required measurement style:
- non-GUI benchmark coverage that does not depend on desktop automation

### Scenario 4: active scroll-capture UI cadence

Surface:
- active scroll toolbar Liquid Glass backdrop sampling
- scroll minimap/preview updates during wheel input
- live-frame sampling used to feed visible scroll capture progress

Primary metrics:
- toolbar backdrop refresh gap against the display-bound target frame budget
- toolbar backdrop refresh duration for the main-thread scheduling path
- preview refresh cadence and preview export duration while committed scroll progress is changing
- source frame age for live region frames consumed during active scroll capture

Required behavior:
- toolbar backdrop sampling targets the display-bound presentation cadence while scroll capture is
  active and must not intentionally fall to seconds-apart updates
- target the display refresh rate while new positions are available. Submit each confirmed
  viewport, preview and size label together. Do not wait for an extra display tick.
  Keep the last verified geometry if the next sample does not confirm the position.
- wheel input observed in the same target window but outside the selected viewport, for example in a
  right gutter or page margin, must still drive toolbar and stitch sampling for the selected
  viewport
- active scroll-capture UI sampling must use fresh native live frames in the steady state; repeated
  below-overlay screenshot capture is not an acceptable way to satisfy the cadence contract
- stale source frames must be rejected by frame age or sequence metadata instead of being displayed
  as current progress

### Scenario 5: screen-monitoring stream lifecycle

Measure how long streams, windows and their image layers stay alive after use. End live
sampling when selection freezes. When a scroll finishes, let pending samples drain before
export. A live feed requests a stop when it is dropped. The app must release the closed
panel and its captured layers without waiting for the next screenshot.

Exercise repeated capture, cancellation and immediate re-entry. A notification for a
closed window must not discard a newer open window.

Current desktop smoke:

- `scripts/smoke/native-edit-scroll-macos.py` with `--scroll-only` checks native hit ownership
  during keyboard entry and the manual handoff, direct source scrolling, upward rewind, and
  pixel continuity in the stitched export. Add `--scroll-anywhere` for the wheel-forwarding check.
  See the [Scroll-Capture Recovery Plan](../runbook/scroll-capture-recovery-plan.md) for the build
  and test commands.

## Execution environment classes

The performance contract distinguishes between environment classes because the artifact type
changes how evidence should be interpreted:

- Local deterministic benchmark
  - Component render benchmarks and scroll-capture hot-path benchmarks should be runnable on a
    normal development machine without requiring desktop automation.
  - These surfaces are the primary source for repeatable baseline comparisons.
- Dedicated desktop-session smoke
  - GUI smoke that drives a logged-in macOS desktop session is still required for end-to-end live
    overlay validation.
  - This evidence depends on Screen Recording, desktop automation, and a stable interactive
    session, so it should be treated as dedicated-host evidence rather than a generic shared-runner
    CI gate.

Passing one environment class does not automatically satisfy the other.

## Current runtime signals and their meaning

The `hud-bench` build records input and observed pixels. The report includes
`motion.csv`, `replay-load.csv` and `acceptance.csv`. Use the following checks.

- Compare observed positions with inputs that had already arrived at presentation time.
  Count visible changes, including repeated frames when the pointer moved.
- On a fixed-rate display, require at least 98% of the target frame rate. On a variable-rate
  display, review a lower rate against actual refresh opportunities. A nominal maximum
  alone cannot establish a missed frame.
- Check that the 95th percentile of input-to-pixel latency is below 10 ms and that the
  trace has fewer than two consecutive repeats. Review incomplete measurements.
- For a scroll, compare source changes with the preview and the final exported pixels.
  Record the time from the last source change to its visible effect. Test both directions.

Use the app's capture events to locate startup, frozen handoff and teardown. They record
application work. Use the display measurements to establish what the user saw.

## Minimum artifact set for contract compliance

The Rsnap performance-tracking project should maintain all of the following:

- one normative spec for cadence, scenarios, metrics, and known gaps
- one or more direct benchmark surfaces for render-heavy components
- deterministic non-GUI benchmark coverage for scroll-capture hot paths
- structured runtime timing for native-host redraw localization and Rust product-core work
- coarse GUI smoke gates for gross regression detection

No single artifact type is sufficient on its own.
