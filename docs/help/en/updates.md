# Updates

## Choose the release feed {#feed}

1. Open **Settings → Info → Updates**.
2. Set **Update feed** to **Stable releases**, **Previews and stable releases**, or **Alpha releases (Rune)**.
3. Choose **Refresh** to check for updates and review the offered release before accepting an installation.

The feed changes offered releases only. Desktop data profiles, drafts, windows, OpenCode sessions and service configuration stay unchanged. Without an explicit selection, `-alpha` builds default to alpha, `-dev` builds default to previews, and other builds default to stable.

Stable selects the latest final release carrying `latest-rune.json` and refuses a lower semantic version. Preview and alpha feeds use publication time when available, so a later publication can be offered even with a lower version number. Prerelease packages are for testing; inspect release notes and protect important drafts before restarting.

## Update a desktop or Android installation {#desktop-update}

1. On desktop, use **Help → Get Updates...**, the update notification, or **Settings → Info → Updates**. On Android, open **Settings → Info → Updates** or follow the in-app update notification.
2. On an eligible desktop installation, review the verified offer and choose **Install and restart** explicitly.
3. On Android, choose **Install and restart**. The first time, allow CodeNomad to install apps on the settings page Android opens. On Android 12 and later, updates then usually install without confirmation; the app closes, and you open it again.
4. Save important work in every window before installation/restart, then verify **Settings → Info** after relaunch.

| Installation | In-app update behavior |
| --- | --- |
| Windows x64 (`CodeNomad-windows-x64-<version>-setup.exe`) | Verifies the installer signature and checks SHA-256 when provided, then runs the staged setup to replace and relaunch the app. |
| macOS Apple Silicon / Intel (`.app` bundle) | Downloads and verifies the signed `.app.tar.gz` payload, atomically swaps the writable `.app` bundle, and relaunches. |
| Linux x64 / arm64 AppImage | Requires an embedded updater key and `$APPIMAGE` pointing to a regular file in a writable parent directory. Both the file and its parent must be non-symlinks. The updater downloads and verifies the signed `.AppImage`, replaces it atomically, and relaunches. |
| Android `arm64` APK | Verifies `latest-rune.json` and its Ed25519 minisign signature (`latest-rune.json.sig`), then offers **Install and restart**: the app downloads the APK, checks its signature and SHA-256, and installs it over itself. |
| Manual download | On Android, the fallback is **Download APK** when offered. Desktop and browser use **Download update** to open the release page. |

In **Settings → Info → Updates**, eligible desktop installations and Android show **Install and restart** when a verified release is available. **Help → Get Updates...** runs the desktop update check and notifies you when an update is ready.

In-app installation verifies the payload signature and checks SHA-256 when present. Stable releases and Android also require verification of the detached signature on `latest-rune.json` and a payload SHA-256. A desktop build without an updater key can offer **Download update**, which opens the release page without verifying the manifest.

Desktop installation saves window state, closes all windows of the profile, and stops the owned local `codenomad-rs` backend before replacing and restarting the app. The shared OpenCode daemon keeps running while CodeNomad's backend-dependent features wait for the app to return.

## Update from CodeNomad 2.0.x {#from-2-0}

CodeNomad 2.1 needs no plugin in OpenCode. It removes the one that earlier versions installed and moves your Missions to the CodeNomad server, once.

Stop every CodeNomad 2.0.x that is still running, servers included: until then, the Missions do not move and the plugin stays. If you go back to 2.0.x, it shows the Missions as they were at the update, paused: resume the ones you want. What they did in 2.1 is not carried back. See [Missions](missions.md#lifetime).

## Update a standalone server {#standalone-update}

1. Identify how you run `codenomad-rs` (release binary or source build) and save any work that depends on that backend.
2. Stop the running `codenomad-rs` process using its normal process or service control.
3. Replace the `codenomad-rs` binary and its sibling directory, `public/`, from the same server archive. For a source build, see [Build from source](support.md#build-from-source).
4. Restart `codenomad-rs` with the same `--config` path, authentication and TLS flags; see [Standalone server](server.md).

For a supported standalone installation, `codenomad-rs --upgrade` can replace the binary and web bundle in place. It uses a feed argument first, then `CODENOMAD_UPDATE_FEED`, then a default based on the installed version. **Update feed** in Settings controls the releases offered in the app. See [Standalone server](server.md) for upgrade options.

## Keep OpenCode maintenance separate {#opencode-separate}

CodeNomad updates, OpenCode CLI updates, shared service restarts and native configuration reloads are separate operations. Configuration reloads affect loaded Locations and requests.

Desktop builds bundle `CodeNomad`, the native `codenomad-rs` backend, and the WebAssembly UI bundle; no bundled Node.js or npm runtime is shipped or required. System tools, the platform WebView (WebView2, WKWebView or WebKitGTK) and the OpenCode service are managed independently.

Use **Settings → OpenCode** for runtime selection, installation/update and explicit service controls. Check [OpenCode setup](opencode.md) before restarting or reloading, especially when other windows/users or Missions share the daemon. Never repeat an uncertain prompt or mutation simply because an update/reconnect finished.
