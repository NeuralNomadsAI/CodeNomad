# Browser remote preview transport and capabilities

Part of [BROWSER_PAGE_ENGINE.md](BROWSER_PAGE_ENGINE.md) and [BROWSER_AUTOMATION.md](BROWSER_AUTOMATION.md).

## Remote preview content transport

`packages/server-rs/src/previews/` (`mod.rs`, `remote.rs`, `backend.rs`, `backend/relay.rs`, `proxy.rs`, `rewrite.rs`, `ssh.rs`) owns the lazy, content-only IPv4 loopback listener and remote preview capabilities. Local callers receive a fresh `<capability>.preview.localhost`
origin on that listener's ephemeral port. On HTTPS, creating a
[path capability](#remote-client-path-capabilities) requires a paired browser
device, enabled `multiBackend`, and enabled **Web previews**. Creation
rejects `X-CodeNomad-Server-Request` and returns the capability on the browser's own origin
(`packages/server-rs/src/previews/backend.rs`, `packages/server-rs/src/previews/remote.rs`,
`packages/server-rs/src/remote_control/mod.rs`).
Every HTTP path and WebSocket upgrade on the loopback listener resolves only
through that capability's remote preview token.
Responses use a sandbox with `allow-same-origin` on the exclusive content
origin. The isolated listener keeps the upstream proxy's prefix.
The [document runtime](../packages/server-rs/src/previews/runtime.html) keeps
same-site `window.open` URLs under that prefix so the address bar and history
can identify the page after navigation. In an inline handler, `open(url, name,
features)` can resolve to `document.open`. Apply the same rules to its window
overload. With fewer than three arguments it opens the document for writing.
HTTP Origin carriers, CORS preflights and WebSocket upgrades bind to that exact
origin; opaque/null and foreign Origin carriers are refused before upstream
dispatch. `Cross-Origin-Resource-Policy: same-origin` protects no-CORS resources.
The isolated response uses `frame-ancestors 'self'`. If guarded local creation
supplied an `Origin` header, the response also admits that UI origin. Originless
creation with a valid authority proof gets only `'self'`
(`packages/server-rs/src/previews/remote.rs`). Request cookies and authorization,
response cookies and remote connection credentials stay outside content traffic,
matching the local path-preview policy.

The owning local UI creates a capability with
`POST /api/backends/:id/preview-capabilities` and `{ sessionId, url }`, carrying its
current `X-CodeNomad-Backend-Authority` header. The response is
`RemotePreviewCapability`: the remote preview plus `capability` and `contentUrl`.
Issuance retains the backend generation through remote creation and publication.
Saved-server preview HTTP and WebSocket requests use the generation's TLS policy.
Native clients on a pinned HTTPS host serve each WebView a dedicated loopback
origin scoped to its `/previews/{token}/` path. A cookie-free pinned client
forwards content until the view releases its lease (`crates/codenomad-client/src/previews/pinned.rs`).
For isolated local capabilities, issuing-principal cancellation (including
local logout, session expiry or password replacement) revokes the capability
and its transfers (`packages/server-rs/src/previews/remote.rs`,
`packages/server-rs/src/auth/mod.rs`).
`DELETE /api/backends/:id/preview-capabilities/:capability` revokes one capability
and its HTTP/WS transfers. Collection `DELETE /api/backends/:id/preview-capabilities`
detaches the generation's previews across listeners. Both
operations require its current authority header (`packages/server-rs/src/previews/remote.rs`).
Retargeting, removal, Forget, observed identity change and
backend shutdown also revoke transfers. Remote token deletion is best-effort
under that original generation.

For remote projects the owning client requests a preview before loading the page.
The desktop, Android and iOS apps [resolve the destination](../crates/codenomad-client/src/previews/native.rs)
on the viewing device. Public sites load with their own origin and the device's
site data. [Links and redirects](../packages/rune-app/src/preview/site_links.rs)
to a new origin go through the same lookup before the agent can read the page.
Only the matching page, grant and address can use the answer.
Private or unresolved destinations and Web frames use the relay.

The [address bar](../packages/rune-app/src/preview/poll.rs) and
[agent](../packages/rune-app/src/preview/native_browser_bridge/document.rs)
share the [site mapping](../packages/rune-app/src/preview/bridge.rs). A public link
keeps the native tab and updates both addresses. Back maps the original content
prefix to its original site, even after visiting a different one. Other preview
origins and unrelated paths on the content origin stay out of the address bar,
history and agent output. Closing the page releases the grant and keeps logical history.

### Pages loaded by another computer

The grant stays attached while the computer showing a remote project loads a
public page itself. What the agent may do follows the document
([`document.rs`](../packages/rune-app/src/preview/native_browser_bridge/document.rs)),
not the connection: `proxied` is false once the page's origin is confirmed public,
and true again when the relay serves the view, as after Back or a redirect.

A confirmed page has the `evaluate` and child windows of a local one.
A child window loads on the computer showing the page, so `tabs.open`
([`actions.rs`](../packages/server-rs/src/native_browser/tab/actions.rs)) sends an
address the server does not resolve as public to the main page, through the relay.
Each child window carries the guard of the window that opened it and confirms its
own links; an unconfirmed address keeps it out of the agent's list. A window that a
relayed or unconfirmed page opened stays the user's for its whole life: the agent
never lists or drives it. Back on a relayed page, the other child windows close.

[SideCarPreview::isolated](../packages/rune-app/src/preview/state.rs)
selects the content capability for a relay or a TLS pin, including a phone
connected directly to a pinned server. On activation, [verify the registration](../packages/rune-app/src/preview/sidecar.rs)
before requesting the server's loopback address (`remote_target`, under
`/sidecars/<id>/` in preserve mode). [Change the port](../packages/rune-app/src/preview/tests/lifecycle.rs)
while that request is pending: the old request moves to `draining_proxy_flights`.
The [poll loop](../packages/rune-app/src/preview/poll.rs) releases any late
capability. Only the verified endpoint can supply the next page.

[Recent tabs and the active remote SideCar](../packages/rune-app/src/launcher/remote_sidecars/refresh.rs)
refresh the list over the selected connection five seconds after each read.
[Settings](../packages/rune-app/src/settings/sidecars/target.rs)
manages the selected server's registrations and refreshes the list on
resubscription. Each tab binds to its connection for the run
(`Entry::remote_sidecar`; the tab saves as blank). A confirmed removal
closes the tab. A failed refresh keeps the last successful list.

The SideCar shows in restricted mode without cookie seeding or a path prefix. The web client frames its exclusive capability origin like other capability content (an opaque path document stays without `allow-same-origin`), its content address never opens externally, and every path that drops the SideCar releases the capability. Never give a saved server's SideCar application-origin privileges.

Native remote previews pass a logical address with their registration and run in restricted mode (`active_restricted` in `packages/rune-app/src/preview/host_common.rs`). On desktop engines restricted mode keeps the ordinary preview browser policy for context menus, clipboard, link dragging, status bar, link previews and developer tools. Printing and page dialogs also keep their ordinary preview policy on engines that support them. A content address that reaches a context menu, the clipboard or a printout only loads from this machine while its capability lives. See [Preview permissions](BROWSER_NATIVE_HOSTS.md#preview-permissions) for each engine's permission behavior. On desktop engines, a site can open a [sign-in window](BROWSER_NATIVE_HOSTS.md#preserving-a-live-form-across-windows) through a user gesture and automatic JavaScript popups stay disabled in restricted previews; on macOS and Linux, a popup without a document title names the project's logical origin for relayed pages. The Android and iOS apps open [sign-in windows](BROWSER_NATIVE_HOSTS.md#sign-in-windows-on-android-and-ios) in restricted previews too. Downloads follow the ordinary desktop preview policy; the Android and iOS apps suppress downloads in restricted previews. Agent snapshots and supported page operations stay available through the hold-scoped channel. Agent diagnostics are available only on Windows WebView2 (`crates/codenomad-desktop-webview/src/windows_impl.rs`, `linux_impl.rs`, `apple_impl/`).

On Windows, restricted `OfflineHtml` documents use tighter WebView2 settings:
default context menus and script dialogs are disabled, along with autofill,
password autosave and browser accelerator keys when the corresponding
WebView2 settings interfaces are available (`crates/codenomad-desktop-webview/src/windows_impl.rs`).

The preview source gate rejects requests carrying the `Service-Worker` header
before upstream dispatch (`packages/server-rs/src/previews/mod.rs`).
`Service-Worker-Allowed` stays outside the response allowlist. An expired
content origin's network response carries `Clear-Site-Data: "storage"` as
best-effort cleanup; each new isolated capability gets a fresh content origin.

### Remote-client path capabilities

Paired remote browsers (Remote Control or [direct HTTPS](REMOTE_ACCESS_HTTPS_AND_LOCAL.md#direct-https-devices),
including configured HTTPS aliases and installed PWAs) load capability content
on their own host. With `multiBackend` and
**Web previews** enabled, the same creation route issues them a host path capability:
`contentUrl` is `/previews/<capability>/…` on the page's own origin. The
remote token accompanies the creation result as source metadata; content uses
the host capability prefix. Creation binds it to the destination generation
and the paired device's exact public HTTPS origin and channel (ingress or direct
listener). Paired-browser logout, device revocation or expiry, and disabling
**Web previews** revoke the capability and close its transfers. Tunnel Stop or
active tunnel failure revokes only ingress-device capabilities and their transfers;
direct HTTPS capabilities keep their authority (`packages/server-rs/src/remote_control/mod.rs`).
Destination retirement revokes all capabilities in that generation.
The paired-device registry governs this lifetime separately from local password
sessions. Creation checks the device's logout epoch before publishing; content
checks current device authority without extending its lifetime. Paired browsers
may delete their own individual capability while `multiBackend` is enabled.
Deletion checks the issuing device, canonical HTTPS origin, channel and generation.
For deletion and content requests, the gate matches `Host` to the canonical
channel origin, accepting equivalent ASCII case and an explicit `:443` when
that origin uses the default port (`packages/server-rs/src/auth/remote.rs`,
`packages/server-rs/src/previews/remote.rs`).

Live capability URLs are secrets. The token in `contentUrl` grants cookie-free
content access on its issuing HTTPS channel and origin; the remote gate handles
these requests before authenticating device cookies
(`packages/server-rs/src/previews/remote.rs`, `packages/server-rs/src/auth/remote.rs`).
`/previews/:token` routes and the preview upgrade handler
reuse the generation owner's pinned transport and the isolated listener's header
filtering (`packages/server-rs/src/previews/proxy.rs`, `rewrite.rs`). Ordinary HTTP
content requests accept an absent Origin or the literal `Origin: null`;
CORS preflights and WebSocket upgrades require `Origin: null`
(`packages/server-rs/src/previews/remote.rs`). All require
the issuing channel and canonical HTTPS origin and reject the `Service-Worker`
request header. Responses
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
have distinct opaque origins. The iframe sandbox isolates each guest's script and
storage, and content stays within its capability.

Saved preview history stores logical site URLs and a cursor into the original list.
[`preview/persistence.rs`](../packages/rune-app/src/preview/persistence.rs) preserves
invalid slots until [`BrowserHistory::from_urls`](../crates/codenomad-client/src/previews.rs)
filters and remaps them together. If the selected entry is invalid, use the last
valid URL before it, or the first valid URL when none precedes it. Drop histories
with no valid URL. `encode_decode_round_trip_and_invalid_url_filtering` checks
that an invalid slot before the current page leaves the forward page available.

With `CNRS_FIXTURE_ROUTE_TRACE=1`, refusal tracing on the
tunnel and direct HTTPS records the method, status, timing and static
`MatchedPath` template (or `<unmatched>`), keeping capability tokens, raw
request targets and bodies out of the trace (`packages/server-rs/src/main.rs`,
`packages/server-rs/src/bench.rs`). Rune's embedded desktop launcher filters
out inherited `CNRS_` variables (`packages/rune-app/src/platform/host/config.rs`).

Remote project preview controls and preview links wait for metadata from both
the host and the project's attached backend.
