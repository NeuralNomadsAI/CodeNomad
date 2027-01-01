# Rune Release Workflow

## Branch Topology

| Branch | Role |
|---|---|
| `dev` | Development and PR target. [`dev-release.yml`](../.github/workflows/dev-release.yml) packages previews (`vX.Y.Z-dev-*`) on the nightly schedule and on manual runs. This branch is also eligible for manual Rune stable releases. |
| `main` | Stable releases (`vX.Y.Z`) and the [public help site](USER_HELP_RELEASE.md#publish-on-github-pages). [**Release Binaries**](../.github/workflows/release.yml) runs on pushes that change files outside `README.md`, `AGENTS.md`, `docs/**` and `dev-docs/**`. |
| `legacy` | CodeNomad 1.x maintenance base. |

The separate [**Rune Stable Release** workflow](../.github/workflows/rune-release.yml) uses the manually dispatched commit, including a dispatch on `dev`, and publishes `rune-vX.Y.Z`. Its `include_android` input can omit the APK from that manual release.

## Pre-Release Gates

Have an author listed in the repository variable `ALLOWED_NON_DEV_PR_ACTORS` open every promotion, revert and corrective PR to `main`. [Restrict Non-Dev PRs](../.github/workflows/restrict-non-dev-prs.yml) closes PRs from other authors.

Before promoting changes to `main`:

1. For stable qualification, use a `dev` preview with all five desktop packages, all five standalone server archives, the release-signed Android APK, any enabled iOS asset and `latest-rune.json` with its signature.
2. Verify the Preview APK against the intended release signing certificate using `apksigner verify --print-certs <apk>`. The `main` **Release Binaries** workflow requires a release-signed Android APK and access to all four secrets: `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`.
3. Verify workspace manifest and lockfile versions with `bun scripts/test-release-workspace-version.mjs` from the release checkout root. Check the applicable desktop, server and iOS checks ([Rune CI](../.github/workflows/rune-native.yml), [PR checks](../.github/workflows/pr-build.yml), [iOS CI](../.github/workflows/rune-ios.yml)) and the [multilingual help validation](USER_HELP_RELEASE.md#build-and-check).
4. Verify the signed desktop Preview offer and use `codenomad-rs upgrade preview --check` for the standalone server offer. Confirm that closing the last window leaves `codenomad-rs` running, and that **Settings → Info → Troubleshooting → Stop server** then quitting ends it, removes `runtime.json` from the configuration directory and leaves no other CodeNomad process. The shared OpenCode daemon stays running.

## Promote a stable release

1. Confirm the selected `dev` commit has passed the gates and `package.json` carries the intended new version. Record the current `main` commit and stable release as recovery targets.
2. Use GitHub’s **Create a merge commit** option for the `dev` → `main` release PR so the `dev` commits are in `main`’s ancestry. **Release Binaries** builds the push commit. Check the tag `vX.Y.Z` against the version in that checkout.
3. Once GitHub reports `draft: false` and `prerelease: false`, verify the tag resolves to the release commit. Check the [expected assets](../BUILD.md#release-workflows-and-deliverables), signed manifest and public help download links. From older installations with the updater key, verify the desktop Stable offer and run `codenomad-rs upgrade stable --check` for the standalone offer.
4. For Windows, follow [the installer from submission to the WinGet catalog](TAURI_UPDATER.md#winget-still-lists-the-previous-version). Record the publication result and the version visible to the client separately.

## Packages are uploaded but the release is still a draft

For `vX.Y.Z` and `vX.Y.Z-dev-*`, follow the release ID through the two
workflows. A retry can reuse a draft while `dev` advances.
Compare its tag, target commit and prerelease flag
with the [original plan](TAURI_UPDATER.md#rune).

1. **Check the first failed or cancelled platform job.** The [wrapper](../.github/workflows/reusable-release.yml)
   calls the [packaging workflow](../.github/workflows/reusable-rune-release.yml)
   with `publish_release: false`. If `build-rune-android` fails, other uploads
   can finish while APK signing, upload and `publish-rune-updater` are skipped.
2. **Check the promotion record.** `publish-rune-updater` verifies the
   expected asset names, sizes, digests and labels. It writes
   `rune-release-promotion` to the draft body and rechecks the assets.
   Preserve this record and `rune-release-plan` when editing the notes.
3. **Check the final write.** The wrapper's `publish-release` rechecks
   both records and the uploaded asset set. For a draft it [checks the APK and tag](../.github/scripts/rune-release-checks.sh)
   before setting `draft: false`. The APK's `versionCode` must match this
   run and exceed every published APK code across channels. An existing tag
   must resolve to the planned commit.

In the [retry tests](../.github/scripts/unified-release.test.cjs), a stable
draft with code `42` stays private when another channel has published `42`
or `43`. With `41` it can publish. Retrying a published release requires
the matching tag and leaves the publication count at one.

### All website downloads are present but the iPhone app is missing

The [download catalog](../docs/help/downloads.json) lists desktop, server
and Android packages. The [release workflow](../.github/workflows/reusable-rune-release.yml)
also checks the unsigned iPhone app when the pinned commit contains
[`bundle-ios.sh`](../scripts/rune/bundle-ios.sh). Check `gate.outputs.ios_release`:
`ios_release_for` derives it from that commit on a fresh run and when
restoring a plan. A 404 means the script is absent. Other read errors stop the gate.

| `ios_release` | `build-rune-ios` / `upload-rune-ios` | Effect on `publish-rune-updater` |
|---|---|---|
| `true` | Both succeed | The job verifies the IPA alongside the other release assets. |
| `true` | Build cancelled, upload skipped | The job stays blocked, including the step that produces the signed manifest. |
| `false` | Both skipped | The iOS condition is satisfied. |

The [iOS build follows macOS arm64](../.github/scripts/binary-build-order.test.cjs).
If the job has no steps, check its annotation for a runner assignment failure.
Before a [job retry](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs),
check that the other build artifacts are still available. GitHub reruns
dependent jobs too, so the retry can publish the release. Follow the same
release ID through upload and promotion. The IPA belongs to the release;
the [updater](TAURI_UPDATER.md#rune) signs entries for desktop, server and Android.

The [stable retry fixture](../.github/scripts/unified-release.test.cjs)
omits the IPA from the draft asset list while keeping the local file.
Verification refuses to record promotion. Restoring the upload lets the
same draft publish once. The preview fixture exercises a commit without the script.

## Rollback Procedure

1. Pause further stable promotions. Disable **Release Binaries** in GitHub Actions before merging a revert, and cancel any in-progress release jobs for the affected commit. Check whether its draft was published.
2. Restore the last known-good `main` tree through a PR that reverts the promotion merge commit with the `main` parent as the mainline (`git revert -m 1 <promotion-merge>`). Keep **Release Binaries** disabled: a revert push can start a release run and reuse a tag derived from the restored `package.json`. If it already started, cancel that run and check its selected release. Keep released tags and artifacts immutable.
3. If the affected release is public, decide which feeds to withdraw it from. Marking it as a prerelease withdraws it from Stable while leaving it eligible on Preview and Alpha. For all-feed withdrawal, remove it from the public release listing.
4. For `CodeNomad-windows-x64-{version}-setup.exe`, check the affected version in [WinGet](https://github.com/microsoft/winget-pkgs) under [`WINGET_PACKAGE_IDENTIFIER`](../.github/workflows/update-winget.yml) (default: `NeuralNomadsAI.CodeNomad`). GitHub release withdrawal leaves that listing in place. If withdrawing the version from WinGet, close any pending submission or, if merged, submit a PR removing that version’s manifest files and verify the updated WinGet source.
5. After withdrawal, run [**Publish help**](USER_HELP_RELEASE.md#publish-on-github-pages) manually from `main` so Pages links to the newest remaining complete release. Verify the resulting download links and offers on the affected feeds.
6. Prepare the corrective PR on a branch from the reverted `main`. The promotion merge keeps the original `dev` commits in `main`’s ancestry, so revert the rollback commit there before merging subsequent fixes from `dev`, or recreate the intended changes and fixes as new commits. Verify the resulting tree at a new version, then re-enable **Release Binaries** before merging the corrective PR. Already-updated installations can take that release or use their installation-specific rollback.
