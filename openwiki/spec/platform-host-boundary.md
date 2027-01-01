---
tags: [rsnap, spec, platform-host-boundary]
title: "Platform Host Boundary"
description: "Normative requirements and invariants for Platform Host Boundary."
type: "Spec"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-07
verified:
  - by: openwiki/0.11.0
    at: 2027-01-01T06:35:54.935Z
sources:
  - id: openwiki-source-46da2df92a0a43251439750a
    resource: repo://apps/rsnap/Cargo.toml
  - id: openwiki-source-6720d39e4143cffb40ffc6c3
    resource: repo://apps/rsnap/src/macos.rs
  - id: openwiki-source-780f5575b9e81cd6c89beaa0
    resource: repo://apps/rsnap/src/macos/editor.rs
  - id: openwiki-source-f20b73a5c6368b6746075f2c
    resource: repo://apps/rsnap/src/macos/material.rs
  - id: openwiki-source-c29ae7cb44ef79b033879110
    resource: repo://apps/rsnap/src/macos/material/classic.rs
  - id: openwiki-source-0415798cff2ff6e2bea795d6
    resource: repo://apps/rsnap/src/macos/overlay/canvas.rs
  - id: openwiki-source-5e4ceed454d1b898fdeac2f5
    resource: repo://apps/rsnap/src/macos/overlay/chrome.rs
  - id: openwiki-source-1c9c7fe9fed570c091d27ceb
    resource: repo://apps/rsnap/src/macos/overlay/layers.rs
  - id: openwiki-source-c5ee662e0763779cae2555f8
    resource: repo://apps/rsnap/src/macos/overlay/view.rs
  - id: openwiki-source-31e122e9e10e37e388e47872
    resource: repo://apps/rsnap/src/macos/settings.rs
  - id: openwiki-source-bde71453f1571db2010370d0
    resource: repo://apps/rsnap/src/macos/surface.rs
  - id: openwiki-source-c268937dc71d74b13e678071
    resource: repo://packages/rsnap-capture-core/src/lib.rs
generated: { by: "codex", at: "2026-12-25T18:23:55.131Z" }
---
# Platform Host Boundary

This specification assigns responsibilities to the macOS app and the portable Rust capture core.

Status: normative

Read this when: You are deciding where new capture, window, input, OCR, export, or platform code
belongs, or when you are reviewing whether a change deepens the wrong side of the architecture.

Not this document: The product-level capture contract, current repository layout, or historical
implementation notes. Use [`openwiki/spec/capture-session.md`](./capture-session.md) for product behavior,
[`openwiki/reference/workspace-layout.md`](../reference/workspace-layout.md) for the checked-in tree, and the accepted reset decision for
architecture rationale.

Defines:
- which responsibilities belong to native platform hosts versus the Rust core
- the allowed API between host and core
- prohibited mixed-ownership patterns
- the portability rule for future platforms

## Architecture rule

Rsnap must be organized around:

- native platform hosts that own operating-system semantics
- a Rust core that owns cross-platform product semantics

On macOS, `apps/rsnap` runs the AppKit event loop. The app calls `rsnap-capture-core` directly
as a Rust library. The app owns OS-facing state.

NativeShell (NSH) hosts the Rust toolbar and Settings. Give each surface the latest control
state and deliver its actions in order. Keep captured images out of the control-state queue.
The AppKit canvas handles selection and text input. Core Animation draws the viewport,
annotation layers and side preview in one transaction so they move together.

Use AppKit for Clear and Regular Liquid Glass. Keep Classic Glass and the opaque controls
available. A material change must preserve the selection and toolbar hit areas.

## Native platform host ownership

The native platform host owns:

- top-level capture-window lifecycle
- z-order, visibility, hit-testing, and mouse passthrough
- activation, focus, key/main semantics, and first-responder behavior
- cursor ownership and platform cursor updates
- IME composition and native text-system integration
- global hotkey registration
- permissions and permission recovery flows
- native screenshot / live-stream / window-list / OCR capability acquisition
- OS resource discovery that has no portable API, such as the current desktop wallpaper path
- clipboard, save-panel, notification, sound, and similar host-side effects
- presenting rendered pixels returned by the core inside native windows and controls

The app can use different presentation and input paths for ordinary and Quick Screenshot as
long as both honor the capture contract. Quick selection keeps the source app in focus so that
transient menus remain visible. The app owns event routing and pointer feedback for each path.

## Rust core ownership

The Rust core owns:

- capture-session state machines
- product modes such as Live, Frozen, and scroll capture
- geometry, targeting semantics, and selection rules
- annotation state, undo/redo, and export composition rules
- display-authority versus export-authority semantics
- scroll-capture overlap proof, stitching, and fail-closed rules
- final-byte image algorithms: crop mapping, lossless PNG export encoding, capture-frame planning
  and compositing, wallpaper thumbnail decoding/caching, mosaic patch generation, minimap planning,
  selection transforms, auto-centering analysis, and live-sample pixel extraction
- deterministic tests, fixtures, and product-level validation logic
- cross-platform product data models and behavior contracts

## Allowed host/core API

Use Rust types and explicit operations at this boundary. Commands and results must identify the
data and behavior that the caller needs. Keep window, input, and OS framework types in the app.

Host to core messages include:

- user-intent events such as pointer, keyboard, and IME events
- capability results such as live-frame delivery, freeze snapshot delivery, and window snapshot
  updates
- source pixels and narrow OS resource references, such as a wallpaper file path, when Rust owns the
  portable planning, decode, cache, resize, composition, or export algorithm
- lifecycle and environment signals such as permission changes or host teardown

Core to host messages include:

- host commands such as show/hide/update capture UI
- capability requests such as start/stop live capture or request freeze snapshots
- side-effect requests such as copy, save, OCR, or other host-owned effects
- rendered pixels, PNG bytes, geometry plans, hit-test results, and other deterministic outputs from
  Rust-owned product algorithms

The boundary must avoid leaking platform-native event types or platform-native window handles into
the Rust product model except through narrow adapter types owned by the host layer.

## Prohibited patterns

The following are out of bounds for new architecture work:

- treating a generic cross-platform window toolkit as the authority for capture-session OS
  semantics
- encoding specific host implementation details such as passive shells, key-focus shells, or
  visible `winit` capture-window ownership into the product spec
- allowing Rust session code to directly own top-level platform window focus or activation policy
- coupling product correctness to a legacy fallback-heavy lifecycle when that concern belongs in a
  host capability adapter
- duplicating the portable image, geometry, and analysis algorithms in the macOS application

## Portability rule

Adding a new platform should mean adding a new native host implementation for the same product
contract, not redesigning the Rust product model around another platform's window toolkit.

Future platforms may differ in host implementation strategy, but they must still honor:

- the product-level contract in [`openwiki/spec/capture-session.md`](./capture-session.md)
- the ownership rules in this document

## Documentation rule

- Product behavior belongs in [`openwiki/spec/capture-session.md`](./capture-session.md).
- Active migration and architecture posture belong in [`openwiki/reference/host-core-reset.md`](../reference/host-core-reset.md).
- Accepted rationale for this split belongs in [`openwiki/decisions/native-host-rust-core-reset.md`](../decisions/native-host-rust-core-reset.md).
- Superseded host designs must not remain in the active documentation set as planning inputs.
