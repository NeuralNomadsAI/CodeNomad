# CodeNomad Architecture

| Sub-guide | Topics |
|---|---|
| [ARCHITECTURE_BOUNDARIES.md](ARCHITECTURE_BOUNDARIES.md) | API boundaries (temporary project discard, conditional file writes, OpenCode config saves, Git commit replacement) and client/events (deferred transcript media, saved-profile backend relay, notifications, server metadata contract) |

## Overview

Rune runs on desktop, in the browser as WebAssembly, and on Android and iOS. It talks to `codenomad-rs` over HTTP, SSE and WebSockets through `crates/codenomad-client`. The Rust server connects to one externally owned OpenCode V2 service.

| Area | Entry point |
|---|---|
| Application and OS adapters | `packages/rune-app/src/` ([Rune](RUNE.md), [Web and mobile](RUNE_WEB.md)) |
| HTTP router and listeners | `packages/server-rs/src/main.rs` ([server guide](../packages/server-rs/README.md)) |
| CodeNomad client and scoped OpenCode requests | `crates/codenomad-client/src/` |
| Theme, shared controls, renderers and catalogues | `crates/rune-theme-codenomad/` |
| Embedded native webviews and signed updates | `crates/codenomad-desktop-webview/`, `crates/codenomad-desktop-updater/` |
| Child processes, Windows setup and notifications | `crates/codenomad-host-process/`, `crates/codenomad-rune-setup/`, `crates/codenomad-windows-install/`, `crates/codenomad-windows-notifications/` |
| Right-panel scripts and theme style enforcement | `crates/codenomad-panel-script/`, `crates/rune-style-policy/` |
| Page automation scripts | `crates/codenomad-desktop-webview/page/` |

The server gives OpenCode its agent tools over `client-mcp` (`packages/server-rs/src/agent_tools.rs`), runs Missions, and reads transcripts, history search, outlines, images and attachments from OpenCode's SQLite database on the same system. A served server writes the extensions' [agents and skills](PANEL_EXTENSIONS.md#agents-and-skills-as-opencode-files) in OpenCode's global configuration folder. See [history](SESSION_HISTORY_NAVIGATION.md), [pruning](SESSION_PRUNING_RPC.md), [Missions](MISSIONS.md), [memory](AGENT_MEMORY.md) and [automation](BROWSER_AUTOMATION.md).

## Shared Service And Locations

`packages/server-rs/src/opencode/{mod,daemon,launch,admission,update}.rs` uses the selected host CLI's `service status`, `service start` and `service get password` commands. It authenticates the loopback endpoint and qualifies its API before use. The minimum version is 2.6.7 and the recommended version is 2.7.0; unfamiliar version labels receive an authenticated contract check. Acquisitions after the 30-second recheck interval rediscover the daemon. A failed discovery can retain a working connection; a different authenticated endpoint supersedes it, and relay or stream failures can retire it. Only an explicit service action stops or restarts the daemon. The installer in `opencode/install/` downloads and installs verified artifacts directly.

On Windows, a standalone server (`packages/server-rs/src/opencode/login_start_windows.rs`) can register **Launch at startup** for a WSL executable by running `wsl.exe --distribution … --exec … serve --service` for the selected distribution. The daemon acquisition and service-action routes require a host executable.

OpenCode owns its service database and startup environment. When starting a missing daemon, `opencode/launch.rs` applies allowed `server.environmentVariables` from the configuration while preserving the ambient `NODE_EXTRA_CA_CERTS`. `opencode/session_environment.rs` applies the admitted profile snapshot before prompt, command and Shell sends. `OPENCODE_DB` and `XDG_STATE_HOME` are excluded. See [session environment](SESSION_ENVIRONMENT.md).

`packages/server-rs/src/workspaces.rs` validates each selected directory against native location metadata and publishes a logical workspace occurrence. Closing a tab detaches it immediately and sends a best-effort background `DELETE /api/workspaces/:id` for its owned record. Tab restoration uses the saved client snapshot. On browser departure, `packages/rune-app/src/platform/storage/web.rs` can checkpoint that snapshot and send keepalive deletions for the old records. The shared service retains native locations and conversations. See [projects](PROJECTS.md).

## Native Profiles, Windows, And Client State

`packages/rune-app/src/platform/data_profiles/selection.rs` selects the data profile from `choices.json`. `platform/launch.rs` coordinates window focus per profile/config identity; the desktop server is shared per configuration directory. With `focusExistingWindowOnSecondLaunch` enabled, a second launch can focus an eligible local window. It opens a new window when the existing one is connected to a remote server. `--new-window` bypasses the focus handoff. `platform/storage/native/windows.rs` maintains the profile's `windows-v1.json` registry. `platform/window_restore.rs` and `workspace/persistence.rs` restore per-window placement, zoom, tabs and drafts. The persistence reader can seed a fresh Rune snapshot from a compatible saved desktop snapshot for the same profile and configuration; clearing startup state disables import. See [desktop profiles](DESKTOP_DATA_PROFILES.md).

`packages/rune-app/src/preview/` owns session preview targets. `crates/codenomad-desktop-webview` supplies WebView2, WKWebView, WebKitGTK (X11 or XWayland), Android WebView and iOS WKWebView hosts. The WebAssembly client uses sandboxed preview frames and a source-checked bridge for element comments. Native right-panel extensions use the permission-scoped `crates/codenomad-panel-script` runtime (`packages/rune-app/src/panel_scripts/`). The signed desktop and Android update path is in `crates/codenomad-desktop-updater` ([updates](TAURI_UPDATER.md#rune)).

`packages/server-rs/src/previews/` serves capability-scoped HTTP and WebSocket previews and strips request cookies and response `Set-Cookie`. Direct path-proxied content (`proxy.rs`) uses an opaque sandbox CSP and `Referrer-Policy: same-origin`. For saved-server content (`remote.rs`), the application host path uses an opaque sandbox with `Referrer-Policy: no-referrer`; the separate per-token `preview.localhost` host uses `allow-same-origin` and `Referrer-Policy: same-origin` to retain its own origin. The bounded document rewrite and `previews/runtime.html` bridge route root-relative resources, browser requests and navigation through the capability; storage receives a per-page memory fallback when the opaque origin rejects it. A Referer asset fallback is constrained by preview and listener authority. See [remote preview transport](BROWSER_REMOTE_PREVIEW.md#remote-preview-content-transport).

### From a desktop launch to a connected window

On a normal local launch, the desktop attaches to a `codenomad-rs` server
that outlives its windows, or starts it. Closing every window leaves the
server, Remote Control and running work active; **Settings → Info →
Troubleshooting → Stop server** stops the server. OpenCode runs as a separate service and survives both.

1. [Application startup](../packages/rune-app/src/main.rs) resolves the
   [profile](DESKTOP_DATA_PROFILES.md) and checks the
   [launch coordinator](../packages/rune-app/src/platform/launch.rs). If a
   running process accepts a focus request, the new process exits.
2. For [`BootPlan::Desktop`](../packages/rune-app/src/platform/boot/plan.rs),
   [`connect_or_start`](../packages/rune-app/src/platform/host/detached.rs)
   reads `<data>/runtime.json`, where `<data>` is the configuration
   directory. A live server of the same version is reused. A server of another
   version is asked to stop and gets five seconds to exit.
3. Without a usable server, the desktop starts
   `serve --desktop-daemon --host-from-config` detached from its own process.
   The server holds [`<data>/server.lock`](../packages/server-rs/src/host/daemon.rs),
   so one desktop server runs per configuration directory, then publishes its
   URL, version and attach token in `runtime.json`.
4. The desktop exchanges the attach token for a session cookie, also when a
   password protects the server: only the OS account that owns `runtime.json`
   can read the token. If the server refuses it, the window attaches without a
   session and asks for the password. Version changes, updates and
   [Retry after a failed start](../packages/rune-app/src/platform/host/detached.rs)
   use the same token to stop the server through `POST /api/host/shutdown`. Any signed-in client can call
   `POST /api/host/shutdown` or `POST /api/server/restart`, paired devices and
   servers included.
   A server that does not stop finds `<data>/stop-request`, naming its
   `startId`, on a [thread of its own](../packages/server-rs/src/host/daemon.rs).
   It ends itself only when no stop has started 30 s later, so a server that is
   stopping is left to finish saving. No process is ended by its ID: one frozen
   as a whole, or hung while it stops, stays until ended by hand.
5. The `(Backend, LocalHost)` pair reaches
   [`poll_boot`](../packages/rune-app/src/launcher/connection/projects_refresh.rs).
   The launcher sets up the connection and requests metadata and projects. If
   the launcher connects but opening a folder fails, follow
   [OpenCode acquisition](OPENCODE_RUNTIME_SETUP.md#opening-a-workspace).

### A window that loses the local server

Each window watches `runtime.json` and `server.lock`
([`reattach.rs`](../packages/rune-app/src/platform/host/reattach.rs)) and
attaches again when another server runs or its own died, then opens the tab's
folder again under the conversation on screen, which keeps its reading place and
draft. A background tab's folder opens again when the tab is shown.

- A record whose lock is free for 1.5 s means the server died: the window starts
  one by the launch path, at most three times in two minutes, then shows Retry.
- A removed record means a deliberate stop (**Stop server**, an update, a
  signal): the window starts nothing and joins the next server that appears.
  A closing window waits for a server it is starting to publish, so that the
  next launch finds it, and ends one still unpublished after 7 s.
- A running server of another version is joined. Only an application launch
  stops it.
- A window on a remote server ignores all of this.

The server reads its listening mode, HTTPS port, certificates and environment
when it starts. Reopening a window does not apply a change to them; restarting
the server does, except for the environment: a restart keeps the one of the first
start. On Windows it takes the current machine and user `PATH` first, then what
the process had besides ([`relaunch.rs`](../packages/server-rs/src/host/relaunch.rs)).
Any other variable needs the server stopped and the application reopened. After
`POST /api/server/restart`, the
[replacement server](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#did-the-server-restart) keeps the bound ports,
except an HTTPS port that was busy and is now free.
While `ui.settings.keepComputerAwake` is enabled or a session works, the desktop server
[keeps the computer awake](../packages/server-rs/src/host/wake_lock.rs) (display
sleep still permitted), even with no window open, observing config changes live
on a dedicated wake-lock thread and releasing the lock on stop. On Linux it uses
`gnome-session-inhibit --inhibit suspend` when GNOME is reachable, falling back
to `systemd-inhibit`.

`BootPlan::Isolated`, selected by an explicit `RUNE_SERVER_BIN`,
`RUNE_HOST_ROOT` and a `CODENOMAD_PROFILE` starting with `trial-`, runs the
backend as a [child process](../packages/rune-app/src/platform/host/lifecycle.rs)
that stops with its owner.

## Feature Ownership

| Feature | Owner |
|---|---|
| Sessions, messages, Forms, permission evaluation and settlement | OpenCode V2 |
| Session Shell and conversation instructions | Native session Shell and instructions entry APIs |
| Background Shells | `packages/server-rs/src/opencode_proxy/shells.rs` joins running native shell jobs to Location-scoped shell records. Tool shells use the originating session Location; direct shells use `cwd`. Output preserves native cursors and removal revalidates ownership. Status refreshes on shell events, tool completion and reconnect. |
| Interactive PTY | The server proxy allowlists native `/api/pty` list, get, create, update and delete operations (`packages/server-rs/src/opencode/allowlist.txt`). Attachment routes (`/api/pty/:ptyID/connect-token` and `/api/pty/:ptyID/connect`) are outside the allowlist. Rune's shell UI uses session Shell and Background Shells. |
| Workspace, files, Git and permission block ownership | `packages/server-rs/src/{workspaces.rs,worktrees/,files/,git/,sessions/permission_mode/}` |
| Remote Control | `packages/server-rs/src/{remote_control/,auth/}` with OpenTunnel and direct HTTPS |
| Agent tools | `packages/server-rs/src/{agent_tools.rs,tool_link.rs,automation/,memory/,direct/,help/}`; desktop operations in the server and Rune host |

## Persistence

`packages/server-rs/src/settings/document.rs` resolves `config.yaml`, `state.yaml` and `instances/` under the selected config directory (default `~/.config/codenomad/`). `settings/migrate.rs` reads `config.json` as migration input. Device pairing, auth and TLS state live in the selected backend's private storage.

`packages/server-rs/src/host/log_file.rs` writes timestamped `logs/server.log` by default, rotating to `server.previous.log` at 5 MiB. `--log-level` sets its threshold; `--log-destination` chooses another file or `stdout` to disable file logging. `host/ui.rs` serves the selected bundle or local development proxy.

On shutdown, `packages/server-rs/src/main.rs` clears the attach token, cancels streams and pending desktop requests, drains the local listener, removes `runtime.json`, drains the remaining listeners within their budgets, disposes of saved-profile forwards, and removes the automation bridge record before the final shutdown handshake (or before self-relaunching, or exiting 75 under the Windows login launcher, after a restart request). OpenCode stays running.

## Implementation Map

Start at [`packages/server-rs/src/main.rs`](../packages/server-rs/src/main.rs) for HTTP routes, [`packages/rune-app/src/main.rs`](../packages/rune-app/src/main.rs) for the application, and [the documentation index](INDEX.md) for individual feature contracts.

## Agent conventions

- SideCars served by the web UI’s own backend are trusted tools and use same-origin framing. Rune marks SideCars opened from saved servers as restricted: the iframe has an opaque sandbox origin on the application-host path or retains its isolated per-token `*.preview.localhost` origin (`packages/rune-app/src/preview/{mod,web}.rs`). The loopback router requires a valid local principal through `auth::admit` before dispatching `/sidecars/` to `packages/server-rs/src/sidecars/proxy.rs`. With `server.sidecarsOverDirectHttps` enabled, paired browsers on verified direct HTTPS origins can also access SideCar HTTP and WebSocket content. The proxy filters CodeNomad cookies in both directions, preserves service cookies, removes upstream `X-Frame-Options` and `frame-ancestors` directives from `Content-Security-Policy` and `Content-Security-Policy-Report-Only` while preserving other CSP directives, and appends `Content-Security-Policy: frame-ancestors 'self'`. OpenTunnel keeps `/sidecars/` closed. See [Remote Control admission](REMOTE_ACCESS_ADMISSION.md#admission) and keep preview capabilities and SideCar authority separate.
