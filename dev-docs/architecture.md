# CodeNomad Architecture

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

`packages/server-rs/src/previews/` serves capability-scoped HTTP and WebSocket previews and strips request cookies and response `Set-Cookie`. Direct path-proxied content (`proxy.rs`) uses an opaque sandbox CSP and `Referrer-Policy: same-origin`. For saved-server content (`remote.rs`), the application host path uses an opaque sandbox with `Referrer-Policy: no-referrer`; the separate per-token `preview.localhost` host uses `allow-same-origin` and `Referrer-Policy: same-origin` to retain its own origin. The bounded document rewrite and `previews/runtime.html` bridge route root-relative resources, browser requests and navigation through the capability; storage receives a per-page memory fallback when the opaque origin rejects it. A Referer asset fallback is constrained by preview and listener authority. See [remote preview transport](BROWSER_PAGE_ENGINE.md#remote-preview-content-transport).

### From a desktop launch to a connected window

On a normal local launch, the desktop attaches to a `codenomad-rs` server
that outlives its windows, or starts it. Closing every window leaves the
server, Remote Control and running work active; **File → Quit Completely**
stops the server. OpenCode runs as a separate service and survives both.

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
   session and asks for the password. Version changes, updates and **Quit
   Completely** use the same token to stop the server through
   `POST /api/host/shutdown`. Any signed-in client can call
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
- A removed record means a deliberate stop (Quit Completely, an update, a
  signal): the window starts nothing and joins the next server that appears.
  A closing window waits for a server it is starting to publish, so that Quit
  Completely finds it, and ends one still unpublished after 7 s.
- A running server of another version is joined. Only an application launch
  stops it.
- A window on a remote server ignores all of this.

The server reads its listening mode, HTTPS port, certificates and environment
when it starts. Reopening a window does not apply a change to them; restarting
the server or quitting completely and reopening does. After
`POST /api/server/restart`, the
[replacement server](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#did-the-server-restart) keeps the bound ports.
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

## API Boundaries

- **CodeNomad `/api/*`** owns project/worktree lifecycle, filesystem and Git operations, configuration/state, permission mode, pending-request recovery, previews, SideCars, speech and Remote Control. Route families are registered in `packages/server-rs/src/main.rs`; each domain validates its own requests.
- **Native `/workspaces/:id/instance/api/*`** is an explicit method/path allowlist (`packages/server-rs/src/opencode/allowlist.txt`). The [proxy](../packages/server-rs/src/opencode_proxy/) supplies shared-service authentication, validates prompt files and selectors, and checks session location against the selected workspace and live linked checkouts. Admission and forwarding retain the same daemon connection. Review every upstream addition before exposing it.
- **Desktop automation** uses the token-authenticated local bridge in `packages/server-rs/src/automation/`, with project/session ownership checks and a channel to the desktop process for host operations: an authenticated long poll per attached window (`automation/developer/{windows,channel}.rs`), from the server's PC or a connected computer, or `host/native_parent.rs` for a child backend.
- **Remote ingress** pairs devices on an admissible direct HTTPS origin or through OpenTunnel (`packages/server-rs/src/auth/remote.rs`, `remote_control/`). The gate uses `route_path` to validate and interpret the target before applying its origin, device and method/path policy. Keep the route decision on the validated path. A revoked device loses its bound sockets; paired browsers and paired servers share the closed paths (`auth_types/paths.rs`). Headless `serve --remote-control` starts or resumes the tunnel under the owner lease. The `pair` CLI uses the private loopback route in `packages/server-rs/src/remote_control/cli_pair.rs`.
- **Conversation permission mode** is CodeNomad's owned rule block (`packages/server-rs/src/sessions/permission_mode/`). OpenCode evaluates and settles the same native rules for both CodeNomad and the terminal. `session.permissions` invalidates the displayed mode. See [conversation permissions](NATIVE_INTERRUPTION_PERMISSIONS.md#conversation-permissions).

### Discarding a temporary project

The [native fixture](../scripts/test-temporary-workspaces-native.mjs) creates
`scratch.txt`, a parent conversation and a child in a temporary folder. A
conversation in a second project survives **Discard**. Move the child there,
however, and deleting the parent could also delete that child. The server
refuses the whole operation before the first session deletion.

Follow `POST /api/workspaces/{id}/discard` from the
[close dialog](PROJECTS.md#temporary-projects) to
[`discard_owned`](../packages/server-rs/src/temporary_workspaces/handlers.rs):

1. [Inventory](../packages/server-rs/src/temporary_workspaces/sessions.rs)
   scans session pages for the folder and its subfolders, then follows
   `parentID` queries to find descendants outside the tree. Check activity,
   session ownership and family boundaries before proceeding.
2. The server rechecks overlapping tabs and reserves the deletion root
   against new opens. For explicit discard it checks the folder identity
   and nested mounts before deleting sessions deepest first. Each native
   `DELETE` needs a success status or a 404 with `SessionNotFoundError`
   and the matching `sessionID`.
3. The server removes the folder, closes the workspace record, then updates
   the temporary registry. `onlyIfEmpty` uses an empty-directory removal
   and skips session deletion.

If the caller disconnects, the spawned task can finish. Compare the
[failure cases](../packages/server-rs/src/temporary_workspaces/tests/discard.rs)
before interpreting [the tab's recovery](SESSION_DRAFTS_RECOVERY.md#when-a-temporary-project-closes):

| Last failure | What remains |
|---|---|
| Unconfirmed session deletion | Folder and workspace remain. Earlier deletions stand. |
| Folder removal after session deletion | The workspace and registry entry remain available for retry. |
| Registry cleanup | The folder and workspace are already gone. Even HTTP 500 can carry `temporary_not_found`. |

### Conditional file write path

[`PUT /api/workspaces/{id}/files/content`](../packages/server-rs/src/files/mod.rs)
caps JSON bodies at 32 MiB and `contents` at 5 MiB
([`put.rs`](../packages/server-rs/src/files/put.rs)).
Trace [the editor's preflight](FILES_PANEL_READER.md#saving-a-source-file) before
this request and [draft recovery](RUNE_MODULES.md#settling-a-file-save-after-put)
after the response.

1. **Scope and selector.**
   [`select`](../packages/server-rs/src/files/resolve.rs) verifies the workspace
   and checkout. `workspace_path` and
   [`fs_util`](../packages/server-rs/src/fs_util/mod.rs) confine the path lexically,
   rejecting `..` escapes, `.git`, null bytes and Windows reserved names.
   Supply the observed version through `If-Match` or `expectedVersion`.
   Both selectors together, repeated `If-Match` headers, a blank header
   or an empty body selector return 400
   ([`write.rs`](../packages/server-rs/src/files/tests/write.rs)).
2. **Links, fence and queues.**
   [`links.rs`](../packages/server-rs/src/fs_util/links.rs) resolves links
   (40-hop limit), refusing directory links (409) and targets inside the
   workspace's `.git` or reserved names.
   [`fence.rs`](../packages/server-rs/src/worktrees/fence.rs) fences logical and
   resolved paths against worktree deletion (409), then serializes in-process writes
   by resolved path and existing file handle.
3. **Verify and publish.**
   In `spawn_blocking`, [`save.rs`](../packages/server-rs/src/files/save.rs) opens
   parent `Dir` and target read-write without following links. Missing, non-file,
   oversized (>5 MiB) or mismatched targets return 409. The expected version
   is compared with the quoted SHA-256 of the current bytes. Single-link files stage and
   `sync_all` in a private sibling directory. The server rechecks workspace, links,
   handles, link count and SHA-256, then publishes via `rename` on Unix or
   `ReplaceFileW` with pinned ancestors
   ([`windows.rs`](../packages/server-rs/src/files/save/windows.rs)). Hard links
   and supported replacement errors use backed-up in-place writes. Success
   invalidates caches, emits `workspace.filesChanged` and returns 204 with `ETag`.

**Guarantees and limits.** In-process saves serialize across link aliases and
reject drift through final verification
([`save/tests.rs`](../packages/server-rs/src/files/save/tests.rs)). Queues and
fences are process-local. Checkout links may resolve outside the root. OS renames
and in-place writes omit atomic inode or hash checks; an outside edit after final
verification can race publication.

### Saving an OpenCode configuration file

[`PUT /api/config-files/{id}/content`](../packages/server-rs/src/settings/config_files.rs)
maps `opencode-global-config` to `opencode.json` and
`opencode-global-config-jsonc` to `opencode.jsonc` in the
[daemon's global directory](OPENCODE_SETUP_RECOVERY.md#finding-the-config-files-directory).

1. **Destination.** In the [directory change fixture](../packages/server-rs/src/opencode_settings/tests/config_and_panel.rs),
   the daemon switches to `new-global` during Save. `save_current` checks
   the directory again under `CONFIG_FILE_WRITES`. The request returns
   409, leaving the original intact and the new file absent.
2. **Version.** `read_current` reads up to 4 MiB. The version covers the
   resolved path, existence and raw bytes. If another editor creates an
   empty file where none existed, the supplied `expectedVersion` now
   differs and Save returns 409. Omitting it skips this comparison.
3. **Write.** `write_current` reopens an existing regular file in place
   or creates a missing file exclusively. The lock serializes Config Files
   saves in one server process. External edits can race the reopen.

Success returns 204 with the new version in `ETag`. In the partial write
test, only the first byte of `{}` reaches the writer. The server returns
500 with `config_file_partial_write`. Follow [draft recovery](SETTINGS_STATE_AND_DRAFTS.md#recovering-a-config-files-draft)
to see what the editor keeps.

### Git commit replacement path

Suppose the user selects **Replace** while `main` points to commit `A`.
CodeNomad builds replacement `C`, but another process advances `main` to `B`
before publication. Which commit survives?

1. The [client](../crates/codenomad-client/src/git_ops.rs) sends `A` in
   `POST /api/workspaces/{id}/worktrees/{slug}/git-commit-amend/{head}`
   and `refs/heads/main` in the JSON `reference` field alongside `message`.
   [`commit_inner`](../packages/server-rs/src/git/mod.rs) verifies the checkout,
   takes a [deletion permit](../packages/server-rs/src/worktrees/fence.rs)
   and rechecks the workspace and Git root.
2. [`scoped_commit::commit`](../packages/server-rs/src/git/scoped_commit.rs)
   checks the branch and old commit, then holds the checkout's
   [index lock](../packages/server-rs/src/git/index_lock.rs) while constructing
   `C` and attempting publication. Replace preserves the original author and
   parents, skips commit hooks and honors `commit.gpgSign`. It can reuse
   the same tree for a message-only replacement.
3. `publish` checks `symbolic-ref HEAD` again and asks Git to update the
   named branch with `git update-ref --no-deref -m "commit (amend)" refs/heads/main C A`.
   Git requires `main` to still point to `A`. With `B` there, the update
   fails and the server reports `409 git_head_changed` after verifying the drift.

The branch keeps `B` and the index stays intact. The object for `C` can
remain unreachable. The symbolic HEAD check and the branch update are
separate operations: if `HEAD` switches between them while `main` stays at
`A`, the update can still advance `main`. Compare the
[moved-ref and index-lock fixtures](../packages/server-rs/src/git/p95_tests/commit_and_amend.rs).

## Client And Events

`packages/server-rs/src/events/bridge/` connects to the shared OpenCode stream, orders work per session or location, verifies placement and emits `instance.event`. `events/upstream.rs` bounds and decodes native SSE frames. `events/mod.rs` multiplexes native and CodeNomad events at `/api/events` and receives `/api/client-connections/pong`. Reconnect revalidates sessions, pending requests through the loaded-only broker, and file/config state. Use native `session.execution.*` for execution state and `shell.*`, `filesystem.changed` and `config.updated` for their invalidations. CodeNomad also emits `workspace.filesChanged` for workspace file watches and `storage.configChanged` and `storage.stateChanged` for settings writes. See [consumed contracts](OPENCODE_COMPATIBILITY.md).

### Deferred transcript media

Start with the source of the bytes. A filename can appear on a transcript
row before CodeNomad has downloaded anything.

**User attachment.** The [client fixture](../crates/codenomad-client/src/prompt_tests.rs)
reads a history page with three references. Selecting `part-1.bin` fetches
only ordinal `1` through [`session-attachment`](../crates/codenomad-client/src/attachments.rs).
The [server](../packages/server-rs/src/sessions/history/attachment.rs) reads
the session, message, file index and digest
[natively](SESSION_HISTORY_NAVIGATION.md#native-history-reads).
It verifies the returned bytes and confirms the same reference is current before
serving `application/octet-stream`. The client bounds the download at 8 MiB.

**Tool image.** A staged Undo keeps the images of messages before its
boundary in sequence order available; those after it return 404 until the
boundary is removed. [`require_visible`](../packages/server-rs/src/sessions/media.rs)
checks that order with `outlinePreview`, a
[native history read](SESSION_HISTORY_NAVIGATION.md#native-history-reads), when a
boundary exists and the requested ID differs from it. A change of placement
during that lookup returns 409.

History windows and message-list reads opt in with `x-codenomad-media: deferred` (`crates/codenomad-client/src/backend/window.rs`). `packages/server-rs/src/opencode_proxy/defer_media.rs` and `sessions/media.rs` project eligible tool-image data URIs over 32 Ki UTF-16 units into `/api/workspaces/<id>/session-media/<session>/<message>/<part>/<index>/<sha256>` references only when their encoded identities and positions fit the canonical reference. Other reads and live events retain the original tool image source. The media route pins the workspace occurrence and daemon connection across physical placement and undo-boundary checks. It caps the message envelope at 16 MiB and the encoded URI at 8 Mi UTF-16 units, serves signature-verified passive raster with immutable, sandboxed headers, and bounds preparation and writing separately at 30 and 60 seconds.

### Saved-profile backend relay

`packages/server-rs/src/previews/backend/` owns the authenticated profile, exact server identity, saved origin and TLS policy, and checks request principals and transfer authority through dispatch and publication. Credentials stay in the private `remote-server-credentials.json` beside the config. Forget and destination changes revoke current generations and their credentials. Requests and streams retain the admitted principal; another principal's cancellation leaves the saved connection available. `/api/meta` reports separate profile use, management and secret-entry flags; keep paired browser exceptions within the reviewed relay admission routes.

A saved `ssh: { host }` uses `packages/server-rs/src/previews/ssh.rs` for an on-demand private loopback forward with the saved origin retained for HTTP and TLS identity. OpenSSH resolves the host and provides host-key and key/agent authentication. Destination changes, Forget and shutdown dispose of their owned forwards. The host reads `ui.settings.multiBackend` authoritatively for remote admission; missing defaults to enabled and invalid values are refused. See [saved-profile relay](REMOTE_RELAY.md#saved-profile-relay) and [opening ownership](PROJECTS.md#remote-opening-ownership).

### Checking a question or completion before notifying

A question or completion arrives while another conversation is selected. Start with
[`uses_workspace_attention`](../packages/rune-app/src/chat/events/workspace.rs)
and [`Ui::watches_backend`](../packages/rune-app/src/workspace/state/background_watches.rs)
to check whether that tab's own backend has a live catalogue watch (either the
launcher watch for the active server or a background server watch).

**With a catalogue watch on that backend**, the [stream](../crates/codenomad-client/src/stream/catalogue/tests.rs)
keeps `form-1` for `ses_other`. The [background queue](../packages/rune-app/src/shell/notifications/background.rs)
drains attention hints from both the launcher watch and any background server
watches and can check two events at once without switching tabs. For a question,
`Cue::verify` reads the [root session](../crates/codenomad-client/src/agent_api/types.rs)
and looks for that ID in its pending forms. A reply removes the matching
check, even during a read. Before delivery the queue checks via
`workspace_notification_for` that the target and connection still match.

**Without a catalogue watch on that backend**, follow the conversation's
[agent fixture](../packages/rune-app/src/agent/tests/notifications.rs).
Two snapshots containing `question` produce one notice after a single
request event. The `finished` event triggers a refresh. Even with
`running = false`, the notice count stays at one until
[`Job::VerifyIdle`](../packages/rune-app/src/agent/worker.rs) succeeds.
The [agent](../packages/rune-app/src/agent/poll.rs) must still be online
and idle, with the [same execution ID](../packages/rune-app/src/shell/notifications/attention.rs).

Both paths use [`session_inactive_at_within`](../crates/codenomad-client/src/agent_api/control.rs)
for completion. The relay can omit a session whose location it cannot
verify. If `session/active?directory=…` omits the ID, the client reads
the session again and requires the same root directory and `time.busy <= time.idle`.

The background check shares [15 seconds](../crates/codenomad-client/src/agent_api/mod.rs)
across its reads. In the [timeout fixture](../crates/codenomad-client/src/agent_api/tests/control_tests.rs),
the session takes 500 ms and the form takes 700 ms. A 900 ms budget
expires during the form read; 2,000 ms returns the title `Notify`.
If verification succeeds but the alert is missing, check
[notification routing](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#when-a-notification-waits-for-settings)
and [whether another tab already claimed the event](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#why-do-two-tabs-produce-one-system-notification).

### Following a notification back to its conversation

The [two-server fixture](../packages/rune-app/src/shell/notifications/tests.rs)
opens a local tab and a saved server tab with the same session ID. Reading
the remote conversation leaves the local notice unread. Compare three
decisions when investigating a notification:

1. **Delivery.** For a saved server, [`delivery`](../packages/rune-app/src/shell/notifications.rs)
   uses the host's notification settings and keeps the remote target for
   activation. [`notification_relay_name`](../packages/rune-app/src/workspace/state/notification.rs)
   checks the current destination. Renaming `Studio` to `Render farm`
   changes the label. Changing its URL suppresses the stale notice.
2. **Read state.** With the conversation in view,
   [`read_session`](../packages/rune-app/src/shell/notifications/in_app.rs)
   compares the [session and server identities](../packages/rune-app/src/settings/delivery.rs).
   When both server IDs are absent it compares backend URLs. A web preview
   covering the conversation or a pending selection defers acknowledgement.
   Closing the remote tab removes its relayed history and leaves the local
   notice in place.
3. **Desktop click.** The [activation fixture](../packages/rune-app/src/workspace/state/tests/tabs/notifications_and_panels.rs)
   clicks a notice for `session-first` while `session-second` is selected
   and the launcher is busy. `check_notification` verifies the workspace and session.
   If switching has to wait, the client checks again before returning to
   the first tab. Replaying the same click has no effect. Closing the
   active tab supersedes the pending navigation ticket.

### Server metadata contract

`GET /api/meta` exposes `apiContract` (currently **1**), named `capabilities`, listener information and an optional `serverId` (`packages/server-rs/src/meta.rs`). `settings/{mod,document}.rs` uses an existing valid `server.serverId` as-is and rejects an invalid stored value. Only a missing `server.serverId` uses the exclusive `<config-target>.server-id` claim to elect a UUID for the actual config target, including symlink aliases. A concurrent reader gives the claim one second to complete; a complete claim survives a failed YAML write. Identity failures leave the field absent and prevent identity-dependent remote use.

To repair an invalid stored identity or claim, stop every `codenomad-rs` backend using the config. Restore the known UUID in `server.serverId`, preserving the other settings. Remove an incomplete claim to let the backend generate a new UUID only after confirming that this config never advertised a stable identity.

Bump `apiContract` when an existing client-consumed wire contract breaks. Additive capability names and optional fields preserve the integer. Read the capability catalogue in `meta.rs` alongside `crates/codenomad-client/src/{catalog,http/attestation}.rs` and the Rune feature consumers. Missing `capabilities` is an empty list; clients ignore unknown names. A missing capability suppresses its optional surface or uses the applicable fallback; declaration still requires route-specific authorization and runtime admission.

| Capability families | Rune surface |
|---|---|
| `linked-worktrees`, `force-worktree-delete`, `workspace-clone`, `temporary-workspaces` | Worktree and launcher actions |
| `missions`, `conversation-permissions`, `session-goals`, `background-shells`, `provider-usage` | Mission and Status panels |
| `plugin-controls`, `integrations`, `websearch-settings`, `image-settings`, `service-usage` | Plugin management, integrations, Providers and Stats |
| `history-search`, `history-prefetch` | History search and parallel cold-session prefetch |
| `saved-profile-open`, `settings-atomic-patches` | Saved server handoff and atomic settings updates |
| `device-tabs` | The UI state API maps `deviceTabs.mobile` to the authenticated pairing. Paired clients keep pending history in memory until the host advertises this capability. |
| `device-tab-windows` | Paired mobile browser documents publish separate open-tab snapshots. The server combines the latest snapshots for each pairing and deduplicates entries by destination. |
| `speech`, `previews`, `sidecars`, `remote-control`, `opencode-admin`, `config-files` | Voice, previews, SideCars, Remote Access, OpenCode and Config Files |
| `direct-attachments` | [Files in a Direct reply](DIRECT_CHANNEL.md#files-in-a-reply) |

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
