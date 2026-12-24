# CodeNomad

The native Rust OpenCode client for developers: a desktop, browser and mobile workspace backed by `codenomad-rs` for running many agents across projects, long conversations and Git worktrees.

[Download CodeNomad](download.md)

{{tour-video}}

## Hand long work to Missions {#missions}

Describe the work once. The mission's coordinator plans it as a task tree, delegates bounded tasks to native OpenCode conversations and reports results with their evidence. Run once, at chosen times or intervals, or after a verified project change. A Mission you create in the form is paused by default; enable **Start automatically** to start it after creation. One created by an agent starts at once, unless it has a schedule. See [Missions](missions.md) and [Playbooks](playbooks.md).

## Keep working from your phone {#phone-access}

Remote Control pairs a phone, tablet or another computer with your running CodeNomad backend through a one-use link or QR code, without opening an inbound network port. From the phone you can follow conversations and answer questions and permissions; projects, credentials and agent execution stay on the host. See [Remote Control](remote-control.md) and [Mobile access](mobile.md).

## Find your way through long histories {#large-histories}

Search a conversation's full stored history, or rank results across the opened project and its worktrees, including tool output and thinking when you need them. The message timeline jumps through long sessions without loading every message in between. See [History, search and cleanup](history.md).

## Read this first {#read-this-first}

CodeNomad connects your workspace to one shared OpenCode background service. Sessions and messages belong to OpenCode; tabs, composer drafts and layout belong to the CodeNomad client. Closing a project tab closes that project in CodeNomad, while sessions continue in OpenCode. Reopen the project to find them again. Closing CodeNomad does not stop OpenCode.

1. Check the [host requirements](install.md#requirements) and [OpenCode setup](opencode.md).
2. [Open a project](projects.md), then choose the conversation's Agent, Model and Thinking controls.
3. Check the affected scope before changing credentials, restarting a service or deleting history. Other clients can use the same native service.

The public help site works without CodeNomad, its backend or a login. **Help → CodeNomad Help** on desktop and **Open help** in the command palette open it separately in the current UI language. Language changes do not translate stored conversations.

The desktop app opens a native **Settings** window, including from saved remote projects. Browser and mobile apps show settings inside the main view. Paths such as **Settings → Providers** identify the same section in either view.

For a standalone browser workspace on a prepared host, the [server guide](server.md) explains running `codenomad-rs` and its authentication/TLS requirements:

```sh
codenomad-rs serve --generate-token
```

## Choose your client {#choose-your-client}

| Capability | Local desktop | Direct browser (WASM) | Android app & Remote Control |
| --- | --- | --- | --- |
| Projects, conversations, files and history | Backend's folders and native sessions | Connected server's folders and sessions | Host's authorized workspace surfaces (Android uses the system file picker for attachments and saved files) |
| Settings and windows | Native Settings and multiple desktop windows | Embedded settings | Embedded settings on mobile and web; native Settings in the desktop app |
| Session browser preview | Native WebView (WebView2, WKWebView, WebKitGTK) on Windows, macOS and Linux | Iframe where available | Android WebView in the Android app; iframe in a browser while the host allows web previews |
| Native desktop/browser automation | Open windows and previews, including on other computers connected to the server | Not a substitute for native desktop automation | Desktop app windows on a paired computer; phones and browsers cannot be automated |
| Authentication | Local bootstrap or password session | Password on host loopback; [direct HTTPS pairing](remote-control.md#direct-https) from another device | [Pair by link or QR code](mobile.md#connect) via Remote Control or direct HTTPS |
| Installation and updates | Native app with signed in-app updates | Web app served by `codenomad-rs` | Android `arm64` APK with in-app updates, sideloaded iPhone/iPad app, or mobile browser |

For precise limits, see [browser previews and SideCars](browser-sidecars.md), [Remote Control](remote-control.md) and [mobile access](mobile.md). Project paths resolve on the connected host.

## Know what owns the state {#state-and-scope}

| Term | Meaning in CodeNomad |
| --- | --- |
| Project tab / workspace / instance | A CodeNomad connection to an explicitly opened folder; multiple tabs can use the shared service. |
| Conversation / session | Native OpenCode history and execution associated with its directory. |
| Family | A conversation and its recursive subsessions; relevant to moves, activity and Mission controls. |
| Worktree | An owned repository checkout selected for browsing or session placement. Browsing it does not move a conversation. |
| Location | OpenCode's directory-scoped native runtime context; CodeNomad never unloads it when a project closes. |
| CodeNomad backend | The server providing workspace, Git, authentication and client connectivity. Its account and environment determine backend filesystem access. |
| Configuration | CodeNomad settings under the server's config directory; Global/Project OpenCode settings have their own native scope. |
| Window | Its own tabs, navigation, drafts and restored view. Native history is shared, not copied for each window. |
| Desktop data profile | Native/client storage chosen in Settings; it does not automatically isolate OpenCode sessions or every shared configuration. |

The workspace root limits which folders CodeNomad opens; it is not an agent sandbox. Review [security](security.md) before exposing a host or allowing broad tool access.

## Explore by task {#explore-by-task}

| Task | Guide |
| --- | --- |
| Install or serve the workspace | [Install](install.md), [Server reference](server.md), [Network and TLS](remote-access.md) |
| Work across checkouts and conversations | [Projects](projects.md), [Conversations](conversations.md), [Files](files.md) |
| Find history or safely clean it up | [History](history.md) |
| Set conversation permissions or answer requests | [Permission modes](permissions.md#conversation-mode), [Questions and permissions](permissions.md) |
| Coordinate bounded or scheduled work | [Missions](missions.md) |
| Configure execution and integrations | [OpenCode](opencode.md), [Providers](providers.md), [Integrations](integrations.md) |
| Connect another device | [Remote Control](remote-control.md), [Security](security.md), [Mobile](mobile.md) |
| Adapt the workspace | [Settings](settings.md), [Shortcuts](shortcuts.md), [Voice](voice.md), [Extensions](extensions.md) |
| Manage the native application | [Desktop](desktop.md), [Browser previews and SideCars](browser-sidecars.md), [Updates](updates.md) |
| Diagnose or contribute | [Troubleshooting](troubleshooting.md), [Bug reports and source builds](support.md), [Support CodeNomad](sponsor.md) |

## Monitor work without changing it {#monitor-work}

The Status panel exposes the active session's provider usage and native background Shells. Conversation status and child activity identify working, compacting and input-waiting sessions. Monitoring a background Shell is distinct from sending a composer Shell request or using a separately hosted terminal SideCar.

1. Open **Status → Background Shells** for the selected conversation's Location (or the open workspace when no conversation is selected).
2. Running commands explicitly moved to the background appear on a single line with a discreet status indicator; long commands are truncated. Click the command, or focus it and press Enter or Space, to open its output window.
3. Hover or focus the command, or long-press it on a touch screen, for its full command and status, plus the folder, shell, PID, exit code and start/end dates when available. Press Escape or tap outside to close these details.
4. The trash button sits to the right, outside the command field. For a running shell, choose **Stop and remove** and confirm; if a finished entry is still shown, choose **Remove** and confirm. The trash button acts on the shell without opening its output.

Removing a running Shell stops that process; closing its output window does not.

If a result is uncertain, refresh authoritative state before retrying a mutation; do not submit again merely because a notification or event was missed.
