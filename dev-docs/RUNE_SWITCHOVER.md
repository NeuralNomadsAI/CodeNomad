# Rune Release Workflow

## Branch Topology

| Branch | Role |
|---|---|
| `dev` | Development and PR target. [`dev-release.yml`](../.github/workflows/dev-release.yml) packages previews (`vX.Y.Z-dev-*`) on the nightly schedule and on manual runs. This branch is also eligible for manual Rune stable releases. |
| `main` | Stable releases (`vX.Y.Z`) and the public help site. **Release Binaries** starts on pushes to this branch. |
| `legacy` | CodeNomad 1.x maintenance base. |

Before 2.0 promotion, `main` carries 1.3.0. Its release workflow specifies `@neuralnomads/codenomad` and uses `rust` as the Rune build source when unified Rune builds are enabled; `rust` is absent on origin. **Publish help** deploys the catalogue from `main`, which includes 1.x assets.

The 2.0 workflows and download catalogue on `dev` take effect on `main` with promotion. [`reusable-release.yml`](../.github/workflows/reusable-release.yml) creates the draft and calls [`reusable-rune-release.yml`](../.github/workflows/reusable-rune-release.yml) with `publish_release: false` to assemble, sign and upload artifacts. The wrapper's `publish-release` job verifies the uploaded assets, including both updater manifest files for stable releases, then publishes the draft. See [release deliverables](../BUILD.md#release-workflows-and-deliverables).

The separate [**Rune Stable Release** workflow](../.github/workflows/rune-release.yml) uses the manually dispatched commit, including a dispatch on `dev`, and publishes `rune-vX.Y.Z`. Its `include_android` input can omit the APK from that manual release.

## Pre-Release Gates

Have an author listed in the repository variable `ALLOWED_NON_DEV_PR_ACTORS` open every promotion, revert and corrective PR to `main`. [Restrict Non-Dev PRs](../.github/workflows/restrict-non-dev-prs.yml) closes PRs from other authors.

Before promoting changes to `main`:

1. Check the `dev` preview contains all five desktop packages, all five standalone server archives, the Android APK, any enabled iOS asset and `latest-rune.json` with its signature.
2. Verify the Preview APK against the intended release signing certificate using `apksigner verify --print-certs`. The `main` **Release Binaries** workflow requires a release-signed Android APK and access to all four secrets: `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`.
3. Verify workspace manifest and lockfile versions with `node scripts/test-release-workspace-version.mjs` from the release checkout root. Check the applicable desktop, server and iOS checks ([Rune CI](../.github/workflows/rune-native.yml), [PR checks](../.github/workflows/pr-build.yml), [iOS CI](../.github/workflows/rune-ios.yml)) and the [multilingual help validation](USER_HELP.md#build-and-check).
4. Verify the signed desktop Preview offer and use `codenomad-rs upgrade preview --check` for the standalone server offer. Confirm desktop shutdown reports `CODENOMAD_SHUTDOWN_STATUS:complete`, exits successfully and leaves no CodeNomad-owned child processes. The shared OpenCode daemon stays running.

## Promote 2.0 to Stable

1. Confirm the selected `dev` commit has passed the gates and its `package.json` sets version `2.0.0`. Record the current `main` commit and stable release as recovery targets.
2. Use GitHub’s **Create a merge commit** option for the `dev` → `main` release PR so the `dev` commits are in `main`’s ancestry. The push to `main` starts **Release Binaries** for `v2.0.0`.
3. After the stable release is public, verify the expected assets, signed manifests and public help download links. From older installations with the updater key, verify the desktop Stable offer and run `codenomad-rs upgrade stable --check` for the standalone offer.

## Rollback Procedure

1. Pause further stable promotions. Disable **Release Binaries** in GitHub Actions before merging a revert, and cancel any in-progress release jobs for the affected commit. Check whether its draft was published.
2. Restore the last known-good `main` tree through a PR that reverts the promotion merge commit with the `main` parent as the mainline (`git revert -m 1 <promotion-merge>`). Keep **Release Binaries** disabled: a revert push can start a release run and reuse a tag derived from the restored `package.json`. If it already started, cancel that run and check its selected release. Keep released tags and artifacts immutable.
3. If the affected release is public, decide which feeds to withdraw it from. Marking it as a prerelease withdraws it from Stable while leaving it eligible on Preview and Alpha. For all-feed withdrawal, remove it from the public release listing.
4. For a release-signed Windows installer, check the affected version in [WinGet](https://github.com/microsoft/winget-pkgs) under `WINGET_RUNE_PACKAGE_IDENTIFIER` (default: `NeuralNomadsAI.CodeNomadRune`). GitHub release withdrawal leaves that listing in place. If withdrawing the version from WinGet, close any pending submission or, if merged, submit a PR removing that version’s manifest files and verify the updated WinGet source.
5. After withdrawal, run [**Publish help**](USER_HELP.md#publish-on-github-pages) manually from `main` so Pages links to the newest remaining complete release. Verify the resulting download links and offers on the affected feeds.
6. Prepare the corrective PR on a branch from the reverted `main`. The promotion merge keeps the original `dev` commits in `main`’s ancestry, so revert the rollback commit there before merging subsequent fixes from `dev`, or recreate the intended changes and fixes as new commits. Verify the resulting tree at a new version, then re-enable **Release Binaries** before merging the corrective PR. Already-updated installations can take that release or use their installation-specific rollback.
