---
type: reference
title: Smoke and Performance Validation
description: Choose the correct test for Rust capture logic, desktop behavior, and HUD presentation.
tags: [testing, performance, macos]
authority: normative
owner: acg-box/rsnap
verified:
  - by: openwiki/0.11.0
    at: 2027-01-01T11:38:18.481Z
sources:
  - id: openwiki-source-6e6a9ca2db314d4bc72d3b3a
    resource: repo://apps/rsnap-perf/src/main.rs
  - id: openwiki-source-6720d39e4143cffb40ffc6c3
    resource: repo://apps/rsnap/src/macos.rs
  - id: openwiki-source-6947678a85bba9926814cc16
    resource: repo://apps/rsnap/src/macos/material/verify.rs
  - id: openwiki-source-c8b1a2a9f2113ec43d4066da
    resource: repo://Makefile.toml
  - id: openwiki-source-c48c9be4d5b0e6c476506eb6
    resource: repo://packages/rsnap-capture-core/src/scroll_stitching.rs
  - id: openwiki-source-cab15c5ddc9fa1b90859d34e
    resource: repo://scripts/build-macos.ts
  - id: openwiki-source-fbe750afe6367c830c89ca8d
    resource: repo://scripts/compare-hud-macos.ts
  - id: openwiki-source-ba416cac9fd46949f49578cb
    resource: repo://scripts/perf/local.sh
  - id: openwiki-source-dd039dba38983849d9e5ab10
    resource: repo://scripts/smoke/macos.sh
  - id: openwiki-source-ae3e6001ca88bcae2773c2ea
    resource: repo://scripts/smoke/native-appearance-macos.py
generated: { by: "codex", at: "2027-01-01T11:38:18.481Z" }
---

# Smoke and Performance Validation

| Test | Run it to check |
| --- | --- |
| `cargo make test-rust` | Workspace tests for all targets and features, including portable capture logic and available app tests. |
| `scripts/perf/local.sh` | Deterministic export, capture-frame, frozen-edit, and scroll-stitching performance. The script runs `rsnap-perf` from `apps/rsnap-perf`. Its cases check correctness and enforce local timing budgets. |
| `cargo test --locked -p rsnap-capture-core scroll --lib` | Check overlap, rewind, restoration of stored rows and recovery after a gap on fixed images. |
| `scripts/smoke/macos.sh [APP]` | Native glass, capture edges, editing, and scrolling. With no app argument, the script builds a smoke bundle. The desktop cases use an unlocked graphical session and real input. |
| `node scripts/compare-hud-macos.ts target/telemetry/hud-check --check` | Quick Screenshot, the live HUD, the expanded 9 × 9 loupe, and both native Liquid Glass styles in test windows. The replay checks the visible halo, HUD, and loupe separately. |
| `python3 scripts/smoke/native-appearance-macos.py APP OUTPUT --compare-to REFERENCE` | Compare the HUD, loupe, selection, Pen options and Settings on the same desktop. The test checks editor focus, the red Pen swatch and the selected pane. Before the first click, it checks that the 690 × 430 pt Settings window opens centered and active. Use `--classic` on both runs to check Classic Glass. |
| `cargo make test-macos-native-host-stage` | A staged macOS app's bundle, code signature, icons, and Sparkle configuration. |

The stage test loads Sparkle with `--verify-updater`. If an ad hoc build
passes signature verification but cannot load Sparkle, repeat the stage
test with an Apple Development identity. The staging script selects one
by default. To check Classic Glass and Liquid Glass transitions without
opening a window, run this command on the staged debug build.

```sh
target/rsnap-native-host/Rsnap.app/Contents/MacOS/RsnapNativeHost --verify-glass
```

Keep the stitching fixtures in `packages/rsnap-capture-core/src/scroll_stitching.rs`.
Use the native smoke scripts when the outcome depends on macOS input, window state, or capture
permissions. Use the fixed fixtures when testing the cost of the Rust algorithms.

See the [performance runbook](../runbook/performance-validation.md) for test setup and trace interpretation.
