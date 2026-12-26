---
type: reference
title: Smoke and Performance Validation
description: Choose the correct test for Rust capture logic, desktop behavior, and HUD presentation.
tags: [testing, performance, macos]
authority: normative
owner: acg-box/rsnap
verified:
  - by: openwiki/0.11.0
    at: 2026-12-26T04:36:54.509Z
sources:
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-fbe750afe6367c830c89ca8d
    resource: repo://scripts/compare-hud-macos.ts
  - id: openwiki-source-ba416cac9fd46949f49578cb
    resource: repo://scripts/perf/local.sh
  - id: openwiki-source-dd039dba38983849d9e5ab10
    resource: repo://scripts/smoke/macos.sh
  - id: openwiki-source-ae3e6001ca88bcae2773c2ea
    resource: repo://scripts/smoke/native-appearance-macos.py
  - id: openwiki-source-4877f5bfe14c9ae6fbc0744a
    resource: repo://tools/rsnap-perf/src/main.rs
generated: { by: "codex", at: "2026-12-26T04:36:54.509Z" }
---

# Smoke and Performance Validation

| Test | Run it to check |
| --- | --- |
| `cargo make test-rust` | Workspace tests for all targets and features, including portable capture logic and available app tests. |
| `scripts/perf/local.sh` | Deterministic export, capture-frame, frozen-edit, and scroll-stitching performance. The script runs `rsnap-perf` from `tools/rsnap-perf`. Its cases check correctness and enforce local timing budgets. |
| `cargo test --locked -p rsnap-capture-core scroll --lib` | Check overlap, rewind, restoration of stored rows and recovery after a gap on fixed images. |
| `scripts/smoke/macos.sh [APP]` | Native glass, capture edges, editing, and scrolling. With no app argument, the script builds a smoke bundle. The desktop cases use an unlocked graphical session and real input. |
| `node scripts/compare-hud-macos.ts target/telemetry/hud-check --check` | Quick Screenshot, the live HUD, the expanded 9 × 9 loupe, and both native Liquid Glass styles in test windows. The replay checks the visible halo, HUD, and loupe separately. |
| `python3 scripts/smoke/native-appearance-macos.py APP OUTPUT --compare-to REFERENCE` | Compare the HUD, loupe, selection, Pen options and Settings on the same desktop. The test checks editor focus, the red Pen swatch and the selected pane. Before the first click, it checks that the 690 × 430 pt Settings window opens centered and active. Use `--classic` on both runs to check Classic Glass. |
| `cargo make test-macos-native-host-stage` | A staged macOS app's bundle, code signature, icons, and Sparkle configuration. |

Keep the stitching fixtures in `packages/rsnap-capture-core/src/scroll_stitching.rs`.
Use the native smoke scripts when the outcome depends on macOS input, window state, or capture
permissions. Use the fixed fixtures when testing the cost of the Rust algorithms.

See the [performance runbook](../runbook/performance-validation.md) for test setup and trace interpretation.
