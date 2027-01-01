---
tags: [rsnap, spec, app-identity]
title: "Rsnap App Identity Contract"
description: "Normative requirements and invariants for Rsnap App Identity Contract."
type: "Spec"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-07-06
verified:
  - by: openwiki/0.11.0
    at: 2027-01-01T06:35:54.935Z
sources:
  - id: openwiki-source-8037e2358a2c4f9b2c722a11
    resource: repo://AGENTS.md
  - id: openwiki-source-3ec4a0012465b6f222219516
    resource: repo://apps/rsnap/src/macos/identity.rs
  - id: openwiki-source-c0f71b5577e2b7d9122d0e47
    resource: repo://apps/rsnap/src/macos/ocr/paddle.rs
  - id: openwiki-source-62ec192f130ea6de1edd9124
    resource: repo://apps/rsnap/src/startup.rs
  - id: openwiki-source-cab15c5ddc9fa1b90859d34e
    resource: repo://scripts/build-macos.ts
generated: { by: "codex", at: "2026-12-25T18:23:55.131Z" }
---
# Rsnap App Identity Contract

Purpose: Define the product display name, macOS app bundle name, and allowed stable technical
identifiers for Rsnap.

Status: normative

Read this when:

- Changing user-visible app names, Settings text, permission guidance, release packaging, or
  local macOS bundle staging.
- Auditing whether a lower-case `rsnap` occurrence is a branding miss or an intentional technical
  identifier.

Not this document:

- Use [`openwiki/reference/workspace-layout.md`](../reference/workspace-layout.md) for crate and directory ownership.
- Use [`openwiki/spec/telemetry.md`](./telemetry.md) for telemetry schema names and log predicates.

Defines:

- Product display name.
- macOS `.app` bundle name.
- Stable lower-case technical identifiers that must not be title-cased.

## Required user-visible names

- The product display name is `Rsnap`.
- The macOS app bundle is `Rsnap.app`.
- `CFBundleName` and `CFBundleDisplayName` must resolve to `Rsnap` for the staged native host
  bundle.
- Permission instructions refer to `Rsnap.app` when the user chooses the application bundle.
- User-facing Settings, permission, onboarding, README, and runtime error text should use
  `Rsnap` when referring to the app or product.
- The default saved-capture filename prefix is `Rsnap`.

## Stable technical identifiers

Keep these identifiers lower-case unless a separate migration explicitly changes their technical
contract:

- Repository slug and URLs: `acg-box/rsnap`.
- Cargo package names, crate names, binary package selectors, and source paths such as
  `rsnap`, `rsnap-capture-core`, and `apps/rsnap/`.
- Environment variables and build-time constants such as `RSNAP_NATIVE_HOST_STAGE_DIR`.
- Production bundle identifier and preference domain: `box.acg.rsnap`.
- Interactive smoke bundle identifier and preference domain: `box.acg.rsnap.smoke`.
- macOS application support: `~/Library/Application Support/box.acg.rsnap/`. The optional PaddleOCR
  model files are in its `paddleocr-v6-small` subdirectory.
- Telemetry schemas and log predicates such as `rsnap.native_host.telemetry/1` and
  `rsnap.rust.telemetry/1`.
- Local build directories such as `target/rsnap-native-host/`.

## Packaging invariant

Local staging, release packaging, and launcher fallback lookup must all use
`target/rsnap-native-host/Rsnap.app` unless `RSNAP_NATIVE_HOST_STAGE_DIR` overrides only the stage
directory. Name the staged app `Rsnap.app`.

A local installation uses the production Developer ID. Keep the same designated requirement
and check existing screen access after installation. The [local installation rules](../../AGENTS.md#local-macos-installations)
describe the checks. The smoke bundle has a different identity and cannot confirm access for
the installed app.

## Upgrade from the previous identity

The first normal production launch imports known shortcuts and preferences into
the new domain. The new domain takes precedence when a value already exists.
Privacy approvals and login-item registration are managed by macOS for the new
identity. Smoke and verification launches skip first-run migration.
