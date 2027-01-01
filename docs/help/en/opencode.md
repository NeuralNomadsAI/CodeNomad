# OpenCode setup

CodeNomad runs your agents with OpenCode, installed on the computer that runs the CodeNomad server. All its apps share one OpenCode service.

## Select or install the CLI {#select-cli}

1. Open **Settings → OpenCode**. Pick **This computer** if a **Server** list is shown.
2. Look at **OpenCode version**. If OpenCode is missing, choose **Install and start OpenCode**.
3. Choose **Check status and updates**, then **Connect and continue** if it is offered.

To use another installation, open **Choose another binary…** under **OpenCode Binary**, enter its path on that computer and choose **Add**. This works in the desktop app, in a browser on that computer and in a [paired browser](remote-control.md).

**Install for the user and configure PATH** changes your terminal setup; open a new terminal afterwards.

### An older OpenCode comes first {#older-opencode}

| Offered action | What it does |
| --- | --- |
| **Replace OpenCode {version} with OpenCode 2** | For 1.x installed with npm. After you confirm, removes it and installs OpenCode 2 in the same place. Your OpenCode data is kept, and OpenCode 2 imports 1.x conversations. |
| **Install OpenCode 2 for CodeNomad** | For an older copy installed another way. It is left untouched; your terminal may still start it. |

If neither is possible, CodeNomad says which command or folder to fix; then choose **Check status and updates**. A custom executable you selected is never replaced.

## Update, restart or reload {#maintenance}

1. In **Settings → OpenCode**, choose **Check status and updates**.
2. Choose **Update to OpenCode {version}** when offered, and wait. The running service is not restarted.
3. To use the new version, choose **Restart shared service**.

| Action | Effect |
| --- | --- |
| **Restart shared service**, or **Restart OpenCode service** under **Troubleshooting** | Acts on every app connected to this OpenCode and interrupts their work. Conversation history stays. |
| **Reload OpenCode configuration** under **Troubleshooting** | Keeps the process. Cancels pending permission requests and questions, closes interactive terminals and can interrupt work, in every connected app. Background commands keep running. |

Reload when a saved setting or an installed plugin does not show up. Both **Restart OpenCode service** and **Reload OpenCode configuration** start as soon as you click.

Choose a saved server in **Server** to manage its OpenCode from here.

## Required, recommended and unverified versions {#versions}

- Required: OpenCode 2.6.7 or later. Conversations saved by earlier versions stay readable.
- Recommended: shown under **Version details** when it differs from the required version.
- Newer or custom versions: accepted as long as they offer what CodeNomad needs.

**Running service** appears beside **Installed version** when the two differ.

## Launch at startup {#login-start}

**Settings → OpenCode → Launch at startup** starts the CodeNomad server and OpenCode when you sign in to your computer, even with CodeNomad closed. It is off by default and takes effect at your next sign-in. On a [standalone server](server.md), only OpenCode starts.

| System | What starts it | After a crash |
| --- | --- | --- |
| Windows | A hidden scheduled task, without administrator rights | Restarted, except for a standalone server's OpenCode |
| macOS | A LaunchAgent | Restarted |
| Linux | A systemd user service, started when you sign in | Restarted |

Turning it off removes that entry; what is running keeps running. **Unavailable on this system.** appears where this is not supported, such as inside WSL.

## Session environment {#session-environment}

Set variables for the commands that agents run.

1. Open **Settings → Advanced → Environment Variables**.
2. Add a variable, or change a value and choose **Save**.
3. Send your next message. The conversation uses the new values from then on.

Removing a variable gives back the computer's own value. Running processes keep the values they started with. These variables do not configure providers, MCP or LSP servers, separate terminals or background commands. They also apply when CodeNomad starts a stopped OpenCode service, not to one already running.

## Edit native configuration files {#configuration-files}

1. Open **Settings → Config Files** and pick a **File**: the global `opencode.json` or `opencode.jsonc`. By default, CodeNomad selects the existing file (`opencode.jsonc` if both exist or neither exists yet) and remembers the last file you chose.
2. Check the path shown, edit, then choose **Save**.

Keep a copy before large changes. A syntax error is shown with its line but does not block saving, and changes made elsewhere are not merged. If a save reports a conflict or a partial write, your draft stays: copy your edits before you choose **Reload**, which rereads the file without reloading OpenCode.

## Windows and WSL {#execution-host}

On Windows, CodeNomad needs a Windows OpenCode: it cannot run one installed in WSL. To work in WSL, run the [CodeNomad server](server.md) inside it.

The one exception: a standalone Windows server can start a WSL executable with **Launch at startup**, if `server.opencodeBinary` already holds its path.

See also [Providers](providers.md), [Integrations](integrations.md) and the [OpenCode documentation](https://opencode.ai/v2/docs/).
