# Rune Release Workflow

## Branch Topology

| Branch | Role |
|---|---|
| `dev` | Development and PR target. [`dev-release.yml`](../.github/workflows/dev-release.yml) packages previews (`vX.Y.Z-dev-*`) on the nightly schedule and on manual runs. This branch is also eligible for manual Rune stable releases. |
| `main` | Unified stable releases (`vX.Y.Z`) and the public help site. [`release.yml`](../.github/workflows/release.yml) starts the unified pipeline on a push to `main`. |
| `legacy` | CodeNomad 1.x maintenance base. |

[`reusable-release.yml`](../.github/workflows/reusable-release.yml) creates the draft and calls [`reusable-rune-release.yml`](../.github/workflows/reusable-rune-release.yml) with `publish_release: false` to assemble, sign and upload artifacts. The wrapper's `publish-release` job verifies the uploaded assets, including both updater manifest files for stable releases, then publishes the draft. See [release deliverables](../BUILD.md#release-workflows-and-deliverables).

The separate [**Rune Stable Release** workflow](../.github/workflows/rune-release.yml) uses the manually dispatched commit, including a dispatch on `dev`, and publishes `rune-vX.Y.Z`.

## Pre-Release Gates

Before promoting changes to `main`:

1. Check the `dev` preview contains all five desktop packages, all five standalone server archives, the enabled mobile assets and `latest-rune.json` with its signature.
2. Check the applicable desktop, server, version and iOS checks ([Rune CI](../.github/workflows/rune-native.yml), [PR checks](../.github/workflows/pr-build.yml), [iOS CI](../.github/workflows/rune-ios.yml)) and the [multilingual help validation](USER_HELP.md#build-and-check).
3. Verify signed desktop Preview and Stable update offers. For standalone server offers, use `codenomad-rs upgrade preview --check` and `codenomad-rs upgrade stable --check`. Confirm desktop shutdown reports `CODENOMAD_SHUTDOWN_STATUS:complete`, exits successfully and leaves no CodeNomad-owned child processes. The shared OpenCode daemon stays running.

## Promote 2.0 to Stable

1. Confirm the selected `dev` commit has passed the gates and its `package.json` sets version `2.0.0`. Record the current `main` commit and stable release as recovery targets.
2. Merge the `dev` → `main` release PR. The push to `main` starts **Release Binaries** for `v2.0.0`.
3. Confirm publication of the expected assets and signed manifests, then verify the stable update offer and the public help download links.

## Rollback Procedure

1. Pause further stable promotions and cancel any in-progress release jobs for the affected commit. Check whether its draft was published.
2. Restore the last known-good `main` tree through a revert PR, or land a verified correction if it is ready. Keep released tags and artifacts immutable.
3. If the affected release is public, decide which feeds to withdraw it from. Marking it as a prerelease withdraws it from Stable while leaving it eligible on Preview and Alpha. For all-feed withdrawal, remove it from the public release listing.
4. After withdrawal, run [**Publish help**](USER_HELP.md#publish-on-github-pages) manually from `main` so Pages links to the newest remaining complete release. Verify the resulting download links and offers on the affected feeds. Already-updated installations need a corrective release with a higher version or their installation-specific rollback.
