# Browser Automation

CodeNomad serves OpenCode's native browser tools (`tools.browser.*` and the built-in `browser` skill from `opencode.browser`, OpenCode 2.4+) through the session's desktop web previews, including while its conversation is in the background.

## Browser session instructions

The bundled automation plugin (`packages/opencode-plugins/src/opencode/automation/desktop-plugin.ts`) seeds the named `codenomad.browser` instruction entry on session creation. The session context hook honors the latest native update or removal over the initial prefix, including in the instructions passed to Claude Code. It supplies the current built-in guide for an unset entry and updates an exact older built-in value. The guide follows backend presence independently of whether a preview is open.

`tabs.list({})` returns an empty inventory until the session has a preview. `tabs.open({url})` can create its preview without selecting its project or conversation. The same renderer appears when the owning tab shows that conversation.

## Integration and shared bridge

Browser previews are an ordinary desktop feature and must work in user projects outside the CodeNomad source checkout.

- Rune holds selected sessions, sessions with a live preview guest or a preview being created, and sessions observed working in connected project tabs (`packages/rune-app/src/preview/native_browser_hold.rs`). Activity comes from the same project event and active-session inventory used by the session list. A background turn can acquire a hold before it has a preview. After selection moves away, a session without a live or pending preview or live work retains its hold for up to 60 seconds after its last page command. Within the backend's budget (`MAX_SESSIONS = 16`), a working session or preview takes precedence over a selected idle session across windows. A hold (`PUT/DELETE /api/native-browser/holds/:holdId`) renews every 15 seconds and expires after 45 seconds.
- A hold naming the Rune preview channel (`X-CodeNomad-Preview-Channel: 1`) is scoped to the caller's window and its exact backend binding; it admits local UI requests and paired servers via the local relay. A hold without it is served by the host's own window and admits local UI requests only (clients behind a loopback proxy are refused).
- `packages/server-rs/src/native_browser/` (`mod.rs`, `attachment.rs`, `tab.rs`, `channel.rs`) keeps one attachment per session across holding views, attaches through a verified owning workspace (`ownsLocation`), and rechecks ownership before every command in the preview queue. Probes name verified owners so only their project occurrences can serve the session. Internal `rpc.experimental.browser.control` events are consumed on the server bus and omitted from UI SSE streams (`/api/events`). Cancellation and the end of an attachment abort its commands; a native request already sent is not recalled.
- The server exposes one owned tab whose generation advances with the document witness. Probes and hold renewals report preview ownership separately from page availability. When multiple windows own a preview, the server prefers an available page, then an active preview, then the last window used by a browser command. Opening a URL uses the chosen owner even when all previews are off-site. Inventory publications and commands are serialized per session (`PROBE = 5 s`, `COMMAND = 55 s`). Different sessions can use different guests in a window concurrently. Unsupported options and operations name a supported alternative where available.
- One bundled V2 plugin, `codenomad.automation`, is provisioned through native OpenCode plugin discovery in the selected host/WSL daemon namespace. Its definitions follow backend presence and expose `inspect`, `act`, and `screenshot` for CodeNomad's own desktop UI.
- Provisioning follows the `config.get` discovery-root, sibling `.codenomad/<SHA-256 of discovery root>/` lease and WSL rules in `OPENCODE_COMPATIBILITY.md`.
- Developer inspection targets a local native window (including empty views). The invoking session identifies an owning backend and helps choose the first window; it need not be visible. `inspect({targets:true})` lists eligible windows and invocation-scoped session presence; `inspect({target})` selects an exact returned identifier. A plain inspection keeps its selected window. Actions retain the inspected window/run and document, independently of focus and project/conversation selection. Document changes require a fresh inspection; a lost window requires a new selection.
- `packages/server-rs/src/automation/` (`mod.rs`, `developer.rs`, `developer/pins.rs`, `developer/restart.rs`, `browser.rs`, `actions.rs`, `registry.rs`, `diagnostics.rs`) serves the `/api/opencode-plugin/automation` endpoint with the per-process 256-bit token for developer inspection, Mission dispatch (`browser-claim` with Mission `purpose`, `mission-input`), and memory bridge calls.

An active backend publishes an ephemeral registration with a per-process 256-bit token and removes it on graceful shutdown. All bridge discovery checks the filename's publishing PID before reading the file: PIDs outside 1–2³¹−1 and `ESRCH` establish absence; other process-probe errors retain liveness conservatively. Best-effort pruning removes recognized local registrations whose filename or parsed PID establishes absence. Windows PIDs belong to their host namespace, so WSL discovery uses endpoint evidence for Windows registrations and leaves their files in place. Missions' strict ownership and retry rules are in the [creation recovery contract](MISSIONS.md#mission-profile-selection-and-creation-recovery).

## Desktop instrumentation

Native instrumentation prepares the current Rune desktop process at startup in `packages/rune-app/src/platform/automation/` (`mod.rs`, `actions.rs`, `keys.rs`, `snapshot.rs`, `restart.rs`, `windows.rs`). Never launch or own another CodeNomad process, or start, stop or replace the shared OpenCode daemon through instrumentation. `.opencode/skills/codenomad-automation/SKILL.md` holds the inspect, edit, build, relaunch, reconnect and evidence workflow.

- Rune drives its own native windows directly through `AutomationCompositor` / `LiveChannel` (`rune_theme_codenomad::automation`) without opening a debugging port. It serves `developer.targets`, `developer.status`, `developer.execute`, `developer.restartScope`, and `developer.reconnect` through `packages/server-rs/src/automation/developer.rs`, cohabiting under `automation-bridges/`.
- Rune registers `main` and the Settings window (`settings`) when ready and removes each on close (`platform/automation/windows.rs`). Each row carries an exact target identifier, a title in the opening locale and `state: "open"`. Hiding or minimizing a window keeps the same incarnation; reopening after close issues a new one. On Wayland, a hidden Settings window whose native surface Rune has destroyed is unavailable until it is shown again. The native default is `main`, also the target for relaunch. Inspect an exact target before using its refs or taking a screenshot; an explicit target on the Rust bridge must match the inspection receipt for those operations.
- Rune services window automation on the window thread's app wake, including when the OS withholds redraws (`SNAPSHOT_WAIT_TIMEOUT = 600 ms`, `COVERED_DRAW_RETRY_BUDGET = 1500 ms`, `LIVE_ACTION_TIMEOUT = 2500 ms`, `SCREENSHOT_TIMEOUT = 10 s`). Inspection and gestures use the window's live layout; captures render that layout at the last nonzero size and scale. The driver leaves the target window's focus, visibility and stacking as they are. Pointer actions respect in-window overlays. Automated input uses in-window controls and refuses native popup menus, file dialogs and Settings actions that open a separate application.
- Runtime diagnostics retain the latest 32 entries in memory (512 characters per entry in `platform/automation/mod.rs`), exposed via `developer.status` and `codenomad.inspect`.
- `codenomad.act({ action: "restart" })` relaunches the inspected desktop scope (data profile via `RUNE_AUTOMATION_PROFILE`, original config source, and executable) through native graceful shutdown (`platform/automation/restart.rs`, `packages/server-rs/src/automation/developer/restart.rs`). The bridge verifies the current inspection pin and sends its `runId`, `nativeIdentity`, `windowId`, `windowInstance`, and fresh UUID v4 `restartId` to `developer.restartScope`. `developer.reconnect` checks a new registration for the one-shot restart handoff (`--codenomad-automation-relaunch` / `CODENOMAD_AUTOMATION_RELAUNCH`, `RECONNECT_RECEIPT_TTL = 190 s`) and issues a fresh inspection pin for the restored window's new incarnation. Transport uncertainty permits read-only reconnection; never resend the restart.
- The HTTP bridge uses IPv4 loopback only with its per-process random token. Initial discovery prefers a window visibly showing the invoking session, then a window with that session selected in an inactive tab, then a ready window. Actions, ref expansions, screenshots and restart require the exact receipt from a successful inspection in the invoking session (`packages/server-rs/src/automation/developer/pins.rs`).
- A WSL OpenCode plugin also discovers the Windows registration directory and reaches the Windows-only loopback listener through Windows interop under default WSL2 NAT, using `--noproxy "*"` to bypass inherited proxies.

## Page engine

- **Desktop window inspection (`packages/rune-app/src/platform/automation/snapshot.rs`, `actions.rs`, `keys.rs`)**: renders an indented accessibility outline with document-scoped refs (`e<n>-<document_id>`), sharing a 32,000-character default budget (`DEFAULT_SNAPSHOT_BUDGET`) across siblings and collapsing large subtrees with `(+N hidden)` / `(+N more)`. `ref` expands one subtree and `query` filters by name, value, description or exact role. Supported actions (`click`, `type`, `select`, `hover`, `drag`, `scroll`, `press`, `wait`, `screenshot`, `restart`) check hit testing, modal occlusion, writability and live ref presence before dispatch and never expose arbitrary script evaluation.
- **Session preview snapshots (`packages/rune-app/src/preview/native_browser_bridge.rs`, `native_browser_snapshot.rs`)**: read the owned native guest's accessibility tree (`TREE_BYTES = 8 MiB`, `MAX_NODES = 20_000`) with monotonic host-issued `e<n>` refs that never reuse numeric node IDs from a retired document. Each read rechecks the owning project and session, preview registration, document revision/token and deadline before returning the result. Closing, replacing or navigating the preview invalidates its previous refs and witness. Showing and hiding retain the current document.
- **File input uploads (Windows Rune / WebView2)**: `browser.files.upload` accepts the file input's snapshot ref and one to eight files, at most 5 MiB total. OpenCode resolves paths relative to its session directory, checks `read` and any required `external_directory` permission (also for resolved symlink targets), and reads regular files into the browser command's `files` payload. The Rust server checks the batch and sends the names and base64 bytes over the authenticated preview hold channel, including for a saved server. Rune validates the live file input and its multiplicity, stages the bytes under their original basenames in a per-operation temporary directory, and uses the closed `DOM.setFileInputFiles` adapter without opening a picker. The WebView retains up to 16 batches until it closes so Chromium can read files lazily. Other engines and `browser.files.drop` return `unsupported`.

### Guarded preview channel

Rune serves `browser.probe` and `browser.execute` on a request channel per hold (`packages/rune-app/src/preview/native_browser_hold.rs` → `native_browser_bridge.rs`; window inbox `CAPACITY = 32`, 55-second command deadline). A saved server's conversation polls it through the relay, and its document reports the site's addresses in place of the content capability (`Site` in `preview/bridge.rs`): probes, navigation results, snapshots, page results and diagnostics name the logical site, and another capability's content address is withheld. A proxied view that left its site (`Document::off_site`) reports no target and starts no page operation until it returns: a saved server's agent reads what its own server serves. `open` and `navigate` wait for the capability before the view loads. The native host owns the child WebView's visibility, URL policy, storage, history, emulation, navigation and screenshots; page operations use the exact owned preview registration and fail explicitly for stale or unsupported targets. Never grant guest pages application or native capabilities through this channel.

On Windows WebView2, `browser.evaluate({ tabID, script, ref? })` accepts an expression or a statement body with `return` and `await` in a direct session preview. Capability-backed previews refuse evaluation to keep their internal loading addresses private. With a snapshot `ref`, pass a function that receives the element. `frameID` is unsupported; omit it for the main frame or use a live element ref. The closed `PageOp::Evaluate` uses `Runtime.evaluate` in the main document and `DOM.resolveNode` / `Runtime.callFunctionOn` for an element, under the same preview lease and document checks as other page actions. It awaits promises and returns a JSON value: `undefined` becomes `null`, and unpaired UTF-16 surrogates in string values become U+FFFD. Evaluation grants no user gesture or access to the server's filesystem. Source is limited to 100,000 UTF-16 code units, JSON results to 100 KiB, and exception detail to 800 characters.

The host's remaining command duration sets the CDP main-page execution timeout and the renderer's timer for pending promises. The preview lease enforces the deadline and discards late replies; expiry may leave already-started page code running. WebKit hosts report evaluation as unsupported.

## Remote preview content transport

`packages/server-rs/src/previews/` (`mod.rs`, `remote.rs`, `backend.rs`, `backend/relay.rs`, `proxy.rs`, `rewrite.rs`, `ssh.rs`) owns the lazy, content-only IPv4 loopback listener and remote preview capabilities. Each remote preview receives a fresh `<capability>.preview.localhost`
origin on that listener's ephemeral port. Every HTTP path and WebSocket upgrade
on the listener resolves only through that capability's remote preview token.
Responses use a sandbox with `allow-same-origin` on that capability's exclusive
content origin and the remote path proxy's asset/runtime rewriting.
HTTP Origin carriers, CORS preflights and WebSocket upgrades bind to that exact
origin; opaque/null and foreign Origin carriers are refused before upstream
dispatch. `Cross-Origin-Resource-Policy: same-origin` protects no-CORS resources.
The sandbox's `frame-ancestors` admits the content origin and its issuing local
UI origin, captured during guarded creation. Request cookies and authorization, response
cookies and remote connection credentials stay outside content traffic, matching
the local path-preview policy.

The owning local UI creates a capability with
`POST /api/backends/:id/preview-capabilities` and `{ sessionId, url }`, carrying its
current `X-CodeNomad-Backend-Authority` header. The response is
`RemotePreviewCapability`: the remote preview plus `capability` and `contentUrl`.
Issuance retains the backend generation through remote creation and publication.
`DELETE /api/backends/:id/preview-capabilities/:capability` jointly revokes the
capability and its HTTP/WS transfers; deleting the collection detaches that
generation's previews across listeners. Both operations retain the original
authority header. Retargeting, removal, Forget, observed identity change and
backend shutdown also revoke transfers. Remote token deletion is best-effort
under that original generation.

`packages/rune-app/src/preview/` (`state.rs`, `view.rs`, `native.rs`, `web.rs`, `owners.rs`) uses the owning client's capability API for remote
projects. Same-application navigation reuses its capability; changing application
origins creates a replacement. The preview separates the loaded source from
the displayed application address and maps native history entries before storing
their logical URLs. Remote dismissal releases live authority while retaining
saved logical history. Tab detachment and attachment revocation fence pending
creation/restoration and release live capabilities. Internal content URLs remain
confined to embedded loading. Unmapped native commits admit only external HTTP(S)
site addresses as navigation requests.

A saved server's SideCars use the same transport. While a blank tab browses a saved server, the visible Browse card refreshes the list through the relay five seconds after each read, keeping its last complete list on failure (`packages/rune-app/src/launcher/remote_sidecars.rs`). Opening one binds its tab to that connection for the run (`Entry::remote_sidecar`; the tab saves as blank) and requests a capability for the server's own loopback address (`SideCarPreview::remote_target`, under `/sidecars/<id>/` in preserve mode). It shows in restricted mode without cookie seeding or a path prefix, the web client frames its exclusive capability origin like other capability content (an opaque path document stays without `allow-same-origin`), its content address never opens externally, and every path that drops the SideCar releases the capability. Never give a saved server's SideCar application-origin privileges.

Native remote previews pass a logical address with their registration and run in restricted mode (`active_restricted` in `packages/rune-app/src/preview/native.rs`). On desktop engines restricted mode keeps the ordinary preview browser policy for context menus, clipboard, link dragging, printing, page dialogs, status bar, link previews and developer tools (WKWebView's UI delegate implements neither page dialogs nor printing on any preview). A content address that reaches a context menu, the clipboard or a printout only loads from this machine while its capability lives. Restricted mode still refuses every permission request (WebView2 automatic download batches included) and lets scripts open new windows only from a user gesture; it locks the other features only for CodeNomad's offline documents (`ViewKind::OfflineHtml`). On desktop a link that opens a new window goes to the system browser unless it names a content address, and downloads follow the ordinary preview policy; Android keeps both suppressed. Agent snapshots, page operations and diagnostics stay available to the hold-scoped channel.

Service-worker script requests are refused on the isolated listener before
transport construction or upstream dispatch. `Service-Worker-Allowed` stays
outside the response allowlist. An expired content origin's network response
carries `Clear-Site-Data: "storage"` as best-effort cleanup; the control API
retains the trusted UI's storage. A worker-synthesized response can bypass
network headers, so registration prevention and fresh capability origins own
the authority boundary.

### Remote-client path capabilities

Remote clients (Remote Control devices, verified direct HTTPS, admitted LAN HTTP
and their PWAs) cannot resolve `preview.localhost`. With `multiBackend` enabled (the default), the
same creation route issues them a host path capability instead:
`contentUrl` is `/previews/<capability>/…` on the page's own origin, and the
remote token stays private. Creation uses the authenticated UI guard
and binds the capability to its issuing principal, its channel (ingress
socket or direct listener) and exact public `Host`. Logout, idle/absolute expiry,
password replacement, device revocation or expiry, Remote Control Stop for tunnel
devices, the host's **Web previews** switch for paired devices, server
remove/retarget/Forget and owner deletion revoke it and close its HTTP and WS
transfers. Admission and publication read current authority without extending
its lifetime. Explicit invalidation is synchronous; the device expiration and
availability check supplements it for idle transfers. Only the issuing principal
can delete it.

Content is cookie-free. `/previews/:token` routes and the preview upgrade handler
reuse the generation owner's pinned transport and the isolated listener's header
filtering (`packages/server-rs/src/previews/proxy.rs`, `rewrite.rs`). They accept only absent or `null` Origin,
the issuing channel and Host, and refuse service-worker script requests. Responses
carry `sandbox` without `allow-same-origin` plus `frame-ancestors 'self'`,
`Referrer-Policy: no-referrer` and `Access-Control-Allow-Origin: null`; same-origin
CORP is omitted because the opaque document's own no-CORS loads would fail it.
HTML, CSS and JavaScript bodies and `Location` replace the remote prefix with
the host capability prefix, which also retargets the remote runtime bridge's
fetch/XHR/WS/SSE rewriting. Body replacement preserves the surrounding bytes and
omits the origin's representation validators and range headers; partial text
responses are refused. Each proxy admits four active rewrites of up to 16 MiB per
document and queues up to 32 paused inputs in arrival order without allocating
rewrite buffers for them, under a 15-second deadline. The host also admits up to
128 pending and live relay preview records together. Binary bodies and SSE stream
without a rewrite slot; WebSocket messages pass through unchanged.

Session preview proxies keep URL path escapes and the query separate when forwarding a capability's content path.

In `packages/rune-app/src/preview/web.rs`, opaque path documents keep the iframe sandbox without
`allow-same-origin` and expect `null` message origins, while logical addresses and
history mapping stay as for isolated sources. Previews sharing the public hostname
have distinct opaque origins: they cannot script, frame or store into each other,
reach application APIs or register workers. CodeNomad keeps remote-client bearer
URLs out of its own logs and saved logical preview history. Treat these URLs as
secrets and prefer HTTPS.

Remote project preview controls and preview links wait for metadata from both
the host and the project's attached backend.

## Design constraints

Execution re-reads session ownership through the shared connection and validated worktree inventory; never let a plugin location or a caller-provided session ID alone grant access.

Native/HTTP deadlines bound developer automation tools, so dispatched work continues until its deadline after turn interruption. OpenCode's browser tools cancel through the attachment instead.

## Native Hosts

| Rune host | Native preview engine | Agent browser automation | Device profiles | Element comments |
| --- | --- | --- | --- | --- |
| Windows | WebView2 (`crates/codenomad-desktop-webview/src/windows_impl.rs`) | Supported | Chromium mobile (`windows_impl/mobile.rs`) | Supported (`windows_impl/comment.rs`) |
| macOS 14+ | WKWebView (`crates/codenomad-desktop-webview/src/macos_impl.rs`) | Supported | Native WebKit mobile | Supported |
| Linux | WebKitGTK (`crates/codenomad-desktop-webview/src/linux_impl.rs`) | Supported | Native WebKit mobile | Supported |
| Android | `android.webkit.WebView` (`crates/codenomad-desktop-webview/src/android_impl.rs`, `packages/rune-app/src/preview/android.rs`) | Unavailable | Dimensions only | Unavailable |
| Web (WASM) | Sandboxed iframe (`packages/rune-app/src/preview/web.rs`, `web/bridge.rs`) | Unavailable | Dimensions only | Supported |

Driver/profile availability follows the compiled native adapter in `crates/codenomad-desktop-webview/`. Windows pointer, key and text input use the WebView2 CDP target directly, and PNG capture uses its page surface. A hidden guest keeps its previous bounds, or starts with the session's configured viewport and applies its mobile profile before loading. If WebView2 refuses hidden input or capture, the operation suggests showing the preview and retrying. Unsupported hosts and unknown semantic operations fail explicitly. Device emulation and compact viewport picker details are in [BROWSER_DEVICE_EMULATION.md](BROWSER_DEVICE_EMULATION.md).

### Rune embedded-view contract

- `crates/codenomad-desktop-webview/` (`lib.rs`, `policy.rs`, `storage.rs`, `windows_impl.rs`, `macos_impl.rs`, `linux_impl.rs`, `android_impl.rs`) owns native child WebView creation, parent-window attachment (`Win32`, `AppKit`, `X11`/`Wayland`, Android JNI), geometry, visibility, closure, cookie seeding for SideCars, isolated storage and mandatory navigation/permission/download protections. WKWebView saves downloads (including `Content-Disposition: attachment` responses) in `~/Downloads` under `policy::download_destination`: one safe file name, a ` (n)` suffix instead of overwriting, never opened. WebView2 and WebKitGTK keep their own destinations; WebKitGTK refuses to overwrite.
- Native views follow the preview bounds and hide whenever overlays or modals occlude the preview (`packages/rune-app/src/shell/shortcuts.rs` `occludes_preview`). A session switching out of the preview slot keeps the same hidden native guest (`packages/rune-app/src/preview/native_browser_views.rs`); showing it applies the latest bounds before revealing the retained document. Hidden guests do not launch external browser windows.
- The toolbar's **Floating window** toggle (`packages/rune-app/src/preview/detached.rs`) moves one session's preview into a shared-state window owned by the main window (Win32 owner, X11/Wayland `transient_for`; an independent window on macOS), leaving the conversation in the main window. The floating guest serves its session's existing hold through the owning tab's connection, including when minimized. Another tab takes the preview only through the revision-checked **Open here**, which closes the window; **Go to tab** raises it. Detaching and re-docking recreate the native guest under its new parent. The pressed toggle or the session header's preview toggle docks it back into its tab; closing the window closes the preview. One window (`keep_running`) serves the run, so hiding it never reports a close. The floating toolbar omits Comment mode and the viewport picker.
- Typed/restored URLs accept credential-free HTTP(S); file and application schemes remain blocked (`policy.rs`). Camera, microphone, geolocation and notifications remain denied on every host.
- Persistent preview storage (`crates/codenomad-desktop-webview/src/storage.rs` `resolve_storage`) isolates `ViewKind::WebPreview` (`browser/shared-v1`) and `ViewKind::SideCar` (`sidecars/shared-v1`) per `(profile, configIdentity)` pair: scoped directories on Windows/Linux and 16-byte SHA-256 WebKit identified stores on macOS 14+. Never share preview storage with the application or across profiles.
- Rune's Web preview (`packages/rune-app/src/preview/web.rs`, `web/bridge.rs`) accepts messages only from the exact active guest's window proxy, opaque origin and issued proxy path, restricting guest navigation with `frame-src`. Address and history retain logical site URLs.
- Element comment mode (`packages/rune-app/src/preview/comment.rs`, `windows_impl/comment.rs`) reads element selections with a fixed main-frame program in an isolated world while Comment mode is active and inserts the confirmed comment into the current conversation's draft.
- `packages/rune-app/src/preview/owners.rs` coordinates ownership across tabs within each desktop window, allowing at most one native preview per session in that window. Closing the owning tab or window releases its preview.

## Focused Validation

- Rune automation bridge: unit and offscreen tests in `packages/rune-app/src/platform/automation/tests.rs`, `driver_tests.rs`, and `offscreen_tests.rs`.
- Rune preview and viewport picker: unit tests in `packages/rune-app/src/preview/tests.rs`.
- Rust server automation and native browser holds: tests in `packages/server-rs/src/native_browser/tests.rs`, `packages/server-rs/src/automation/`, and `packages/server-rs/src/previews/ssh/tests.rs`.
- `npm run test:native:automation -- <absolute-cli>` checks the shipped OpenCode tools, Rust bridge, provisioning and independent presence leases in a [private fixture](NATIVE_FIXTURES.md#plugins-integrations-and-settings).
- WebView storage and policy: unit tests in `crates/codenomad-desktop-webview/src/storage.rs` and `policy.rs`.

## Agent conventions

- Live open/restore/navigation resolves the owning backend before HTTP. Follow the [remote preview transport contract](#remote-preview-content-transport) for capability cleanup and revocation.
- Hide native child WebViews whenever a modal, floating drawer, or overlay occludes the preview slot (`occludes_preview` in `packages/rune-app/src/shell/shortcuts.rs`).
- Native session previews behave as tabs in one browser: share the persistent preview profile's cookies and site storage (`browser/shared-v1`) across sessions and projects within a CodeNomad data profile/config pair, never across profiles or with SideCars (`sidecars/shared-v1`). Iframe fallbacks keep their sandbox; never grant guests native capabilities.
- Never accept caller-supplied protocol names in the preview or desktop automation channels. Admit caller-supplied JavaScript only through the session preview's typed `evaluate` action. Keep `codenomad.inspect` / `codenomad.act` confined to in-window controls and explicit receipts.
