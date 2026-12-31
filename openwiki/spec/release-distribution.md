---
title: "Release Distribution Contract"
description: "Required source, signing, artifact, and publication rules for Rsnap releases."
type: "Spec"
authority: normative
owner: acg-box/rsnap
last_verified: 2026-11-28
verified:
  - by: openwiki/0.11.0
    at: 2026-12-31T15:27:22.866Z
sources:
  - id: openwiki-source-c711018384fa6940abb97659
    resource: repo://.github/workflows/codeql.yml
  - id: openwiki-source-5bf61b313e40e57a0303e0dd
    resource: repo://.github/workflows/language.yml
  - id: openwiki-source-5f219f204b3e870beec929d9
    resource: repo://.github/workflows/pages.yml
  - id: openwiki-source-4d1d392666be6dfdd7a91a2e
    resource: repo://.github/workflows/release.yml
  - id: openwiki-source-7437def7410a3f1ed2549b16
    resource: repo://.node-version
  - id: openwiki-source-113264ea52f17b4fc8076aee
    resource: repo://apps/rsnap/packaging/sparkle.json
  - id: openwiki-source-c8b1a2a9f2113ec43d4066da
    resource: repo://Makefile.toml
  - id: openwiki-source-cab15c5ddc9fa1b90859d34e
    resource: repo://scripts/build-macos.ts
  - id: openwiki-source-f72569f6a8be504a988a7957
    resource: repo://scripts/release/package-macos.sh
  - id: openwiki-source-9d1a5f0d0d6b408b846b6379
    resource: repo://scripts/release/release-contract.ts
  - id: openwiki-source-d256a77c89317432cb62b9e7
    resource: repo://scripts/release/tests/test_workflow_contract.py
  - id: openwiki-source-06b039c0939d79e5aedb6eeb
    resource: repo://scripts/release/validate-release-artifacts.py
  - id: openwiki-source-c1277fb4732ffe2caee1bf70
    resource: repo://scripts/release/validate-release-source.ts
generated: { by: "codex", at: "2026-12-31T15:27:22.866Z" }
---
# Release Distribution Contract

Purpose: Define the required trust and integrity properties of an Rsnap tag release.

Status: normative.

Read this when: You change the release workflow, macOS signing, Sparkle metadata, release assets,
or release credentials.

Not this document: Use [`openwiki/runbook/release.md`](../runbook/release.md) for the operator sequence. Use
[`openwiki/spec/app-identity.md`](./app-identity.md) for product and bundle names.

Defines:

- accepted release source
- workflow permissions and jobs
- Developer ID signing and notarization
- release assets and Sparkle metadata
- draft publication
- release secret scope

## Supported workflow shape

- Pushes to `main` run the language and release contract checks on Ubuntu, except for
  changes limited to Markdown, `.gitignore` or `openwiki/`. Pull requests and merge queues
  do not start these jobs.
- CodeQL scans the public repository on pushes to `main` and once a week.
- To inspect the site without deploying it, run GitHub Pages manually with `preview` selected.
  Download the `rsnap-pages-preview` artifact. Site pushes to `main` still deploy automatically.
- The Rust app uses NSH controls and macOS frameworks. The tag workflow runs
  the release-mode Rust tests and builds the macOS app before signing and notarization.
- A formal release starts only when an authorized operator pushes a stable `vX.Y.Z` tag.
- The repository does not use a release-preparation, dry-run, or manual-dispatch release workflow.
- The release workflow must not create a tag.

## Source contract

- The tag is an annotated Git tag that points directly to a commit.
- The tag name is stable SemVer in the exact form `vX.Y.Z`, without leading zeroes.
- The tag commit, workflow event commit, and checked-out commit are the same commit.
- The tag commit is reachable from `origin/main`.
- The tag version matches `Cargo.toml` and the Rsnap workspace packages in `Cargo.lock`.
- The source checks use `scripts/release/validate-release-source.ts`. They verify the actual
  `GITHUB_REF`, `GITHUB_REPOSITORY`, and `GITHUB_SHA` values.
- The tag workflow runs production release scripts directly with Node.js 26.13.1, as pinned in
  `.node-version`. These scripts use the Node.js standard library. TypeScript CI uses npm 12.2.3
  and installs its development dependencies with `npm ci` from `package-lock.json`.
- The [Sparkle manifest](../../apps/rsnap/packaging/sparkle.json) pins the source, version,
  revision and SHA-256 digest. The macOS build verifies the archive before it stages the framework.
- The built app `CFBundleVersion` and `CFBundleShortVersionString` match the tag version.

## Permission contract

- The workflow default is `contents: read`.
- The macOS job does not have repository write permission.
- Only the Ubuntu publish job has `contents: write`.
- Checkout steps do not persist GitHub credentials.

## macOS package contract

- The package job runs on the `xcode-27` ARM64 runner with Xcode 27.2.
- The job runs the release test surface before it creates release assets.
- The app bundle name is `Rsnap.app`, and its bundle identifier is `box.acg.rsnap`.
- The build job runs the release tests and stages the app before the signing step receives credentials.
- The temporary keychain must contain exactly one usable Developer ID Application identity for team
  `4N949UKQ55`. The signing script checks the authority and team on each signed object.
- Packaging saves the user keychain search list and default. It imports the identity into the temporary keychain
  and selects that keychain before it sets key partition access, then restores the original settings before it deletes the keychain.
- Sign the known Sparkle binaries and nested bundles from the inside out, followed by the outer app.
  Each signature must use Hardened Runtime and a secure timestamp. The app must exclude the
  `get-task-allow` and `disable-library-validation` entitlements.
- Submit a temporary ZIP to Apple with the team App Store Connect API key. Check the accepted
  submission ID and ZIP digest against the notarization log. Staple the ticket to the staged app.
- Verify the ticket, the complete signature with `codesign --verify --deep --strict`, and Gatekeeper
  acceptance. Create the final ZIP, check its structure, extract it, and repeat these checks before
  signing the final ZIP bytes for Sparkle.

## Update and asset contract

Each release contains exactly these assets:

- `rsnap-aarch64-apple-darwin.zip`
- `appcast.xml`
- `rsnap-aarch64-apple-darwin.zip.sha256`

The appcast:

- uses the canonical `acg-box/rsnap` release and download URLs
- uses the release version from the validated tag
- records the exact ZIP byte length
- contains a Sparkle EdDSA signature made from the repository secret
  `RSNAP_SPARKLE_PRIVATE_ED_KEY`
- verifies with the public key embedded in `Rsnap.app`

The checksum file contains the lowercase SHA-256 digest of the final ZIP and the canonical ZIP
file name.

## Publication contract

- The macOS job must succeed before the Ubuntu publish job starts.
- The publish job uses the `release` environment as the final deployment approval and audit
  boundary. The environment stores no release secrets.
- The publisher validates local assets before it changes GitHub Release state.
- The publisher creates or reuses a draft and uploads only the three required assets.
- The publisher reads all bounded release and asset pages. It validates the exact remote asset
  names, states, safe sizes, canonical URLs, SHA-256 digests, and downloaded bytes.
- Before publication, the publisher rechecks the remote annotated tag, its direct commit target,
  reachability from `main`, every other stable tag, every public stable release, and the exact draft ID. Safe reads use
  bounded convergence when GitHub's release listing temporarily omits the expected draft or public
  same-tag state; failure to converge before publication leaves the release private.
- The last state-changing operation makes the draft public and latest. The publisher does not
  blindly retry this operation. After an unknown result, it reads the release state and validates
  public remote bytes if publication succeeded.
- A rerun for an already public same-tag release is read-only. It validates the public remote
  bytes and does not apply the new-release monotonic-version gate.
- A validation or upload failure leaves the release as a draft.
- The workflow does not publish crates.io packages or non-macOS desktop archives.

## Secret contract

The macOS packaging step uses these organization secrets with effective access to the repository.

- `ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_BASE64`
- `ACG_MACOS_DEVELOPER_ID_APPLICATION_P12_PASSWORD`
- `ACG_MACOS_NOTARY_API_KEY_ID`
- `ACG_MACOS_NOTARY_API_ISSUER_ID`
- `ACG_MACOS_NOTARY_API_PRIVATE_KEY_P8`

`RSNAP_SPARKLE_PRIVATE_ED_KEY` is an Rsnap repository secret. It contains the private key that
matches `apps/rsnap/packaging/sparkle-public-ed-key.txt`. The Sparkle private key must not be an
organization or environment secret.

Repository and environment secrets must not shadow the Apple signing credential names. The
`release` environment stores no secrets.
