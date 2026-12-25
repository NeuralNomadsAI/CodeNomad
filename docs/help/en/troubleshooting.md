# Troubleshooting

## Desktop launch problems {#desktop-launch}

### macOS quarantine {#macos-quarantine}

macOS can block the first launch of a downloaded build under quarantine, for example when it lacks Apple notarization. Verify the archive against the official release before allowing it to run.

1. Check the download's origin and the installed app path.
2. If the app is installed at `/Applications/CodeNomad.app`, remove its quarantine attribute:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

3. Launch again. For the **Not Opened** message you can instead, after the blocked launch, choose **Open Anyway** for CodeNomad in **System Settings → Privacy & Security** and confirm with your administrator password.

This changes the macOS quarantine attribute on that application. It does not repair a corrupted download or make an unknown binary trustworthy.

### Linux graphics and FUSE {#linux-graphics}

If the AppImage cannot mount because FUSE is unavailable, use extraction-and-run mode (substitute `arm64` on ARM64 hosts); see [Linux installation](install.md#linux-install):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

If the Linux window fails to open or renders blank, check the graphics drivers. On Debian or Ubuntu, install the Vulkan loader and Mesa drivers (`libvulkan1`, `mesa-vulkan-drivers`) as appropriate for the host. To diagnose GPU startup on Linux, launch with the CPU-first override:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

This keeps eligible opaque windows on the CPU renderer until a frame needs a GPU-only feature. Transparent windows can still use the GPU. If the local `codenomad-rs` backend fails to start, launch the AppImage from a terminal to read startup errors and check that the binary matches the host's architecture and glibc version.

## Git and workspace availability {#git-and-workspaces}

1. Check Git in the backend account's `PATH`, not only inside the agent's shell.
2. Install Git on that host/account if missing, then restart the CodeNomad backend so it inherits the updated environment.
3. Reopen/refresh the workspace and check repository status.

Directory-only conversations remain available without Git; worktree and Git controls do not. On Windows, Git installed only inside WSL is not enough for the Windows backend. A known folder without a repository can expose **Initialize Git**; a missing Git executable is a different condition and must be fixed first. See [requirements](install.md#requirements) and [Files](files.md).

If an owned worktree or conversation placement cannot be verified, open its physical folder explicitly rather than trying arbitrary paths or editing native storage. Force-removing a worktree can destroy uncommitted files; do not use it as a connection repair.

## OpenCode runtime and WSL {#opencode-runtime}

For environment overrides, use **Advanced → Environment Variables**.

1. Open **Settings → OpenCode** and check the **OpenCode version** card (installed version and running service status), then the selected executable under **OpenCode Binary**.
2. Use the supported installation/update action when the required runtime is missing. Current minimum: **2.6.7**.
3. If the installed CLI differs from the running service, decide explicitly whether to restart the shared service.

When OpenCode is not installed, opening a project says so and offers **Open OpenCode Settings**. Choose **Install and start OpenCode** there, then the project opens by itself.

When OpenCode is older than the minimum, opening a project shows both versions and offers **Open OpenCode Settings**. After the update, the same message offers **Restart shared service**, then the project opens by itself.

**Restart OpenCode service** is available under **Troubleshooting** and restarts immediately. It interrupts active work in every connected client and retains session history. **Reload OpenCode configuration** also runs immediately; it keeps the process running, rebuilds loaded Locations and cancels pending questions and permissions. Plan to interrupt work before using either control.

For a WSL executable, confirm the intended distribution and Windows localhost forwarding. Service lifecycle runs inside Linux; CodeNomad must still reach its loopback endpoint from Windows. Never edit the service registration/database or signal guessed Linux process IDs from Windows.

## Login, TLS and direct connectivity {#login-and-tls}

| Symptom | Safe check and recovery |
| --- | --- |
| **Sign in to CodeNomad again** | On the loopback HTTP listener, enter the server username/password and choose **Sign in**. On a paired connection, [pair again](remote-control.md#re-pair). Leave the page open to keep drafts. |
| Server unreachable | Verify the backend is running and use its printed address/actual port. |
| Certificate name/trust error | In a browser, check the IP or hostname against the certificate’s SANs and trust the issuing CA. In CodeNomad, if a pinned generated certificate changes, pair again with a fresh link. See [Generated local CA](remote-access.md#generated-certificates). |
| Direct connection refused | Check effective HTTP/HTTPS binding, firewall and routing. |

Runtime passwords must be supplied on every backend start; a password saved through settings persists. See [security](security.md), [TLS/binding rules](remote-access.md) and [server reference](server.md).

## Remote Control pairing {#pairing}

1. On the host, create a fresh link for the original connection: [Remote Control](remote-control.md#start-and-pair) or [direct HTTPS](remote-control.md#direct-https). Scan its QR code or open the link on the intended device before it expires.
2. If the client shows **Pair this device again**, select **Check connection** after pairing.

Pairing links are single-use and short-lived. Revoked or inactivity-expired device credentials require re-pairing. Closing the desktop windows leaves the server and Remote Control running; **File → Quit Completely** stops both, and an enabled service resumes at the next application launch. See [Remote Control](remote-control.md) for unavailable host-only surfaces and revocation.

## Provider, plugin and extension state {#providers-and-addons}

- Added plugin failed or shows **Not confirmed** — Check the package name, version and registry access of the OpenCode host. Search the OpenCode log for the error reference in the plugin tooltip. **Not confirmed** also appears for a disabled plugin.
- Installed extension missing — Enable it in panel customization.
- **Full timeline unavailable** — Choose **Retry**.

See [Providers](providers.md), [Integrations](integrations.md) and [Extensions](extensions.md).

## History, pending requests and cleanup {#history-and-requests}

Full-history search is not limited to the transcript rows currently loaded. A display filter hides content without deleting it; use [History](history.md) to distinguish search, compaction, technical cleanup and deletion.

For cancelled or partial cleanup, read its progress/receipts before starting another deletion. Cancelling does not undo an already dispatched batch. Do not repair history by editing the native database.

- **History can't be read: CodeNomad must run on the same system as OpenCode.** OpenCode runs in WSL or on another computer: run CodeNomad in that same system.
- **History can't be read: update CodeNomad for this OpenCode version.** This OpenCode stores conversations in a way your CodeNomad does not read: update CodeNomad.

In both cases, only the latest messages are shown.

## Logs and safe diagnostics {#diagnostics}

1. Open **Settings → OpenCode → View OpenCode logs**. The window shows up to 128 KiB from the end of the selected execution host's global log. Choose **Refresh** to reread it.
2. Open **OpenCode Log Level** in **Settings → OpenCode** if you need more detail. For backend logging, see the [server CLI reference](server.md#cli-reference).
3. Open **Settings → Info → Diagnostics** and use **Report a bug**, **Copy to clipboard** or **Download .txt**.

Logging detail can expose paths, output and application data. Redact credentials, pairing links, network addresses, private paths and conversation content before sharing logs/captures. The full diagnostic report includes paths/addresses; the prefilled bug form deliberately excludes them. See [Report a bug](support.md#report-a-bug).
