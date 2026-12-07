# Desktop updates and Linux AppImage distribution

## Rune

`release.yml` (on `main`) publishes stable `vX.Y.Z` releases via `reusable-release.yml`
and `reusable-rune-release.yml`. `dev-release.yml` (nightly/manual on `dev`) publishes
`vX.Y.Z-dev-YYYYMMDD-SHA8` prereleases through the same reusable pipeline. Manual
fallback workflows (`rune-release.yml` with `rune-vX.Y.Z`, `rune-alpha-release.yml`
with `vX.Y.Z-alpha-YYYYMMDD-SHA8`) remain available for direct dispatch. A rerun uses
the original commit and tag retained by the release plan artifact.
The alpha artifact script accepts `stage`, `merge`, and `merge-signed`.

One `build-rune-web` job on Ubuntu 22.04 packages the web bundle and server
plugins for all desktop jobs. The desktop matrix publishes the Windows x64 setup
executable, macOS x64 and arm64 `.app.tar.gz`, and Linux x64 and arm64 AppImages.
Linux x64 builds on `ubuntu-22.04` with a `GLIBC_2.35` ceiling; arm64 builds on
`ubuntu-24.04-arm` with a `GLIBC_2.39` ceiling. `readelf --version-info` checks
both bundled binaries before assembly. Android arm64 is optional; the APK enters
the update feed when signed with the configured Android release keystore.

Stable Rune builds require `TAURI_UPDATER_PUBKEY` and `TAURI_SIGNING_PRIVATE_KEY`.
For signed releases, the publication job verifies the five signed desktop
fragments and the fragment for any release-keystore-signed APK. It downloads
those assets from the draft and verifies minisign and
SHA-256 over those bytes. It signs `latest-rune.json`, verifies the signature and
checks the uploaded manifest and signature digests before publishing the draft.

The stable feed discovers Rune releases carrying `latest-rune.json`, filtering
out prereleases and selecting the highest SemVer across the release pages. For
stable releases, the native updater verifies `latest-rune.json.sig` against the embedded
key and selected version before offering installation, then checks the downloaded
artifact's minisign signature and SHA-256 before staging it. When Windows release
signing is enabled, the WinGet relay runs after publication and Authenticode
verification; see [WinGet release automation](../docs/guides/winget-release-automation.md).

The Android app checks the selected Rune feed for `android-arm64` and verifies
the detached manifest signature for every channel. The update notification and
Settings → Info offer **Install and restart**: the app downloads the APK into its
cache and checks its minisign signature and SHA-256. `ApkInstaller`, a process-wide
object the activity in front only lends its window to, writes it into a
`PackageInstaller` session, compares the written bytes' SHA-256 with the verified one
and commits with `USER_ACTION_NOT_REQUIRED`; a session that fails before commit is
abandoned. The cached copy stays until the attempt ends (a failure deletes it, the next
start clears the staging folder): when the system aborts the session with exactly
`INSTALL_FAILED_ABORTED: Permission denied` before any confirmation showed (HyperOS
refuses an app's own install session), `ApkInstaller` hashes the copy again and opens it
with `ACTION_INSTALL_PACKAGE` in the system package installer, resolved among system apps
only and called explicitly, through the non-exported `ApkUpdateProvider` (read-only, one
random-token URI, granted with the intent). The installer's activity result settles the
attempt: `RESULT_OK` is an installed update, any other answer ends the attempt. The non-exported `ApkInstallReceiver` takes the
session status and ignores any other session. The first install opens Android's
install-unknown-apps setting and resumes when the user returns (if Android ends the app
then, as Android 11 can, the next start clears the staged APK and the update is offered
again); from Android 12 an app
updating itself then usually installs without confirmation, and a confirmation Android
still asks for opens when the app is in front. Android ends the app on success and
the user opens it again; a failure shows the update error with the release page.
Android's package installer checks package signing and version compatibility.

## Agent conventions

- The update feed (`server.updateFeed`: `stable`/`preview`, chosen in Settings → Info → Updates) only selects offered releases. Read it on every refresh in `releases/dev-release-monitor.ts`, never from `CODENOMAD_UPDATE_CHANNEL`; preserve desktop data scopes, singletons, backends and OpenCode state. When the installed release is older than the fetched page, look it up by tag before falling back to version order; never substitute a SemVer-ranked stable release on the preview feed in Settings → Info. Remote, unsigned and unsupported installations open the release page.
