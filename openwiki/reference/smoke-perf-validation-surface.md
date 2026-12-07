---
type: reference
title: Smoke and Performance Validation
description: Choose the correct test for Rust capture logic, desktop behavior, and HUD presentation.
tags: [testing, performance, macos]
authority: normative
owner: acg-box/rsnap
verified:
  - by: openwiki/0.9.0
    at: 2026-12-07T16:43:02.397Z
sources:
  - id: openwiki-source-fbe750afe6367c830c89ca8d
    resource: repo://scripts/compare-hud-macos.ts
  - id: openwiki-source-ba416cac9fd46949f49578cb
    resource: repo://scripts/perf/local.sh
  - id: openwiki-source-dd039dba38983849d9e5ab10
    resource: repo://scripts/smoke/macos.sh
  - id: openwiki-source-4877f5bfe14c9ae6fbc0744a
    resource: repo://tools/rsnap-perf/src/main.rs
generated: { by: "codex", at: "2026-12-07T16:43:02.397Z" }
---

# Smoke and Performance Validation

| Test | Run it to check |
| --- | --- |
| `cargo make test-rust` | Workspace tests for all targets and features, including portable capture logic and available app tests. |
| `scripts/perf/local.sh` | Deterministic export, capture-frame, frozen-edit, and scroll-stitching performance. The script runs `rsnap-perf` from `tools/rsnap-perf`. Its cases check correctness and enforce local timing budgets. |
| `cargo bench -p rsnap-capture-core --bench scroll_capture` | The cost of frame fingerprints, overlap matching, and scroll-session updates on fixed input. |
| `scripts/smoke/macos.sh [APP]` | Native glass, capture edges, editing, and scrolling. With no app argument, the script builds a smoke bundle. The desktop cases use an unlocked graphical session and real input. |
| `node scripts/compare-hud-macos.ts target/telemetry/hud-check --check` | Quick Screenshot, the live HUD, the expanded 9 × 9 loupe, and both native Liquid Glass styles in test windows. The replay checks the visible halo, HUD, and loupe separately. |
| `cargo make test-macos-native-host-stage` | A staged macOS app's bundle, code signature, icons, and Sparkle configuration. |

Keep scroll-stitching semantics in `packages/rsnap-capture-core/src/scroll_capture/tests.rs`.
Use the native smoke scripts when the outcome depends on macOS input, window state, or capture
permissions. Use the fixed fixtures when testing the cost of the Rust algorithms.

See the [performance runbook](../runbook/performance-validation.md) for test setup and trace interpretation.
