# OpenCode setup

## Select or install the CLI {#select-cli}

1. Use the desktop app or open the printed **Local Connection URL** in a browser on the server host. A browser [paired over HTTPS](remote-control.md) works too. Open **Settings → OpenCode** and select **This computer** if the server selector is visible. Use the **OpenCode Binary** card below **OpenCode version** to select the executable.
2. Leave the automatic entry selected, or expand **Choose another binary…**, enter the executable path and choose **Add**.
3. Use **Check status and updates**. If OpenCode is missing, choose **Install and start OpenCode**; review the host and installation scope first.
4. If setup offers **Connect and continue**, use it after resolving the reported problem.

**Install for the user and configure PATH** changes that user's terminal setup; open a new terminal afterward. In a browser, enter an executable path on the server host; there, **View OpenCode logs** is only available through the host's local connection.

When an older OpenCode comes first on PATH, the offered action depends on how it was installed. For OpenCode 1.x installed with npm, **Replace OpenCode {version} with OpenCode 2** asks for confirmation, removes that npm package and installs OpenCode 2 in the same npm folder; the OpenCode data folder is kept, and OpenCode 2 imports 1.x conversations itself. An older or unusable OpenCode installed another way (winget, Homebrew, manual) is never modified: **Install OpenCode 2 for CodeNomad** installs OpenCode 2 in the user npm folder beside it, and CodeNomad then uses that copy. If that older command itself sits in the user npm folder (for example a link in `~/.local/bin`), or that folder cannot be written, setup explains why instead of offering the action: move or rename the command, or fix the folder's permissions, then choose **Check status and updates**. A terminal's `opencode` command may still start the older version. An explicitly selected custom executable is never replaced.

The **OpenCode version** card shows **Running service** separately when it differs from **Installed version** or is unknown. **Version details** shows the minimum version and, when different, the recommended version.

## Required, recommended and unverified versions {#versions}

| Classification | Current requirement | Meaning |
| --- | --- | --- |
| Minimum | OpenCode **2.4.2** | Required for this CodeNomad release. Conversations saved by earlier versions stay readable after updating. |
| Recommended | See **Version details**. | Recommendation for the connected CodeNomad server. |
| Unverified | A newer or custom version not fully validated | Not rejected merely for being untested; the connected service's actual API contracts are checked. |

## Host, WSL and shared-service scope {#execution-host}

On Windows, the shared service needs a Windows executable, and the **OpenCode Binary** card rejects WSL paths. On a [standalone server](server.md), **Launch at startup** can run a WSL executable in its distribution if its path is already set in `server.opencodeBinary`.

Closing a project tab detaches it immediately and CodeNomad tries to delete its backend workspace record in the background. **Restore previous state** reopens tabs from saved client state; leaving the browser page can release the old workspace records. The shared OpenCode service keeps running even if the CodeNomad backend shuts down. Reopen the project to find its sessions. See [Projects](projects.md).

## Launch at startup {#login-start}

In **Settings → OpenCode**, **Launch at startup** has your operating system start the CodeNomad server (and OpenCode) in the background when you sign in, even with CodeNomad closed. It is off until you turn it on, takes effect at your next sign-in and applies to your account on the computer running the CodeNomad server. Updating CodeNomad refreshes the registration automatically. On a [standalone server](server.md), it starts only OpenCode, which Windows does not restart after a crash.

| System | What starts CodeNomad | After a crash |
| --- | --- | --- |
| Windows | A hidden scheduled task for your account, without password or administrator rights. | Restarted with backoff. |
| macOS | A LaunchAgent. | Restarted by macOS. |
| Linux | A systemd user service started at login, without enabling lingering. | Restarted by systemd. |

Turning it off removes only that task, LaunchAgent or service; a running CodeNomad server and OpenCode keep running. **Unavailable on this system** appears when the CodeNomad server runs inside WSL or on another system without login start.

## Update, restart or reload {#maintenance}

1. In **Settings → OpenCode**, pick **Server** when remote servers are configured (**This computer** by default), then choose **Check status and updates**.
2. To replace installed CLI files, choose **Update to OpenCode {version}** when offered. Wait for completion.
3. Review the running-service status. Use **Restart shared service** only when you intend to activate the selected installation for every connected client.
4. For a process restart without installing anything, expand **Troubleshooting** and choose **Restart OpenCode service** to restart immediately.

Selecting a saved remote **Server** lets you manage its OpenCode runtime, updates, shared service and **Launch at startup**. To select the executable, open CodeNomad on that server host and use its **OpenCode Binary** card. Log level and logs are also host-local.

CodeNomad passes the saved log level when it starts the shared OpenCode service. A log level saved by OpenCode itself takes precedence.

| Action | Scope and effect |
| --- | --- |
| Update CLI | Changes the supported installed executable; does not implicitly restart the running daemon. |
| Restart service | Replaces the shared process and interrupts active work in all connected OpenCode clients; session history remains. |
| Reload OpenCode configuration | Keeps the process. For all connected clients, cancels pending permissions/Forms, closes interactive terminals and can interrupt active work. Background Shell commands keep running. |

Use **Reload OpenCode configuration**, under **Troubleshooting** when the running service supports it, when a saved configuration or installed plugin remains unavailable. Selecting it starts the reload immediately and can interrupt active work in all connected clients. CodeNomad will not use an older selected CLI to downgrade a newer running daemon.

## Session environment {#session-environment}

1. Open **Settings → Advanced** and expand **Environment Variables**.
2. Add overrides, or select a saved variable to edit its value and choose **Save**, or remove it. Saved names are read-only.
3. Send the next prompt, custom command or session shell request through CodeNomad to apply the current environment to that conversation.

This is a configuration-profile setting. Merely opening/reading a conversation or saving settings does not alter a native session. Removing an override restores the execution host's inherited value, or removes it if absent there.

The environment controls subsequent local shell launches in that native session. Already running processes retain their environment. It does **not** reconfigure providers, MCP/LSP servers, independent terminals or Location-only background shells. Queued prompts do not each capture their own environment, and another OpenCode client can replace the same session environment. Do not assume child sessions created wholly within OpenCode receive a CodeNomad send-time update.

Allowed variables are also passed when starting a stopped service; connecting to an existing daemon does not change its process environment. If the CodeNomad server runs inside WSL, values are combined with the Linux environment.

## Edit native configuration files {#configuration-files}

1. Open **Settings → Config Files** and select **File**.
2. Check the displayed path, edit, then choose **Save**.
3. Use **Reload** to reread the file; this is not **Reload OpenCode configuration**.

Config Files opens `opencode.json` and `opencode.jsonc` in the global directory reported by the connected OpenCode daemon. Use the displayed path to verify the target.

Saving writes the file as text; it does not validate the entire native configuration or restart/reload OpenCode. Coordinate edits with other clients: this surface does not offer an external-change merge. Keep a copy before replacing substantial configuration. Switching files or reloading a dirty draft asks whether to discard it.

See [Integrations](integrations.md), [Providers](providers.md), [Missions](missions.md) and [OpenCode documentation](https://opencode.ai/v2/docs/) for configuration-specific workflows.
