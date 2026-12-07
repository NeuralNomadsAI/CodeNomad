# Updates

## Choose the release feed {#feed}

1. Open **Settings → Info → Updates**.
2. Set **Update feed** to **Stable releases**, **Previews and stable releases**, or **Alpha releases (Rune)**.
3. Choose **Refresh** to check for updates and review the offered release before accepting an installation.

The feed changes offered releases only. Desktop data profiles, drafts, windows, OpenCode sessions and service configuration stay unchanged. Without an explicit selection, `-alpha` builds default to alpha, `-dev` builds default to previews, and other builds default to stable.

Stable selects the latest final release carrying `latest-rune.json`. Preview and alpha feeds follow publication order because prerelease builds can share a base version number; downgrades are refused. Prerelease packages are for testing; inspect release notes and protect important drafts before restarting.

## Update a desktop or Android installation {#desktop-update}

1. On desktop, use **Help → Get Updates...**, the update notification, or **Settings → Info → Updates**. On Android, open **Settings → Info → Updates** or follow the in-app update notification.
2. On an eligible desktop installation, review the verified offer and choose **Install and restart** explicitly.
3. On Android, choose **Install and restart**. The first time, allow CodeNomad to install apps on the settings page Android opens. On Android 12 and later, updates then usually install without confirmation; the app closes, and you open it again.
4. Save important work in every window before installation/restart, then verify **Settings → Info** after relaunch.

| Installation | In-app update behavior |
| --- | --- |
| Windows x64 (`CodeNomad-Rune-windows-x64-<version>-setup.exe`) | Downloads and verifies the signed release installer, then runs the staged setup to replace and relaunch the app. |
| macOS Apple Silicon / Intel (`.app` bundle) | Downloads and verifies the signed `.app.tar.gz` payload, atomically swaps the writable `.app` bundle, and relaunches. |
| Linux x64 / arm64 AppImage | Requires a writable `$APPIMAGE` file and embedded updater key; downloads and verifies the signed `.AppImage`, swaps it atomically, and relaunches. |
| Android `arm64` APK | Verifies `latest-rune.json` and its Ed25519 minisign signature (`latest-rune.json.sig`), then offers **Install and restart**: the app downloads the APK, checks its signature and SHA-256, and installs it over itself. |
| Uninstalled binary, read-only location, unsigned/keyless build, or browser | Shows **Download update** (opening the release page) rather than installing in-app. |

In **Settings → Info → Updates**, eligible desktop installations and Android show **Install and restart** when a verified release is available, and browser or ineligible builds show **Download update**. **Help → Get Updates...** runs the native update check and notifies you when an update is ready.

Every desktop and Android update verifies `latest-rune.json` and Ed25519 minisign signatures (plus payload SHA-256 when listed) before installing or downloading. Updater signatures are distinct from OS code-signing or notarization assurances.

Desktop installation saves window state, closes all windows of the profile, and stops the owned local `codenomad-rs` backend before replacing and restarting the app. The independently owned OpenCode daemon is not stopped. Closing CodeNomad still interrupts backend-dependent features until it returns; do not infer uninterrupted UI services from a continuing OpenCode session.

## Update a standalone server {#standalone-update}

1. Identify how you run `codenomad-rs` (release binary or source build) and save any work that depends on that backend.
2. Stop the running `codenomad-rs` process using its normal process or service control.
3. Replace the `codenomad-rs` binary and its sibling `public/` WebAssembly UI bundle (or rebuild them from source; see [Build from source](support.md#build-from-source)).
4. Restart `codenomad-rs` with the same `--config` path, authentication and TLS flags; see [Standalone server](server.md).

For a supported standalone installation, `codenomad-rs --upgrade` can replace the binary, web bundle and bundled plugins in place. See [Standalone server](server.md) for upgrade options. **Update feed** in Settings only changes release offers.

## Keep OpenCode maintenance separate {#opencode-separate}

Updating CodeNomad is not updating the selected OpenCode CLI. Updating that CLI is not restarting the running shared daemon. Reloading native configuration is another explicit operation with its own effects on loaded Locations and requests.

Desktop builds bundle `codenomad-rune`, the native `codenomad-rs` backend, and the WebAssembly UI bundle; no bundled Node.js or npm runtime is shipped or required. System tools, the platform WebView (WebView2, WKWebView or WebKitGTK) and the OpenCode service are managed independently.

Use **Settings → OpenCode** for runtime selection, installation/update and explicit service controls. Check [OpenCode setup](opencode.md) before restarting or reloading, especially when other windows/users or Missions share the daemon. Never repeat an uncertain prompt or mutation simply because an update/reconnect finished.
