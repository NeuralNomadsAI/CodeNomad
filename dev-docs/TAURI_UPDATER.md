# Desktop updates and Linux AppImage distribution

## Rune

`.github/workflows/release.yml` (on `main`) publishes stable `vX.Y.Z` releases via
`.github/workflows/reusable-release.yml` and `.github/workflows/reusable-rune-release.yml`.
`.github/workflows/dev-release.yml` publishes `vX.Y.Z-dev-YYYYMMDD-HHMMSS-SHA8` prereleases
from `dev` through the same pipeline; the stamp is the commit's UTC committer time, so
same-day previews sort in `dev` order on the Releases page. The nightly run at 01:00 UTC
skips a published preview for that commit and reuses an existing draft. A manual dispatch can name
the full `sha` of a `dev` commit, refused when older than the last published preview. A new manual
dispatch for a published preview appends the run number padded to nine digits. Direct dispatch is
also available in
`.github/workflows/rune-release.yml` and `.github/workflows/rune-alpha-release.yml`.
The authenticated release plan pins the rerun's commit and tag. The release body
retains the plan and promotion records so a rerun can verify the published asset
digests and recover the Windows signing result without republishing. Updater artifacts
use `scripts/rune/updater-artifacts.mjs`.

`build-rune-web` in `.github/workflows/reusable-rune-release.yml` packages the web bundle
for all desktop jobs. The desktop matrix publishes the Windows x64 setup
executable, macOS x64 and arm64 `.app.tar.gz`, and Linux x64 and arm64 AppImages.
Linux x64 builds on `ubuntu-22.04` with a `GLIBC_2.35` ceiling; arm64 builds on
`ubuntu-24.04-arm` with a `GLIBC_2.39` ceiling. `readelf --version-info` checks
both bundled binaries before assembly. The [shared stable and preview workflows](RUNE_SWITCHOVER.md#packages-are-uploaded-but-the-release-is-still-a-draft)
require the Android arm64 APK. A direct **Rune Stable Release** dispatch
can omit Android with `include_android: false`. The APK enters
the update feed when it is signed with the Android release keystore
(`ANDROID_SIGNED`) and updater signing keys are configured (`HAS_UPDATER_KEYS`).

Stable Rune builds require `TAURI_UPDATER_PUBKEY` and `TAURI_SIGNING_PRIVATE_KEY`.
With updater signing keys, the publication job signs and merges five desktop and five
standalone-server fragments, plus the APK fragment when `ANDROID_SIGNED` is true. It
downloads those assets from the draft and verifies minisign and SHA-256 over the
bytes. It signs `latest-rune.json`, verifies the signature and checks both
uploaded digests before publishing the draft.

`crates/codenomad-desktop-updater/src/free.rs` discovers the release from
free sources first; `github.rs` and `manifest.rs` own the API page scans that
every free-path miss falls back to. Stable follows the `releases/latest`
redirect on `https://github.com` and offers the target tag only when it names
a stable release strictly newer than the installed version and a status-only
probe of `latest-rune.json` answers; when the installed version carries a
`-dev-YYYYMMDD-HHMMSS` commit time, it checks the probe's `Last-Modified`
header (no extra request), refuses the tag if earlier than the commit time, and
falls back to the API if the header is missing or unparseable. A redirect tag
proven not newer (equal to or older than the installed version, or predating
the installed preview) is a decided no-offer with zero API requests, not a
fallback. The happy path spends zero `api.github.com` requests and the offer
omits `publishedAt` and notes.

The first stable check of a run, then one a day, asks
`https://updates.neuralnomadsai.org/releases/latest` instead, from the application
(`latest_tag` in `free.rs`) and from the server's monitor
(`packages/server-rs/src/meta/releases/counted.rs`). That Cloudflare Worker redirects to the
same GitHub release page, checked the same way, and counts the version, feed, system and
client in the query. Any failure falls back to GitHub. The application's Preview and Alpha
checks, forks, fixtures and `codenomad-rs upgrade` do not use it. The daily limit keeps the
Worker within the 100,000 requests a day of its free plan.

Preview and Alpha sort `releases.atom` entries newest-first by `<updated>`
publication timestamp (missing or unparseable timestamps last) before walking
with status-only asset probes, taking publication timestamps from the entries
when present. On Android, free-path
eligibility probes the exact expected APK asset names and
`latest-rune.json.sig`; an incomplete probe set is a miss (the atom walk
skips such entries and keeps scanning), so the `run_check` APK cross-check
stays exact. On iOS, `fetch_ios_release_candidate` probes
`CodeNomad-ios-{version}-unsigned.ipa` without requiring
`latest-rune.json.sig` (and skips releases without that IPA during API page
scans); `run_check` in `packages/rune-app/src/platform/updater/check.rs` turns
that discovery into a manual release-page offer (`installable: None`,
`apk_url: None`) so sideload installation stays distinct from in-place
installers. Free-path requests carry a 5 s connect and 10 s total budget per
request, independent of the API clients' timeouts. Every free-path miss (404,
invalid redirect target, transport error, parse failure, incomplete Android or
iOS probe set) silently falls back to the existing API page scans: Stable ranks
eligible published, non-prerelease releases with a Rune manifest by SemVer
and requires a version strictly greater than the installed version, and a
publication timestamp at or after the commit time in any installed
`-dev-YYYYMMDD-HHMMSS` version (missing timestamps refuse the offer). Preview
excludes alpha-tagged releases; Alpha includes them. Both rank eligible
releases by publication time. On desktop they stop at the first eligible
page; Stable, Android, and iOS compare candidates across pages. All scans are
bounded at 20 pages. For Preview and Alpha, discovery uses the listed
installed release as the baseline only if it carries `latest-rune.json`. With
a candidate and no such listed baseline, discovery looks up the installed
version by exact tag. That release can omit the manifest, but a missing or
invalid publication timestamp yields `InvalidManifest`. The candidate must
have been published later than the installed release. If no installed release
is found, the candidate must be strictly newer by SemVer, and must not predate
(or lack a valid timestamp against) the commit time in the installed `-dev-`
version: a preview moved back to draft is not listed, and SemVer alone would
offer the older stable release on any feed.
The backend advertises the feed in
`/api/meta` from `packages/server-rs/src/meta.rs` and `packages/server-rs/src/meta/releases.rs`.
Its monitor tries the same free sources first, and its API retries are
rate-limit-reset-aware: a 403's or 429's `Retry-After` seconds (or
`x-ratelimit-reset` epoch seconds) delay the next poll, clamped to 3900 s plus
under a minute of jitter and never shorter than the 15-minute interval.

Stable releases and all Android offers require a detached `latest-rune.json.sig`
verified against the embedded key and selected version, plus a SHA-256 in the
target entry before an install can be offered. Staging verifies the artifact's
minisign signature and any SHA-256 declared in the manifest
(`crates/codenomad-desktop-updater/src/lib.rs`, `stage.rs`). On eligible desktop
installations, Rune stages a verified update before gracefully closing its
windows and desktop server (`packages/rune-app/src/platform/updater.rs`).
Windows uses the registered per-user install; macOS requires a writable `.app`
and parent, Linux a writable AppImage directory and valid target. A release
page is available for unsupported desktop installs. Windows package distribution
has a [separate WinGet publication check](#winget-still-lists-the-previous-version).

For Google Play, `scripts/rune/bundle-android.mjs --play --release` requires
`--version`, `--version-code`, `--abi arm64-v8a` and `--lib` pointing to the
compiled ARM64 library. It stages an unsigned AAB under `target/rune-play`
with application ID `org.neuralnomadsai.codenomad`. Stable releases package
the Play AAB and native debug symbols from the same library inside
`build-rune-android` and submit them to Google Play Production through
[Publish Google Play](../.github/workflows/publish-google-play.yml) using
keyless OIDC (`PLAY_WORKLOAD_IDENTITY_PROVIDER`, `PLAY_SERVICE_ACCOUNT_EMAIL`)
and upload signing secrets (`PLAY_UPLOAD_KEYSTORE_*`, `PLAY_UPLOAD_KEY_ALIAS`),
skipped when none of these five values is set and failing when only some are. The Play activity uses
Rune directly (`packages/rune-app/android/src/play/kotlin/DistributionActivity.kt`),
and store builds skip the GitHub updater (`packages/rune-app/src/platform/updater/check.rs`,
`packages/rune-app/src/settings/info.rs`, `packages/rune-app/src/launcher/desktop_updates/poll.rs`). Only direct APK builds include the
installer activity hooks, permissions, receiver and update provider from
`packages/rune-app/android/src/direct`.

The release pipeline signs eligible `android-arm64` APKs with the Android
release keystore. Discovery probes the expected APK asset names and
`latest-rune.json.sig` (`crates/codenomad-desktop-updater/src/free.rs`; the
API page scans in `github.rs` filter the same names on fallback). Rune
verifies the manifest signature and requires its APK URL to match the selected
release asset (`packages/rune-app/src/platform/updater.rs`). **Install and restart**
is available for an installable offer in the update notification and in Settings → Info
(`packages/rune-app/src/shell/notifications/in_app.rs`, `packages/rune-app/src/settings/info.rs`).
The app verifies the download into private cache.
`packages/rune-app/android/src/direct/kotlin/ApkInstaller.kt`
owns the process-wide `PackageInstaller` attempt. When Android requires permission,
the foreground activity opens the app's install-unknown-apps settings. On resume,
it rechecks permission, committing the staged APK if granted and ending the
attempt otherwise. The foreground activity
also opens any installer confirmation. The installer compares the SHA-256 of
the bytes written to the session before commit and requests
`USER_ACTION_NOT_REQUIRED` on Android 12 and later. Failures before commit
abandon the partial session. The non-exported
`ApkInstallReceiver` passes status to the installer, which accepts it only for the
current session ID. If the session reports `PackageInstaller.STATUS_FAILURE_ABORTED`
before confirmation with the exact message `INSTALL_FAILED_ABORTED: Permission denied`,
the installer rechecks the staged digest and publishes a
single-attempt URI through the non-exported `ApkUpdateProvider`
(`packages/rune-app/android/src/direct/AndroidManifest.xml`). The provider serves
only the staged APK named by the URI's fresh random token and opens it read-only
(`ApkUpdateProvider.kt`). The installer resolves an
exported system installer activity and directs `ACTION_INSTALL_PACKAGE` and the
read-only URI grant to that explicit component. Android verifies package
signing and version compatibility. The system installer result callback accepts
only the current handoff; `RESULT_OK` is success and any other result fails
the attempt (`ApkInstaller.kt`). A successful install ends the current app
process; the user reopens CodeNomad (`packages/rune-app/src/platform/updater.rs`).
A failed or cancelled attempt cleans the staged APK; the next process start
clears staging left by an interrupted attempt. After an install failure, the
updater returns the release URL. Settings → Info uses it for **Download update**
when the URL is available and the page has no other download action
(`packages/rune-app/src/platform/updater.rs`, `packages/rune-app/src/settings/info.rs`).

## WinGet still lists the previous version

Before retrying a submission, trace the same package ID and version:

1. **GitHub release.** The [shared workflow](../.github/workflows/reusable-release.yml)
   submits after successful stable publication. For `v2.x` and `rune-v2.x`, match
   `CodeNomad-windows-x64-{version}-setup.exe` to the
   [`windows-x86_64-rune` entry](../scripts/rune/updater-artifacts.mjs)
   in `latest-rune.json`.
   For a [direct Stable run](../.github/workflows/reusable-rune-release.yml)
   reusing a published release, check the selected release ID, tag and
   installer template together. For `rune-v` tags, the
   [resolver tests](../scripts/winget/resolve-release-asset.test.cjs)
   check the exact setup name even when an override matches a different file.
   `rune-v1.x` selects `CodeNomad-Rune-windows-x64-{version}-setup.exe`
   and its dedicated package.
2. **Submission.** Find the package ID selected by [Update Winget](../.github/workflows/update-winget.yml)
   and its PR in [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs).
   Compare the x64 `InstallerUrl` and `InstallerSha256` with the release.
   With `verify_signature` or `SIGNPATH_RELEASE_SIGNING` enabled for the
   setup executable, the workflow downloads it again, checks the SHA-256
   and verifies Authenticode against the release-signing policy.
   If the PR is missing, inspect the submission log and
   [workflow configuration](../docs/guides/winget-release-automation.md).
   For a PR awaiting merge or closed without merging, check its validation
   labels and comments.
3. **Catalog.** After merge, look for `Publish-Pipeline-Succeeded` or
   the bot's publication result on that PR.
   [Microsoft publishes the catalog separately](https://learn.microsoft.com/en-us/windows/package-manager/package/repository).
   If publication failed, inspect the linked job. If it succeeded, compare
   the client's [source information](https://learn.microsoft.com/en-us/windows/package-manager/winget/source)
   and [available versions](https://learn.microsoft.com/en-us/windows/package-manager/winget/show).

```powershell
winget source list --name winget
winget show --id NeuralNomadsAI.CodeNomad --exact --source winget --versions
```

Use the workflow's package ID if it overrides the default above. `Updated`
records the client's last source update. If the version is missing, compare
the list again after the next refresh. On a test machine,
`winget source update --name winget` refreshes just that source. To check the installer,
replace `--versions` with `--version X.Y.Z` using the package version.

## A desktop update is visible but installation is unavailable

Start with the selected server. In the
[launcher tests](../packages/rune-app/src/launcher/desktop_updates/tests.rs),
`offline_saved_server_cannot_confirm_a_desktop_install` supplies the same
available release to two launchers. Both have an empty connection and both
retain the offer. Only the launcher without a saved server selected retains
an installable offer: the other has no server of its own to name the feed.
`showing_a_saved_server_still_updates_this_computer` covers the usual case.

Follow the decision in this order:

1. **Which source started the check?** [`update_backend`](../packages/rune-app/src/launcher/version.rs)
   reads this computer's own server, even while the launcher shows a saved
   server; on mobile, the shown connection; outside the launcher, the bound backend.
   [`begin_check`](../packages/rune-app/src/launcher/desktop_updates/check.rs)
   records the client ID. With no backend it can check the default feed;
   `install_allowed` refuses when a saved server is selected and the launcher
   has no server of its own.
2. **Can this source confirm the feed?** For a connected desktop backend,
   [`install_source_allowed`](../packages/rune-app/src/platform/updater.rs)
   requires direct loopback HTTP and excludes `0.0.0.0`. In `reported_feed`,
   an absent `localRequest` is allowed on that connection. A supplied value
   must be boolean `true`. If the feed read fails, discovery can use the
   previous or default feed with confirmation cleared.
3. **What changed while the request ran?** In
   [`DesktopUpdates`](../packages/rune-app/src/launcher/desktop_updates.rs),
   `set_source` drops the old check and offer when the client ID changes.
   For the same source, [metadata](../packages/rune-app/src/launcher/meta.rs)
   can change feed confirmation while leaving the release visible.
   [`poll`](../packages/rune-app/src/launcher/desktop_updates/poll.rs) rechecks
   install permission after consuming a result. In
   `connected_remote_notification_keeps_download_action`, `localRequest: false`
   arrives before a positive check completes. The notification offers
   **Get update** instead of **Install and restart**.
4. **Can the running application install this version?** `installable_offer`
   requires a confirmed feed, the requested version and an installable payload.
   `start_install` also checks the live source and in-place installation support.
   If the source ID has changed by the time an eligible install starts, the
   launcher requests another check.

## Updating the computer selected in Info

The [desktop window](../packages/rune-app/src/platform/automation/http_channel.rs)
advertises `desktopUpdate=true` when polling its own server with an eligible
installation and a valid embedded key. While that window is attached,
`/api/meta` reports `desktop-update`. Any signed-in client can check and
install through [the desktop update routes](../packages/server-rs/src/host/upgrade/api/desktop.rs).
`POST /api/desktop/update` holds the same lock as a server restart through
the handoff, even if the requesting device disconnects.

The [window selector](../packages/server-rs/src/automation/developer/windows.rs)
delivers `desktop.update` to a window of that installation. An attached
tablet can issue the request, but cannot take over the PC's installation.
The [desktop updater](../packages/rune-app/src/platform/updater/remote.rs)
reads its own feed, checks the requested version against its own verified
offer and uses the ordinary install path. A different window can repeat the
check if it has no offer. The window reports `downloading` on starting the
download and then on writes to the staging file at least 30 seconds apart.
Each report renews the [pending install](../packages/server-rs/src/automation/developer/channel/pending.rs)
for three minutes. A stalled request expires; only a live installation can renew.
The window arms the normal exit handler only after the
host accepts its reply on the window channel. If the command has expired or
the reply fails, the window discards the staged files. `restarting: true`
means the update is staged. Confirm the result from the next server version.

## Which server is the launcher checking?

Select the saved server `Studio` in the
[metadata fixtures](../packages/rune-app/src/launcher/meta/tests.rs).
The active connection points to Studio.
[`update_meta`](../packages/rune-app/src/launcher/version.rs) still reads the
[home server's metadata](../packages/rune-app/src/launcher/saved_server/host.rs).
Track the two `/api/meta` requests separately:

- `flight` follows the active client, connection generation and
  `multiBackend` setting. Missing initial metadata or a pending update
  triggers retries after 2, 4, 8 and 16 seconds, then every ten minutes.
- `home_flight` follows the home client and `multiBackend`. In the Studio
  fixture, enabling `multiBackend` leaves the previous `servers_usable: false`
  visible while a new read runs. If metadata is missing or still disallows
  saved servers with `multiBackend` enabled, failed reads get only the four
  short retries. Success updates the matching home client and resets the counter,
  unless an update is still pending.
  Once the home server names a feed or a release, it is read again every ten
  minutes, so its releases are announced while Studio is shown.

### The feed changes before a download

The [APK test](../packages/rune-app/src/launcher/desktop_updates/tests.rs)
starts with a retained Alpha offer. The first poll finds the feed check
pending. A negative reply followed by channel closure still reaches
[`poll_apk_open`](../packages/rune-app/src/launcher/desktop_updates/apk.rs):
the launcher withdraws confirmation and checks again, leaving the URL unopened.

For in-place installation, the [installer test](../packages/rune-app/src/platform/updater/tests.rs)
returns `stable` for an Alpha offer. The [installer](../packages/rune-app/src/platform/updater/install.rs)
releases its reservation
and lease before waking the UI. On `OfferChanged`, the
[launcher](../packages/rune-app/src/launcher/desktop_updates/poll.rs)
clears the retained offer and requests a fresh check.

## Agent conventions

- `server.updateFeed` (`stable`, `preview`, `alpha`) drives Settings → Info → Updates. Recheck the feed before installation and preserve profile and configuration scope through relaunch. `CODENOMAD_UPDATE_CHANNEL` is a profile selector; keep it separate from update selection. Use the platform updater for local, supported installs with a valid embedded key; a window showing a saved server updates its own computer; an application whose only server is remote and unsupported desktop installations link to the release.
- Validation sources: `crates/codenomad-desktop-updater/src/tests.rs`, `crates/codenomad-desktop-updater/src/alpha_tests.rs`, `packages/rune-app/src/settings/info/update_tests.rs` and `scripts/rune/updater-artifacts.test.mjs`.
- Free-source discovery helpers live per crate (`packages/server-rs/src/release_sources.rs`,
  `packages/server-rs/src/host/upgrade/free.rs`, `crates/codenomad-desktop-updater/src/free.rs`);
  keep them free of new dependencies. Every new free-path endpoint or budget change needs a
  zero-API fixture test with an api-shaped request counter.
