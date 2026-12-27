# Troubleshooting

Find the message or the symptom, then follow the steps.

## A folder does not open {#opencode-runtime}

### Opening failed · Check folder or session {#opening-failed}

1. Check that the folder still exists on the computer running CodeNomad.
2. Check that OpenCode is installed: in **Settings → OpenCode**, choose **Install and start OpenCode** if it is offered.

When OpenCode is not installed, opening a project says so and offers **Open OpenCode Settings**. Choose **Install and start OpenCode** there, then the project opens by itself.

### OpenCode update required · installed {version}, minimum {minimum} {#opencode-update-required}

Choose **Open OpenCode Settings**, update OpenCode, then **Retry**. See [OpenCode setup](opencode.md).

### OpenCode still does not answer {#opencode-service}

1. In **Settings → OpenCode**, choose **Check status and updates**.
2. Choose **Connect and continue** or **Restart shared service**, whichever is offered.

A [restart interrupts work in every connected app](opencode.md#maintenance).

On Windows, CodeNomad cannot run an OpenCode installed in WSL: [run CodeNomad inside WSL](opencode.md#execution-host) or install OpenCode on Windows.

## Git is missing {#git-and-workspaces}

**Git is not available to CodeNomad.** [Install Git](install.md#requirements) on the computer that holds your folders, then choose **File → Quit Completely** and open CodeNomad again. A Git installed only in WSL does not count for Windows.

**This folder is not a Git repository.** Choose [**Initialize Git**](files.md#initialize-git) if you want worktrees, changes and commits. Conversations work without it.

If a worktree cannot be opened, open its folder directly. Do not force-delete it to fix this: you would lose its uncommitted files.

## Sign-in and connection {#login-and-tls}

| What you see | What to do |
| --- | --- |
| **Connection failed · Check address and password** | Check the server's address and password, and that the server is running. |
| **This computer's server is not responding · Choose File → Quit Completely, then open CodeNomad again** | Do as it says. The next start can take about 30 seconds. If the message comes back, restart the computer. |
| **Sign in to CodeNomad again** | Enter the username and password, then **Sign in**. Leave the page open to keep your drafts. |
| **Pair this device again** | See [pairing](#pairing). |
| **Instance Disconnected** | Choose **Close Tab**, check the server, then open the folder again. |
| Certificate name or trust error | Check the address against the certificate and trust its issuer. If the key of CodeNomad's generated certificate was replaced, pair again. See [certificates](remote-access.md#generated-certificates). |
| Connection refused | Check the address, port, HTTP or HTTPS setting and firewall. |

## Remote Control pairing {#pairing}

1. On the computer running CodeNomad, [create a fresh link](remote-control.md#start-and-pair).
2. Open it, or scan its QR code, on the other device before it expires. Each link works once.
3. Choose **Check connection**.

A device that was revoked or unused for too long must be [paired again](remote-control.md#re-pair).

## The app does not start {#desktop-launch}

### macOS quarantine {#macos-quarantine}

macOS can block a downloaded build the first time. Check that it comes from the official release before you allow it.

After the **Not Opened** message, open **System Settings → Privacy & Security**, choose **Open Anyway** for CodeNomad and confirm. Or remove the quarantine mark:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

This does not repair a damaged download or make an unknown file safe.

### Linux graphics and FUSE {#linux-graphics}

Without FUSE, run the AppImage this way (use `arm64` on ARM computers):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

If the window does not open or stays blank, check your graphics drivers (on Debian or Ubuntu, `libvulkan1` and `mesa-vulkan-drivers`), or try drawing without the graphics card:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Start the AppImage from a terminal to read errors. Check that the file matches your processor. See [Install on Linux](install.md#linux-install).

## CodeNomad stopped working in the browser {#web-crash}

**CodeNomad stopped working** means that the web interface crashed. Choose **Reload**: work in progress continues on the server. If it happens again, report it with the error shown under the message. See [Logs and safe diagnostics](#diagnostics).

## A plugin, extension or timeline is missing {#providers-and-addons}

| What you see | What to do |
| --- | --- |
| A plugin you added failed or shows **Not confirmed** | Check its name, version and registry access from the computer running OpenCode, then search the log for the reference in its tooltip. **Not confirmed** also appears for a disabled plugin. |
| An installed extension is missing | Turn it on in [panel customization](extensions.md). |
| **Full timeline unavailable** | Choose **Retry**. |

See also [Providers](providers.md) and [Integrations](integrations.md).

## History cannot be read {#history-and-requests}

- **History can't be read: CodeNomad must run on the same system as OpenCode.** Run CodeNomad in the same system, for example inside WSL.
- **History can't be read: update CodeNomad for this OpenCode version.** [Update CodeNomad](updates.md).

Until then, only the latest messages are shown.

If a cleanup was cancelled or only partly done, read its progress before you start another: cancelling does not undo what was already sent. Never edit OpenCode's database. See [History](history.md).

## Logs and safe diagnostics {#diagnostics}

- **Settings → OpenCode → View OpenCode logs** shows the end of the log. **OpenCode Log Level** records more detail.
- **Settings → Info → Diagnostics** offers **Report a bug**, **Copy to clipboard** and **Download .txt**.

Before you share logs or a report, remove passwords, pairing links, network addresses, private paths and conversation text. See [Report a bug](support.md#report-a-bug).
