---
title: "Release Rsnap"
tags: [release, macos, validation]
description: "Create, publish, and verify an Rsnap tag release."
type: "Runbook"
status: active
authority: normative
owner: acg-box/rsnap
last_verified: 2026-11-28
verified:
  - by: openwiki/0.10.0
    at: 2026-12-18T09:51:49.382Z
sources:
  - id: openwiki-source-c8b1a2a9f2113ec43d4066da
    resource: repo://Makefile.toml
  - id: openwiki-source-23775c3de52f3ab95a13cb8b
    resource: repo://README.md
generated: { by: "codex", at: "2026-12-18T09:51:49.382Z" }
---
# Release Rsnap

Goal: Publish one stable Rsnap macOS release from an immutable tag.

Read this when: You are preparing a `vX.Y.Z` release or verifying its published assets.

Preconditions: `main` is clean and synced, the release version is committed, the Apple signing
secrets, the Rsnap repository Sparkle secret, and the `release` environment defined by
[`openwiki/spec/release-distribution.md`](../spec/release-distribution.md) are available, and a
logged-in macOS desktop session is available for smoke checks.

Depends on: [`openwiki/spec/release-distribution.md`](../spec/release-distribution.md); [`openwiki/spec/capture-session.md`](../spec/capture-session.md);
[`openwiki/spec/settings.md`](../spec/settings.md); [`openwiki/runbook/performance-validation.md`](./performance-validation.md)

Verification: The tag workflow succeeds, the three release assets validate, and the downloaded app
passes a minimal launch, update, capture, copy, and save check.

## Prepare

1. Confirm that `Cargo.toml` and local workspace packages in `Cargo.lock` use the intended `X.Y.Z`
   version.
2. Put OpenSSL 3 first on `PATH` for the release tests. Run the following commands.
   `cargo make check` includes TypeScript checks, lint fixes, formatting and tests.
   If it changes files, review and commit the intended edits before you tag the release.

   ```sh
   npm ci --ignore-scripts
   cargo make check
   cargo make test-macos-native-host-stage
   scripts/smoke/macos.sh
   scripts/perf/macos.sh
   scripts/smoke/sparkle-update-local.sh
   ```

3. Manually confirm permission recovery, normal and quick capture, edit/copy/save, OCR, scroll
   capture, Settings, and the About update controls. Use the governing specs and performance
   runbook for detailed assertions.

## Tag And Publish

The [Release Distribution Contract](../spec/release-distribution.md) governs this trust chain; this runbook supplies the operator sequence.

```mermaid
sequenceDiagram
    participant Maintainer
    participant GH as GitHub Actions
    participant Mac as macOS Build
    participant Pub as Publisher
    Maintainer->>GH: Push annotated stable tag
    GH->>GH: Validate tag and source
    GH->>Mac: Run tests and stage signed app
    Mac-->>GH: ZIP appcast and checksum
    GH->>Pub: Approve release environment
    Pub->>Pub: Create draft and verify remote bytes
    Pub-->>Maintainer: Publish verified release
```

The sequence shows the tag-derived build and draft-first publication path implemented by `.github/workflows/release.yml`.

1. Create and push an annotated tag from the release commit on `origin/main`:

   ```sh
   git tag -a "v<version>" -m "Rsnap v<version>"
   git push origin "v<version>"
   ```

2. In the single `Release` workflow, wait for `Check source` and
   `Build macOS release` to succeed. The macOS job runs credential-free tests and the unsigned
   build before it writes the Apple certificate or Sparkle private key to a tool.
3. Approve the `release` environment. The publisher keeps the release as a draft until the exact
   ZIP, appcast, and checksum bytes pass remote verification.
4. For a transient service failure, rerun the unchanged workflow. A rerun validates an already
   public same-tag release without changing it. For a source or build defect, fix `main` and release
   a new version. Never move or overwrite a published tag, and never manually publish a failed
   draft.

## Verify

1. Download these assets from the new GitHub release:
   - `rsnap-aarch64-apple-darwin.zip`
   - `appcast.xml`
   - `rsnap-aarch64-apple-darwin.zip.sha256`
2. Verify the checksum:

   ```sh
   shasum -a 256 -c rsnap-aarch64-apple-darwin.zip.sha256
   ```

3. Unzip the archive and verify the Apple signature:

   ```sh
   codesign --verify --deep --strict /path/to/Rsnap.app
   ```

4. Check that the authority is `Developer ID Application: Chang Liu (4N949UKQ55)`, the team is
   `4N949UKQ55`, and the runtime flag and secure timestamp are present. Verify the stapled ticket
   and Gatekeeper assessment.

   ```sh
   codesign -dv --verbose=4 /path/to/Rsnap.app
   xcrun stapler validate /path/to/Rsnap.app
   spctl --assess --type execute --verbose=4 /path/to/Rsnap.app
   ```

5. Validate the downloaded ZIP, appcast, and checksum with
   `scripts/release/validate-release-artifacts.py`. Use the tag, app version, and locked Sparkle
   version for this release.
6. Launch the downloaded app and repeat the user-flow checks from the preparation step.
