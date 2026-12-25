---
type: reference
title: Workspace Layout Reference
description: Locate the macOS application, portable capture code, developer tools, and website files.
tags: [architecture, rust, workspace]
authority: normative
owner: acg-box/rsnap
verified:
  - by: openwiki/0.11.0
    at: 2026-12-25T19:11:18.493Z
sources:
  - id: openwiki-source-5f219f204b3e870beec929d9
    resource: repo://.github/workflows/pages.yml
  - id: openwiki-source-46da2df92a0a43251439750a
    resource: repo://apps/rsnap/Cargo.toml
  - id: openwiki-source-113264ea52f17b4fc8076aee
    resource: repo://apps/rsnap/packaging/sparkle.json
  - id: openwiki-source-6720d39e4143cffb40ffc6c3
    resource: repo://apps/rsnap/src/macos.rs
  - id: openwiki-source-a199ad02e4615c90ebb788fa
    resource: repo://apps/rsnap/src/macos/host.rs
  - id: openwiki-source-0415798cff2ff6e2bea795d6
    resource: repo://apps/rsnap/src/macos/overlay/canvas.rs
  - id: openwiki-source-1c9c7fe9fed570c091d27ceb
    resource: repo://apps/rsnap/src/macos/overlay/layers.rs
  - id: openwiki-source-bde71453f1571db2010370d0
    resource: repo://apps/rsnap/src/macos/surface.rs
  - id: openwiki-source-651d1fb6c9e49916a916ab51
    resource: repo://Cargo.toml
  - id: openwiki-source-c268937dc71d74b13e678071
    resource: repo://packages/rsnap-capture-core/src/lib.rs
  - id: openwiki-source-31d9daf46116d19a8dfcb1b8
    resource: repo://tools/rsnap-perf/Cargo.toml
generated: { by: "codex", at: "2026-12-25T18:23:55.131Z" }
---

# Workspace Layout Reference

| Path | Responsibility |
| --- | --- |
| `apps/rsnap` | The macOS app, including NativeShell (NSH) views, capture and input, settings, permissions, text recognition, and updates. |
| `apps/rsnap/assets` | App icons, the menu bar icon, and toolbar icon fonts. |
| `apps/rsnap/packaging` | The Sparkle release pin, its upstream archive checksum, and the app's public update key. |
| `packages/rsnap-capture-core` | Portable capture state, selection geometry, annotation composition, export, and scroll stitching. |
| `tools/rsnap-perf` | The `rsnap-perf` executable and fixed performance fixtures for the portable crate. |
| `scripts` | Build, packaging, smoke, and performance entrypoints used by contributors and CI. |
| `index.html` and `site` | The static site, demonstration video, captions, and enhancements to the page. |

## Runtime boundary

AppKit runs the event loop and owns the windows. `macos/host.rs` manages their lifetime.
`macos/surface.rs` connects the toolbar and Settings to NSH. The capture canvas keeps image
layers on the Mac. Only the control state goes to NSH.

The Rust code in `apps/rsnap/src/macos` passes values to `rsnap-capture-core` for capture state,
edits, and image processing. Keep permission checks, display discovery and window ownership
in the app.

Text recognition runs in a separate invocation of the same app executable. Apple Vision is the
default engine. The optional PaddleOCR engine uses model files stored in the user's application
data directory. Both engines return text to the app for display and copying.

## Build and validation

The workspace manifest resolves the app, the core package, and the performance tool together.
`scripts/build_and_run.sh` stages the application bundle under `target/` by default. Release jobs
use the manifest and app packaging data to build the signed update. GitHub Pages picks up the
static site and the same app icon preview from `apps/rsnap/assets`.

See the [validation reference](./smoke-perf-validation-surface.md) and the
[release contract](../spec/release-distribution.md).
