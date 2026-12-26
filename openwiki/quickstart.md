---
type: Knowledge Base Router
title: Rsnap OpenWiki Quickstart
description: Canonical entry point for Rsnap repository knowledge, routing readers by authority class to specifications, runbooks, references, decisions, research provenance, and drift evidence.
tags: [rsnap, routing, openwiki]
verified:
  - by: openwiki/0.11.0
    at: 2026-12-26T14:34:44.382Z
sources:
  - id: openwiki-source-8037e2358a2c4f9b2c722a11
    resource: repo://AGENTS.md
  - id: openwiki-source-46da2df92a0a43251439750a
    resource: repo://apps/rsnap/Cargo.toml
  - id: openwiki-source-6720d39e4143cffb40ffc6c3
    resource: repo://apps/rsnap/src/macos.rs
  - id: openwiki-source-bde71453f1571db2010370d0
    resource: repo://apps/rsnap/src/macos/surface.rs
  - id: openwiki-source-651d1fb6c9e49916a916ab51
    resource: repo://Cargo.toml
  - id: openwiki-source-c8b1a2a9f2113ec43d4066da
    resource: repo://Makefile.toml
  - id: openwiki-source-5b54a58d1b51cd490b0e7162
    resource: repo://package.json
  - id: openwiki-source-f2f56538e93cd6cc2cb6c1f2
    resource: repo://packages/rsnap-capture-core/Cargo.toml
  - id: openwiki-source-23775c3de52f3ab95a13cb8b
    resource: repo://README.md
  - id: openwiki-source-cab15c5ddc9fa1b90859d34e
    resource: repo://scripts/build-macos.ts
  - id: openwiki-source-31d9daf46116d19a8dfcb1b8
    resource: repo://tools/rsnap-perf/Cargo.toml
generated: { by: "codex", at: "2026-12-25T18:23:55.131Z" }
---
# Rsnap OpenWiki Quickstart

Rsnap is a Rust screenshot app for macOS. `apps/rsnap` uses NativeShell (NSH) for the toolbar and Settings. AppKit owns the windows, input and glass effects. The capture canvas presents Core Animation layers. `packages/rsnap-capture-core` owns portable selection, annotation and image operations. Developer performance cases run from `tools/rsnap-perf`.

## Authority order

1. User instructions and checked-in project policy govern the work.
2. Source code, tests, configuration, manifests, workflows, and observed behavior own current implementation facts.
3. [Specifications](spec/) own declared contracts and required behavior.
4. [Runbooks](runbook/) own executable procedures and validation sequences.
5. [References](reference/) describe current organization and implementation; they do not create correctness requirements.
6. [Accepted decisions](decisions/) preserve durable rationale.
7. [Research](research/) and [drift evidence](evidence/) preserve provenance and observations without overriding active authority.
8. The reserved [documentation log](log.md) records historical documentation changes and is not a complete source history.

Use [Documentation Policy](policy.md) for placement, ownership, and maintenance rules. When wiki prose conflicts with executable evidence, prefer the higher-authority source and update the canonical owner rather than duplicating a correction elsewhere.

## Route by question

| Question | Canonical lane | Start with |
| --- | --- | --- |
| What must remain true? | [Specifications](spec/) | [Capture Session](spec/capture-session.md), [Platform Host Boundary](spec/platform-host-boundary.md), or the relevant subject spec |
| Which sequence should I execute? | [Runbooks](runbook/) | [Performance Validation](runbook/performance-validation.md) or [Release](runbook/release.md) |
| How is the repository currently organized? | [References](reference/) | [Workspace Layout](reference/workspace-layout.md) |
| Why was a tradeoff accepted? | [Decisions](decisions/) | [Native Host and Rust Core Reset](decisions/native-host-rust-core-reset.md) or another subject decision |
| What evidence supported scroll capture? | [Research](research/) | [Scroll Capture Prior Art](research/scroll-capture-prior-art-2026-05-10.md) |
| What drift was observed during cleanup? | [Evidence](evidence/) | [Legacy Overlay Cleanup Drift](evidence/legacy-overlay-cleanup-drift-2026-07-06.md) |

## Product and architecture orientation

- The product identity and stable naming rules are defined by [App Identity](spec/app-identity.md).
- The macOS app and portable core responsibilities are defined by the [Platform Host Boundary](spec/platform-host-boundary.md). The [architecture reset decision](decisions/native-host-rust-core-reset.md) records the earlier Swift host design.
- Live, quick, frozen, export, and scroll behavior is governed by the [Capture Session specification](spec/capture-session.md); current sampling implementation is described by [Live Sampling](reference/live-sampling.md).
- Settings and operational telemetry are governed by [Settings](spec/settings.md) and [Telemetry](spec/telemetry.md); collection and diagnosis are performed through the [Telemetry Debugging runbook](runbook/telemetry-debugging.md).
- Release trust and artifact requirements are governed by [Release Distribution](spec/release-distribution.md) and executed through the [Release runbook](runbook/release.md).

## First development checks

Use the tool versions in `rust-toolchain.toml`, `.node-version` and `package.json`. Put OpenSSL 3 first on `PATH` for the release tests. From the repository root, run the following commands.

```sh
npm ci --ignore-scripts
cargo make check
```

The combined task runs `typecheck`, `lint`, `fmt` and `test`. Run `cargo make lint` for automatic fixes and `cargo make fmt` for formatting. Review the diff before you commit. Use `cargo make check-deps` for the separate dependency checks.

Use a development signing identity for these staging checks. To replace an installed app, follow the [local installation rules](../AGENTS.md#local-macos-installations) and keep the release identity.

```sh
cargo make test-macos-native-host-stage
./scripts/build_and_run.sh --verify
```

Choose additional smoke and performance checks through [Smoke and Performance Validation Surfaces](reference/smoke-perf-validation-surface.md), not by assuming one aggregate command covers every native path.

## Maintaining this wiki

Update the source that owns a claim. With the local OpenWiki MCP, start a repository update with
`openwiki_begin`, submit the page jobs, then call `openwiki_finish`. From a terminal, run
`openwiki code --update --print`. Review the generated diff against the source. For a full
repository refresh, check that `openwiki/.last-update.json` records `status: complete`.

Direct concept-page edits are reserved for explicit curation or correction. Do not create recurring
OpenWiki automation without a separate checked-in decision and correctly routed credentials.
Keep secrets, private user data, local environment contents, and machine-specific secret routing out of the wiki.

## Known migration cautions

- Historical reset records describe the former Swift host. Use Workspace Layout and current source for paths and commands.
- Existing metadata historically marked decisions, references, research, and evidence as `authority: normative` even where their bodies define a weaker authority. The migration preserves provenance but uses lane meaning and page prose when interpreting authority.
- Some scroll-capture pages describe behavior as of v0.2.5. Use the workspace manifest and published release for current version information.
- The pen-beautification and frozen-toolbar-anchor contracts have reported implementation gaps. Treat their specifications as requirements and validate current code before claiming compliance.

## Backlog

- **Automation disposition** — recurring OpenWiki automation is intentionally absent. Add it only through a separate checked-in decision with correctly routed credentials.
