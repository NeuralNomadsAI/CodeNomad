# CodeNomad Architecture

## Overview

CodeNomad consists of the native Rune client (`packages/rune-app` → desktop `codenomad-rune`, WebAssembly browser bundle, and Android APK) and the Rust backend server (`packages/server-rs` → `codenomad-rs`), backed by shared Rust workspace crates under `crates/`. Clients talk to `codenomad-rs`, which connects to one externally owned OpenCode V2 background service.

```text
Desktop / WebAssembly / Android client (codenomad-rune)
    |
    +--> codenomad-rs (/api/*, /api/events, /workspaces/:id/instance/api/*)
            |
            +--> one shared OpenCode V2 service
```

| Crate / Package | Role |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | Native desktop (`codenomad-rune`), `wasm32-unknown-unknown` web, and Android (`--example android --features android`) client |
| `packages/server-rs` (`codenomad-rs`) | Axum/Tokio/rustls backend server: workspaces, allowlisted OpenCode proxy and installer, Git/worktrees, files, history search, Missions, auth/TLS, OpenTunnel Remote Control, speech, previews, SideCars |
| `crates/codenomad-client` | Shared asynchronous HTTP/SSE/WebSocket client for native and WebAssembly targets |
| `crates/rune-theme-codenomad` | Design tokens, palettes, shared UI controls, Markdown/code/diff/Mermaid renderers, ten-locale catalogues |
| `crates/codenomad-desktop-webview` | Native embedded child webviews (Windows WebView2, macOS WKWebView, Linux WebKitGTK 4.1, Android WebView); `crates/codenomad-windows-webview` re-exports the Windows integration |
| `crates/codenomad-panel-script` | Sandboxed JavaScript/TypeScript right-panel extension runtime (`rune-psychoscript`, native builds) |
| `crates/codenomad-desktop-updater` | Signed desktop and Android updater (`latest-rune.json` + `latest-rune.json.sig`, minisign Ed25519 + SHA-256) |
| `crates/codenomad-host-process` | Confined child-process supervision, Windows Job Objects, wake locks, second-launch coordination, `codenomad-fixture-job` |
| `crates/codenomad-windows-notifications` & `crates/codenomad-windows-install` | Profile-scoped Windows WinRT notifications and per-user install/uninstall registration |
| `crates/codenomad-rune-setup` | Windows per-user self-extracting installer (`codenomad-rune-setup.exe`) |
| `crates/rune-style-policy` | AST style-policy checker rejecting style literals outside `crates/rune-theme-codenomad` |
| `packages/server` | TypeScript reference server: sources of the bundled OpenCode plugins and the contract `codenomad-rs` matches |

CodeNomad's bundled native OpenCode plugins (`session-pruning`, see [SESSION_PRUNING_RPC.md](SESSION_PRUNING_RPC.md); `missions`, see [MISSIONS.md](MISSIONS.md); `memory`, see [AGENT_MEMORY.md](AGENT_MEMORY.md); and `automation`, see [BROWSER_AUTOMATION.md](BROWSER_AUTOMATION.md)) are provisioned by `codenomad-rs` on daemon connection (`packages/server-rs/src/extensions/provision.rs`, with `automation` selected by default only when running under a desktop native parent via `CODENOMAD_NATIVE_PARENT=1`) and load through native V2 discovery.

## Shared Service And Locations

`packages/server-rs/src/opencode/` (`mod.rs`, `daemon.rs`, `admission.rs`, `launch.rs`, `update.rs`, `install/`, `proxy/`, `allowlist.txt`) runs the selected host or WSL CLI's official `service status`, `service start`, and `service get password` lifecycle, validates the authenticated loopback endpoint (`MINIMUM_VERSION = "2.4.2"`, `RECOMMENDED_VERSION = "2.4.5"`, with `/openapi.json` contract inspection for other versions), and pins that identity while active. It connects to one externally owned global daemon and leaves it running on backend shutdown. An acquisition more than 30 seconds after the last check repeats discovery: a different discovered daemon (URL, PID, version, or credentials) replaces the connection, while a discovery that fails or finds no service keeps it until the next interval. Failed location validation, proxy transport or authentication failures, and upstream event-stream EOF/errors retire the connection. `packages/server-rs/src/opencode/install/` installs and updates OpenCode directly without Node.js or npm.

OpenCode owns the daemon's standard state and database. When `codenomad-rs` starts a missing daemon (`packages/server-rs/src/opencode/launch.rs`), it merges allowed `server.environmentVariables` from `config.yaml` and preserves backend `NODE_EXTRA_CA_CERTS`; a running daemon keeps its startup environment. On conversation prompt, command, and shell sends (`packages/server-rs/src/opencode/session_environment.rs`), `codenomad-rs` applies allowed variables from the YAML `server.environmentVariables` map. `OPENCODE_DB` and `XDG_STATE_HOME` never reach the daemon or session environments. WSL support requires Windows localhost forwarding and executes the Linux CLI lifecycle inside the selected distribution without cross-namespace PID operations.

`packages/server-rs/src/workspaces.rs` treats selected folders as native OpenCode locations:

1. Validate the directory with OpenCode's location API.
2. Store the returned `LocationRef` and publish the logical workspace.
3. Reuse the shared service for every additional directory.
4. Closing a project tab deletes that occurrence's logical workspace record (`DELETE /api/workspaces/:id`; see [PROJECTS.md](PROJECTS.md)).

## Native Profiles, Windows, And Client State

On desktop, `codenomad-rune` resolves its active data profile through `packages/rune-app/src/platform/data_profiles/selection.rs` (`choices.json`, [DESKTOP_DATA_PROFILES.md](DESKTOP_DATA_PROFILES.md)) and coordinates second launches through `packages/rune-app/src/platform/launch.rs` and `codenomad-host-process::LaunchCoordinator`. Each profile runs one managed `codenomad-rs` backend and tracks window IDs, the active window ID, and restore metadata in profile-scoped `windows-v1.json` (`platform/storage/native/windows.rs`), while workspace snapshots and window frame/zoom live in separate per-window state (`platform/window_restore.rs`). A second launch opens another window by default (and `--new-window` always opens one); `focusExistingWindowOnSecondLaunch` in Advanced settings focuses the existing window instead. On first desktop launch with startup restoration enabled, `codenomad-rune` imports existing Tauri window state for the same profile and configuration (`workspace/persistence.rs`); clearing startup state blocks future imports.

Embedded session web previews and SideCars run in native child webviews via `crates/codenomad-desktop-webview` (`packages/rune-app/src/preview/` — WebView2 on Windows, WKWebView on macOS, WebKitGTK 4.1 on Linux, WebView on Android) and sandboxed iframes in the WebAssembly browser client. In native desktop and Android builds, right-panel extensions run as sandboxed JavaScript/TypeScript (PsychoScript) scripts via `crates/codenomad-panel-script` (`packages/rune-app/src/panel_scripts/`). Desktop and Android updates verify signed `latest-rune.json` / `latest-rune.json.sig` manifests via `crates/codenomad-desktop-updater` ([TAURI_UPDATER.md](TAURI_UPDATER.md#rune)).

Projects on saved profiles follow the [remote preview transport contract](BROWSER_AUTOMATION.md#remote-preview-content-transport).

Plain-browser and remote-view previews use unguessable capabilities for HTTP and WebSocket proxy traffic. Preview proxies never forward request cookies and strip the target's `Set-Cookie`. Path-proxied preview responses (`/previews/<token>/…` and the Referer asset fallback, every content type) carry `Content-Security-Policy: sandbox` with the iframe's flags (`previews/sandbox.ts`, shared with the UI) and `Referrer-Policy: same-origin`, so a preview document stays opaque even when opened outside its iframe and its capability path stays out of Referer headers to other sites. The per-token `preview.localhost` host has its own origin and receives neither override. The proxy rewrites root-relative URLs in HTML attributes, CSS `url()` and JavaScript imports, and the runtime bridge rewrites fetch, XHR, WebSocket, EventSource, history, untargeted link-click and form-submission URLs, and gives opaque documents whose storage access throws one stable in-memory `localStorage`/`sessionStorage`/`document.cookie` object each for the current page load, detected by reading alone so working storage (the per-token host opened on its own) stays native. Other root-relative requests (a CSS `@import` string, for example) reach the static UI or dev-proxy handlers, which proxy them to the preview named by their Referer when the request has a CodeNomad session, as every direct-listener request has with authentication disabled; stylesheet subresources send the stylesheet's URL as Referer even from an opaque document. Remote Control refuses this fallback while previews are off. Browser preview iframes are opaque-origin sandboxes without `allow-same-origin`; preview element comments use a source-checked message bridge instead of parent DOM access. SideCar iframes add `allow-same-origin` by design: a SideCar is a trusted extension of CodeNomad, and its scripts run with the application's origin and access. `/sidecars/*` authenticates with the `SameSite=Lax` session cookie and rejects `Origin: null`, which an opaque frame cannot satisfy.

## API Boundaries

CodeNomad control routes under `/api/*` include:

- `/api/workspaces` and `/api/workspaces/:id/worktrees/*`
- `/api/workspaces/:id/worktrees/:slug/git-status|git-diff|git-stage|git-unstage|git-commit`
- `/api/events` and `/api/client-connections/pong`
- `/api/storage`, `/api/settings`, `/api/filesystem`, `/api/speech`
- `/api/opencode-plugin/automation`, authenticated by a per-process loopback token and restricted to CodeNomad-owned locations
- `/api/remote-control/*`, managed from the host only; `POST /api/remote-control/pair` and `/remote-pair` answer only through Remote Control and verified direct HTTPS origins ([REMOTE_CONTROL.md](REMOTE_CONTROL.md#direct-https-devices))

Authentication and Remote Control admission judge `routedPath()` (`server/routed-path.ts`), the path Fastify's router matches (`/%61pi/x` routes as `/api/x`), and refuse targets it would reinterpret. Never base an access decision on the raw request target.

Native OpenCode requests use `/workspaces/:id/instance/api/*`. The Fastify proxy exposes an explicit method/path allowlist, adds shared-service authorization, validates prompt files, defaults safe requests to the workspace location, and rejects locations/directories outside the selected workspace or its worktrees. Session routes also verify `session.location.directory`. Never trust a browser-supplied worktree path: resolve ownership server-side. Upstream additions are exposed only after an explicit proxy review.

The conversation permission mode route (`/api/workspaces/:id/sessions/:sessionId/permission-mode`) owns the Supervised block of native session rules. OpenCode evaluates the same session rules for CodeNomad and its terminal UI; configuration is read-only to this route. Native `session.permissions` triggers a fresh mode read. See [Native interruption UX](NATIVE_INTERRUPTION_UX.md#conversation-permissions).

## Client And Events

The server holds one `client.event.subscribe()` stream. `InstanceEventBridge` maps native location events to CodeNomad `instance.event` records, and `/api/events` multiplexes them with workspace events for the browser; heartbeats use `POST /api/client-connections/pong`. The stream is volatile and has no replay guarantee: reconnect must reconcile sessions and pending requests and reread authoritative file/config state. Pending recovery uses the loaded-only broker, never worktree-wide ordinary lists; see [compatibility](OPENCODE_COMPATIBILITY.md), whose Agent conventions also specify relay ordering and ownership fences.

Native events include session lifecycle/output events (`session.created`, `session.renamed`, `session.moved`, `session.execution.*`, `session.retry.scheduled`, `session.step.*`, `session.compaction.*`, `session.text.*`, `session.reasoning.*`, `session.tool.*`), shell lifecycle via `shell.created`, `shell.exited`, `shell.deleted`, file invalidation via `filesystem.changed`, and configuration invalidation via `config.updated`. Each busy period settles with exactly one `session.execution.succeeded`/`failed`/`interrupted`; derive session activity from these events, never from the declared but unpublished `session.status`/`session.idle`.

### Deferred transcript media

History windows and message-list reads that send `x-codenomad-media: deferred` (Rune's `crates/codenomad-client/src/backend.rs` does) carry large tool images by reference: the server replaces each tool image data URI over 32 KiB with a `/api/workspaces/<id>/session-media/<session>/<message>/<part>/<index>/<sha256>` path. A reference is emitted only when the server's canonical parser admits its encoded identities, positions and complete path; refused or unencodable references keep the original URI. The media route serves the bytes of the owned session's native message, pinned by the digest and refused at or after an undo boundary, as an immutable sandboxed image. Reads pin the published workspace occurrence and service connection across session, message and physical ownership revalidation. In `codenomad-rs`, preparing the response has a 30-second budget and writing its body a separate 60-second limit; the TypeScript server bounds preparation to 30 seconds and abandons it when the client closes first; the decompressed native response envelope is bounded to 16 MiB before parsing, and embedded URIs to 8 MiB before decoding. Responses contain only signature-verified passive raster bytes. Single-message reads, live events, user attachments and requests without the opt-in stay whole.

### Saved-profile backend relay

The common server `onRequest` hook captures session/device principals for every reviewed remote UI operation before body parsing. `codenomad-servers/relay-principal.ts` supplies that original signal to relay, browse, connect, probe, memory and profile-administration adapters; the common publication hook and per-operation checks fence dispatch and results. Queue waits retain their signal and shared authentication uses independent borrowers. Memory repository waits and decisions retain each principal through the durable journal checkpoint. Session observers retain idle/absolute deadlines; device socket lifetime and read-only validity checks retain channel ownership. Releasing one principal leaves other principals and the host-owned saved connection live. The complete [operation contract](REMOTE_CONTROL.md#remote-ui-operation-lifetime) defines each surface, including closed WebSocket control routes and metadata-only request logging.

Saved profiles may include `ssh: { host }`. Their `baseUrl` is resolved from that OpenSSH host, while `codenomad-servers/ssh.ts` owns one on-demand local forward per profile authority. The explicit transport dials its private loopback port and retains the saved origin for HTTP and TLS identity. Credentials and revocation bind the SSH destination, origin and TLS policy together. All backend listeners share the forward lifetime; a child exit drops the dial endpoint while retaining credentials for the next explicit request. Removal, retargeting, Forget and final backend shutdown close the owned child. OpenSSH supplies host-key verification, configuration, keys and agent authentication with prompting disabled.

The host-owned `config.ui.settings.multiBackend` flag defaults to true when omitted and requires boolean `true` when set. Its configuration has no visible control. Remote browser admission reads this flag authoritatively from YAML through `SettingsService.multiBackendEnabled()` and refuses unreadable or invalid documents.

The [saved-profile relay contract](REMOTE_CONTROL.md#saved-profile-relay) owns forwarding, authentication, TLS and connection lifetime.

Remote previews use the [preview transport contract](BROWSER_AUTOMATION.md#remote-preview-content-transport).

`index.ts` owns one `RemoteServerBrowseManager`, its settings-change subscription and shutdown across HTTP, HTTPS and the private bridge listener. Standalone listener managers sharing the backend's `SettingsService` retain the same connection state: credentials, clients, pending connections, queues and profile authorities. Closing one owner releases its lease; the last owner closes the shared connections. Forget revokes the shared authority immediately, across every listener.

Project opening and cleanup retain their original backend and exact receipt; see [remote opening ownership](PROJECTS.md#remote-opening-ownership).

| Boundary | Admission and revocable authority |
|---|---|
| UI relay and browse/connect/forget | `createBackendUiAccess`: local callers retain `guardLocalBackendCaller` provenance; the strict host flag admits paired ingress, verified direct HTTPS and declared LAN HTTP UI sessions on reviewed methods/paths. Sensitive LAN reads require Origin/Referer; new passwords/pairing links require local, Remote Control or verified HTTPS. Meta announces use/manage/secret-entry capabilities. Explicit server-device traffic keeps its closed catalog. See [admission](REMOTE_CONTROL.md#saved-profile-relay). |
| Saved remote client | Backend-shared authority captured at admission; exact saved origin and confirmed TLS policy; credentials in `remote-server-credentials.json` beside the config with mode 0600. Each client owns an AbortController; request cancellation composes with it through uploads and streamed response bodies. |
| Profile changes and removal | Synchronous `storage.stateChanged` reconciliation revokes the generation, closes changed/removed clients and pending connections, deletes credentials, and fences queued dispatch and pending authentication before persistence. Forget revokes every listener; backend shutdown closes their shared owner. |
| Remote device | The remote gate authenticates the private device credential on each request, admits the reviewed method/path catalog, marks device scope on both listeners, and retains sockets on both for revocation, eviction and shutdown. Stop and tunnel failure close only ingress sockets. Browser pairing judges ingress-socket membership or a verified direct HTTPS origin; browser Origin admission retains its own policy. |
| Response publication | Selected safe response headers, private-cookie removal, `no-store`, sandbox CSP and `nosniff`; decoded transfer lengths follow decoded bytes. Local caller disconnect closes the upstream transfer. |

### Server metadata contract

`GET /api/meta` adds the public `serverId` UUID, `apiContract` integer and `capabilities: string[]` to the shared `ServerMeta` response. `SettingsService.getServerId()` reads `server.serverId` authoritatively from the selected config YAML. When absent, it creates `<config-target>.server-id` exclusively with `openSync(..., "wx", 0o600)`, writes a UUID, then rereads the config and persists the winning UUID. Concurrent initializers read the same immutable claim; config symlink aliases share the final target's claim. Readers retry an incomplete UUID for at most one second while its creator finishes writing. Each distinct fresh config receives its own UUID; copying a config preserves its identity.

A complete claim survives a crash or failed YAML write and supplies the same UUID on retry. An incomplete or invalid claim remains untouched and requires explicit operator repair: stop all servers using this config and restore the known UUID, or explicitly remove an incomplete claim only after confirming that no stable identity was advertised. Identity initialization preserves other owners and server settings. Unreadable, read-only or malformed config, invalid stored UUIDs/claims, conflicts and persistence errors log a warning; startup continues with `serverId` omitted from metadata and remote registry admission refused. An existing valid YAML identity is authoritative and supports read-only startup without a write.

`packages/server-rs/src/meta.rs` (matching `packages/server/src/meta-contract.ts`) defines the CodeNomad contract, currently **1**. Increment it whenever an existing client-consumed CodeNomad wire contract breaks; additive optional fields and capabilities preserve the integer. Review server and client consumers together. OpenCode compatibility follows the consumed native API/capability contracts described in [OPENCODE_COMPATIBILITY.md](OPENCODE_COMPATIBILITY.md).

`capabilities` names the CodeNomad route families a server serves (`packages/server-rs/src/meta.rs` and `CODENOMAD_CAPABILITIES`). Each route retains its own authorization, ownership and runtime availability checks. Clients ignore unknown names and hide, without any request or error notice, the features of a family their backend leaves undeclared:

| Family | Routes | Hidden when undeclared |
|---|---|---|
| `workspaces`, `workspace-files`, `workspace-git`, `events` | workspace inventory and lifecycle, files, Git, `/api/events` | (always required) |
| `linked-worktrees`, `force-worktree-delete` | `/worktrees*`, session move; `DELETE …/worktrees/:slug?force=true` | worktree selector; its force-delete box |
| `workspace-clone`, `temporary-workspaces` | `/api/workspaces/clone`; `/api/workspaces/temporary*`, `keep`, `discard` | Clone and temporary-instance actions and command |
| `missions` | `/missions*`, `/api/missions/*` | Missions tab and Settings section |
| `conversation-permissions`, `session-goals`, `background-shells`, `provider-usage` | session `permission-mode`, session `goal`, `background-shells`, `/api/usage/*` | their Status sections, permission mode reads and goal line |
| `plugin-controls`, `integrations` | `plugin-controls`, `plugin-sources`; `integrations*`, `provider-accounts` | Status Plugins section; automatic account selection |
| `websearch-settings`, `image-settings` | the matching workspace settings routes | Providers Web search and Images groups |
| `history-search`, `history-prefetch` | `session-history/query`, `ranked`; stamped parallel placement/window prefetch | session search button, menu item and hotkey; parallel cold-session history prefetch |
| `service-usage` | `service-usage*` | Settings Stats |
| `saved-profile-open`, `settings-atomic-patches` | saved-server Open handoff; atomic server-side preference/secret merge patches | Preferences Servers Open handoff; atomic merge-patch mode (falls back to client-materialized patch) |
| `speech`, `previews`, `sidecars`, `remote-control`, `opencode-admin`, `config-files` | `/api/speech/*`; `/api/previews`; `/api/sidecars`; Remote Control status/start/stop/previews; `/api/opencode/*` and binary validation; `/api/config-files` | voice controls and Speech; web preview; SideCars; Remote Access section and title-bar action; OpenCode section, home shortcut, update checks, setup dialog, logs command and hotkey, launch-error Advanced action; Config Files |

When metadata omits `capabilities`, `codenomad-client` (used by `codenomad-rune`) treats the list as empty and requires each capability to be declared (`crates/codenomad-client/src/catalog.rs`, `http/attestation.rs`).

Feature contracts: [Files and Git](FILES_PANEL.md#backend-boundaries), [Missions](MISSIONS.md), [Plugins](PLUGIN_CONTROLS.md), [Integrations](OPENCODE_INTEGRATIONS.md), [Panel Extensions](PANEL_EXTENSIONS.md), [Provider Accounts](PROVIDER_ACCOUNTS.md), [Settings](SETTINGS.md) and [Previews](BROWSER_AUTOMATION.md#agent-conventions).

## Feature Ownership

| Feature | Owner |
|---|---|
| Sessions, messages, permission/question APIs | OpenCode V2 |
| Shell mode | `client.session.shell` |
| Conversation instructions | `client.session.instructions.entry` |
| Background Shell management | Native `experimental.job.list` running shell IDs joined to the selected Location's `shell.list` through the owned background-shells route; output/removal through the ownership-checking `shell.*` proxy. Tool-shell authority comes from its originating session. Status panel uses one row per command. |
| Interactive PTY management | Separate OpenCode V2 `pty.*` API |
| Workspace lifecycle and directory authorization | CodeNomad |
| Git status/diff/stage/unstage/commit | CodeNomad server |
| Permission evaluation and settlement; session rule block ownership | OpenCode; CodeNomad server |
| Browser SSE multiplexing | CodeNomad server |
| Desktop inspection, CDP feedback and browser previews | CodeNomad desktop host/browser controllers and the bundled automation plugin |
| Remote Control transport, pairing and admission | OpenTunnel SDK route plus `packages/server/src/remote-control/` ([REMOTE_CONTROL.md](REMOTE_CONTROL.md)) |

The Status panel refreshes background Shells on Shell events/reconnect and allows removal. The proxy verifies Shell `cwd` ownership before ID-scoped operations and preserves native output cursor pagination.

## Persistence

CodeNomad configuration resolves through `packages/server/src/config/location.ts`: `config.yaml`, `state.yaml`, `remote-control-devices.json`, and `instances/` under `~/.config/codenomad/`. `config.json` is read only as migration input.

The backend logger (`packages/server/src/logger.ts`) prints to stdout, where info lines are limited to the lifecycle components and desktop hosts read the shutdown handshake. With the stdout destination it also appends every emitted line, timestamped, to `logs/server.log` in that folder (`log-file.ts`): written synchronously before stdout, moved to `server.previous.log` at 5 MiB, and abandoned silently when the file cannot be written. An explicit `--log-destination` file receives the raw JSON lines instead of both.

Before its listeners start, the TypeScript server resolves its hosted remote interface. With auto-update on and no explicit interface override, it downloads a compatible manifest's newer bundle, or one when no usable local bundle exists. It checks the manifest's minimum server version before downloading: an older server keeps its cached or bundled interface and exposes the server-upgrade status (`ui/remote-ui.ts`, covered by `ui/__tests__/remote-ui.test.ts`). The download is bounded to 30 seconds in total, and the install reports progress for every downloaded, hashed or extracted chunk and for every archive entry: 30 seconds without progress abandon it (`installIdleTimeoutMs`), remove the partial bundle and keep the cached or bundled interface with a warning. Each entry is read in full and a deflated entry inflates in one step bounded by the size the archive declares; a mismatched size rejects the install. `shutdown.ts` `guardIncompleteStartup` covers the rest of startup: a drained event loop before `main` completes logs the interrupted phase and exits with status 1, where a clean stop exits with status 0.

Backend shutdown closes SSE and upgraded sockets in Fastify's `preClose` hook and drains accepted local HTTP handlers before releasing workspace and native-parent authority. Completing responses close their keep-alive connection, including streams whose headers preceded shutdown, through a shutdown-only response-finish idle sweep. Permission recovery reads are cancelled and queued receipt writes settle before workspace cleanup. Plugin leases and workspace cleanup run concurrently, and the success handshake follows resource cleanup. Native-parent responses remain readable through this drain. Mission mutations persist through their native RPC handlers in the shared OpenCode service.

## Implementation Map

Server entrypoints are `packages/server/src/index.ts` and `server/http-server.ts`; shared-service authority lives in `workspaces/opencode-service.ts` and `workspaces/manager.ts`, event routing in `workspaces/instance-events.ts`, and bundled automation provisioning in `opencode/automation-plugin.ts`. Rune reaches CodeNomad and native routes through `crates/codenomad-client`. Current integration conventions are in [AGENTS.md](../AGENTS.md) and the area documents it indexes.

## Agent conventions

- SideCar proxy cookies use `sidecars/proxy-cookies.ts`: authenticate locally first, then remove the actual auth cookie, the `codenomad_session` desktop namespace and paired-device cookie upstream; filter the same names from HTTP and WebSocket response cookies, preserving service cookies. Handshakes go through Node's bounded HTTP parser in `server/proxy-websocket.ts`, including non-101 responses and coalesced binary data. Same-origin SideCar scripts keep full application access: SideCars are trusted extensions by design.
- SideCar content and WebSockets use the host's `server.sidecarsOverDirectHttps` opt-in for authenticated requests from a verified direct HTTPS origin (`server/sidecar-direct-https.ts`, rule in `remote-control/direct-https.ts`). Keep browser backend exceptions in `isBackendUiRoute()` and their authenticated-UI guard; never widen the shared host-only prefixes or the verified HTTPS origin rule ([REMOTE_CONTROL.md](REMOTE_CONTROL.md#admission)).
