# Rune Release Workflow

## Branch Topology

| Branch | Role |
|---|---|
| `dev` | Development and PR target. [`dev-release.yml`](../.github/workflows/dev-release.yml) packages preview releases (`vX.Y.Z-dev-*`) on the nightly schedule and on manual runs. |
| `main` | Stable releases (`vX.Y.Z`) and the public help site. [`release.yml`](../.github/workflows/release.yml) starts the release pipeline on a push to `main`. |

[`reusable-release.yml`](../.github/workflows/reusable-release.yml) passes the selected commit and version to [`reusable-rune-release.yml`](../.github/workflows/reusable-rune-release.yml). The shared Rune workflow owns artifact assembly, signing, upload and publication. See [release deliverables](../BUILD.md#release-workflows-and-deliverables).

## Pre-Release Gates

Before promoting changes to `main`, check the corresponding `dev` preview and the applicable desktop, server and iOS checks ([Rune CI](../.github/workflows/rune-native.yml), [PR checks](../.github/workflows/pr-build.yml), [iOS CI](../.github/workflows/rune-ios.yml)). Check the preview includes the expected desktop and standalone server files and the mobile assets enabled for that build. Verify the signed updater manifest and the application's update and clean shutdown paths. For help changes use the [multilingual validation](USER_HELP.md#build-and-check); [Pages publication](USER_HELP.md#publish-on-github-pages) uses `main` sources.
