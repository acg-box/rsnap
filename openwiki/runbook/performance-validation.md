---
title: "Performance Validation Runbook"
tags: [performance, validation, macos]
description: "Executable procedure and verification guidance for Performance Validation Runbook."
type: "Runbook"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.11.0
    at: 2026-12-26T05:16:15.004Z
sources:
  - id: openwiki-source-e275c6155ac9d3dc28c32d3b
    resource: repo://apps/rsnap/src/macos/material/live.rs
  - id: openwiki-source-ee5cd92bdd89813a4bf4a5d9
    resource: repo://apps/rsnap/src/macos/material/window_test/bench/compare.rs
  - id: openwiki-source-00f11eb16f22c019485c3a87
    resource: repo://apps/rsnap/src/macos/material/window_test/bench/reference.rs
  - id: openwiki-source-c8b1a2a9f2113ec43d4066da
    resource: repo://Makefile.toml
  - id: openwiki-source-5b54a58d1b51cd490b0e7162
    resource: repo://package.json
  - id: openwiki-source-fbe750afe6367c830c89ca8d
    resource: repo://scripts/compare-hud-macos.ts
  - id: openwiki-source-a0077d2389ee311b71042b22
    resource: repo://scripts/perf/hud-report.ts
  - id: openwiki-source-ba416cac9fd46949f49578cb
    resource: repo://scripts/perf/local.sh
  - id: openwiki-source-e6a1034df7c25156804cf5f4
    resource: repo://scripts/perf/macos.sh
  - id: openwiki-source-38b7df7a9da1c16d4ef9ed25
    resource: repo://scripts/perf/self-check-macos.sh
  - id: openwiki-source-ce7947d1a24326073b0fedb3
    resource: repo://scripts/smoke/lib/desktop-probe.sh
  - id: openwiki-source-dd039dba38983849d9e5ab10
    resource: repo://scripts/smoke/macos.sh
  - id: openwiki-source-2f713983f8097bfeab3fb4b2
    resource: repo://scripts/smoke/native-edit-scroll-macos.py
  - id: openwiki-source-9a8d3525a1e8069afd4e6cb0
    resource: repo://scripts/smoke/self-check-macos.sh
  - id: openwiki-source-4877f5bfe14c9ae6fbc0744a
    resource: repo://tools/rsnap-perf/src/main.rs
generated: { by: "codex", at: "2026-12-26T05:16:15.004Z" }
---
# Performance Validation Runbook

Goal: Explain which repo-native command to run for deterministic scroll-capture tests, local
performance benchmarks, or the remaining dedicated macOS GUI smoke, and how to save or compare local
baselines without confusing non-live evidence with the final live acceptance gate.

Read this when: You are investigating a scroll-capture correctness or performance regression,
refreshing local benchmark baselines, or deciding whether a change needs deterministic tests,
deterministic benches, dedicated desktop smoke, or some combination of those surfaces.

Inputs: `scripts/smoke/`; `scripts/perf/`; [`openwiki/spec/performance.md`](../spec/performance.md);
[`openwiki/runbook/scroll-capture-benchmarks.md`](./scroll-capture-benchmarks.md);
[`openwiki/reference/smoke-perf-validation-surface.md`](../reference/smoke-perf-validation-surface.md)

Depends on: [`openwiki/spec/performance.md`](../spec/performance.md)

Outputs: A clear command choice for the regression class you are testing, plus a repeatable local
baseline workflow for the local performance suite.

The native host exposes Scroll Capture for editable dragged-region freezes. Use deterministic
tests for stitching, the focused desktop smoke for input routing and export, and a target-app
touchpad run for broader release claims.

## Command selection

Use the smallest command that matches the regression surface:

- Scroll-capture correctness or stitching-behavior regressions before final live validation:
  `cargo test -p rsnap-capture-core scroll --lib`
- Use `scripts/perf/local.sh` to measure export and scroll stitching with fixed inputs.
- Use `scripts/perf/macos.sh` to measure HUD presentation in a background window.
- Use `scripts/smoke/macos.sh` to test the glass window, selection edges, annotations and scrolling on an unlocked desktop.

- Scroll Capture entry, pointer routing, and stitched export on a deterministic scroll source.
  Build with `./scripts/build_and_run.sh smoke`, then run
  `python3 scripts/smoke/native-edit-scroll-macos.py target/rsnap-smoke-host/Rsnap.app --scroll-only`.
  This command checks manual scrolling. Add `--scroll-anywhere` to test wheel forwarding
  on a desktop with event-posting access.
  Use the bundle path printed by the build if Cargo uses a custom target directory.
- Run `scripts/perf/self-check-macos.sh` to check the local performance suite and desktop prerequisites.

## What each high-level task does

- `scripts/perf/local.sh` runs `rsnap-perf` in release mode with fixed inputs and local performance limits.
- `scripts/perf/self-check-macos.sh` runs the local suite and checks the session and display.
- `scripts/perf/macos.sh` runs the local suite and records Rust HUD measurements in `target/telemetry/hud-performance`.
- `scripts/smoke/macos.sh` stages the smoke app if you do not supply one. It drives desktop input. Reserve an unlocked session for this step.

For the current downward scroll-capture path, the expected verification sequence is:

1. Run `cargo make check`. This runs type checks, applies lint fixes, formats files and runs tests. Review any edits.
2. `cargo test -p rsnap-capture-core scroll --lib`
3. `scripts/perf/local.sh` when the change can affect scroll-capture or image-processing hot paths
4. The focused desktop smoke from the [Scroll-Capture Recovery Plan](./scroll-capture-recovery-plan.md).
5. for release-scope claims, one fresh release live touchpad run on a target webpage/app

For the current ownership map of those scripts versus deterministic, native, and
session tests, read [`openwiki/reference/smoke-perf-validation-surface.md`](../reference/smoke-perf-validation-surface.md).

## Baseline workflow for local benchmarks

Run `scripts/perf/local.sh` on the base revision and again on the candidate. Keep the machine and workload the same. Record both commits and compare the output for each case. Run `scripts/perf/macos.sh` separately for presentation timing. Save the first report before you repeat the run.

## Environment expectations

Local deterministic benches:

- Do not require a desktop session.
- Do not require Screen Recording or UI automation permissions.
- Are the primary surface for repeatable scroll-capture and image-processing comparisons.

Dedicated macOS smoke:

- Requires a logged-in macOS desktop session.
- Requires the expected Screen Recording and automation permissions for the smoke scripts.
- Fails before driving the app when the macOS session is locked or ScreenCaptureKit returns no
  shareable display. Treat that as environment readiness, not scroll-capture correctness evidence.
- Validate stitching with deterministic Rust tests. Check live input and export with the desktop smoke suite. Use a fresh touchpad run in the target app for release evidence.

## Interpreting failures

- If `cargo test -p rsnap-capture-core scroll --lib` fails, inspect the stitching and session tests before a live run.
- If `scripts/perf/local.sh` fails, compare the failing fixture and its limit with the base revision.
- If only the macOS self-check fails, check the session, display and permissions.
- If only the HUD measurement fails, inspect the background-window report and the display conditions.
- If the desktop smoke fails, identify which glass, drag, annotation or scroll step failed. A performance result cannot verify those interactions.

## Check HUD motion on a variable refresh rate display

If `acceptance.csv` shows `refresh-opportunities-unknown`, keep the original report.
Run the affected case again with a Core Animation reference in the same window.

```sh
node scripts/compare-hud-macos.ts target/telemetry/quick-reference \
  --rust-only --appkit-input --window-hover --quick --reference \
  -hudGlassEnabled YES -hudGlassMode liquid_glass -liquidGlassStyle clear
```

For the live HUD and loupe, replace `--quick` with `--live-source` and use a new output directory.
Compare `reference.csv` with `presented.csv` by round, mode, and display time during motion.
Report how often each component moves when the reference moves. Check latency and repeated
frames separately. A change in the reference shows what the recorder sampled in that window.

The replay reads the solid part of each four-point square. A single row can include extra
pixels at a moving edge. A position of `-1` means that the mark is absent or unreadable.
Count unreadable samples separately for the components that the case displays.

## Related docs

- [`openwiki/reference/smoke-perf-validation-surface.md`](../reference/smoke-perf-validation-surface.md) for the smoke/perf ownership map and cleanup
  boundaries.
- [`openwiki/runbook/scroll-capture-benchmarks.md`](./scroll-capture-benchmarks.md) for background on the original fixtures. Use the commands above for the current workspace.
- [`openwiki/reference/live-sampling.md`](../reference/live-sampling.md) for the stream-first live cursor and loupe path that
  the dedicated macOS smoke validates.
