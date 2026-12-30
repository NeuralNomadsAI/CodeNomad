# Browser page engine and remote transport

Part of [BROWSER_AUTOMATION.md](BROWSER_AUTOMATION.md).

## Page engine

- **Desktop window inspection (`packages/rune-app/src/platform/automation/snapshot.rs`, `actions.rs`, `keys.rs`)**: renders an indented accessibility outline with document-scoped refs (`e<n>-<document_id>`), sharing a default budget of 32,000 UTF-16 code units (`DEFAULT_SNAPSHOT_BUDGET`) across siblings and collapsing large subtrees with `(+N hidden)` / `(+N more)`. `ref` expands one subtree and `query` filters by name, value, description or exact role. Supported actions (`click`, `type`, `select`, `hover`, `drag`, `scroll`, `press`, `wait`, `screenshot`, `restart`) check hit testing, modal occlusion, writability and live ref presence before dispatch and never expose arbitrary script evaluation.
- **Session preview snapshots (`packages/rune-app/src/preview/native_browser_bridge/`, `native_browser_snapshot.rs`)**: WebView2 reads the guest's Chromium accessibility tree with `Accessibility.getFullAXTree` (`crates/codenomad-desktop-webview/src/windows_impl/page.rs`). WebKit and Android build a semantic tree from the DOM (`crates/codenomad-desktop-webview/src/lib.rs`, `crates/codenomad-desktop-webview/page/webkit/read.ts`). Both use `TREE_BYTES = 8 MiB`, `MAX_NODES = 20_000` and monotonic host-issued `e<n>` refs that never reuse numeric node IDs from a retired document. Each read rechecks the owning project and session, preview registration, document revision/token and deadline. Closing, replacing or navigating the preview invalidates its refs and witness. Showing and hiding either a docked or floating preview retains the current document.
- **File input uploads (Windows Rune / WebView2)**: `browser.files.upload` submits a live file input ref and one to eight files, at most 5 MiB total. Upload authorization requires a server-local Location: OpenCode rejects a native `workspaceID` before checking `read` or `external_directory` ([OpenCode 2.4.2 `files.ts`](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/plugin-browser/src/files.ts#L16-L26)). The session's OpenCode daemon resolves relative paths against its Location, expands `~` and `~/…` against its user's home, and reads only opened files verified to be regular ([`files.ts`](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/plugin-browser/src/files.ts#L30-L48)). It checks `read` permission and requires `external_directory` for paths outside both the Location directory and its project directory; a filesystem-root project uses only the Location directory for this check. It resolves real paths and repeats those checks for changed targets, including symlinks, before reading ([`tools.ts`](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/plugin-browser/src/tools.ts#L184-L189)). The Rust server checks the returned file count, names, base64 and decoded size. For saved-server sessions, that server's daemon reads the source files and their bytes cross the relayed, authenticated hold channel to the desktop (`packages/server-rs/src/native_browser/tab.rs`, `packages/server-rs/src/previews/backend/relay.rs`). Rune checks input multiplicity and Windows filename rules and stages the bytes under their original basenames (`packages/rune-app/src/preview/native_browser_page.rs`, `packages/rune-app/src/preview/native_browser_upload.rs`). The closed WebView2 adapter sends the staged paths with `DOM.setFileInputFiles` directly, without opening a native file picker (`crates/codenomad-desktop-webview/src/windows_impl/page.rs`). Staged batches survive navigation until the WebView closes so Chromium can read files lazily. After 16 batches, new uploads are refused and existing batches are retained (`packages/rune-app/src/preview/native_browser_bridge/dispatch.rs`). Other engines and `browser.files.drop` report `unsupported`.

### Guarded preview channel

For a click, [the page engine](../packages/rune-app/src/preview/native_browser_page/pointer.rs)
checks which element receives the pointer, moves it and checks again. A menu
that opens on hover can cover the original button. Keep the second check
before the press. [WebKit pointer input](../crates/codenomad-desktop-webview/src/webkit_pointer.rs)
uses the measured guest's zoom and delivers events directly to that view.
When `mousedown` navigates or replaces the document root, acknowledge the
press and retire the release. Test [both callback orders](../packages/rune-app/src/preview/native_browser_bridge/tests/press.rs):
the new document token and the host's navigation event can each arrive first.
Losing the original preview or connection still invalidates the action.

The [preview bridge](../packages/rune-app/src/preview/native_browser_bridge/frames.rs)
holds the guest's viewport for the whole gesture or screenshot. Keep the
user's tab and keyboard focus separate from the page that needs a frame.
WebView2 and WebKitGTK draw a hidden child outside the parent's clip at
its existing size. Release it after capture; after input let the frame clock
finish the scroll. A capture during that interval keeps the original deadline.
On return, apply the user's bounds before showing the page. A late reply
after a press cannot confirm navigation. Inspect the result before retrying.

WebKitGTK displays a script dialog inside the page. JavaScript can pause
while the bridge is waiting for a press, a release or even handle cleanup.
On return to the tab, [center and clip the existing surface](../crates/codenomad-desktop-webview/src/linux_impl/dialog.rs)
to the visible pane until the gesture finishes. A resize between `mousedown`
and `mouseup` can put a different control under the pointer. Fit long messages
by shrinking the dialog's scrolling area. Unmap the child before parking it
again so an edited prompt releases the keyboard, including when a modal
covers the preview. WebKit delivers the person's answer.

On Android, `View.GONE` can leave a hidden page animating while the activity
is visible. [WebViewHost](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/WebViewHost.kt)
pauses the individual preview and resumes it for the same visual commands.
The view stays `GONE` throughout. When leaving during a visual command,
set visibility and rendering together so the page keeps drawing until
the command finishes. On activity resume, restore only the views that
still need frames. `pauseTimers()` would affect every page in the process.
An option selection can trigger a frame without a pointer event. Use
`native_browser_page::is_mutation` to distinguish it from reading the value.
Check the [mobile journey](../scripts/rune/QUALIFICATION.md#aperçu-masqué-sur-téléphone)
with a `requestAnimationFrame` counter: the counter must stop after input,
stay still during plain reads, and resume when the user returns.

On macOS a hidden web view can still become the window's first responder.
Detaching it protects the keyboard but suspends `requestAnimationFrame`.
The [drawing panel](../crates/codenomad-desktop-webview/src/apple_impl/drawing.rs)
gives WebKit a window while the agent needs frames. Order the transparent,
nonactivating panel **before** attaching the page so AppKit leaves the first
field alone. Place it one level above floating windows. A palette raised
during a gesture can otherwise stop the clock after the click arrives. Keep the guest
outside the panel's clip and out of the list of accessible windows.
Wait for a frame before the software snapshot so the
first capture can include a canvas. Restore the origin before measuring
or reparenting the view. The [Mac probe](../crates/codenomad-desktop-webview/examples/webkit-input/macos.rs)
centers a floating host over the same spot and checks the text selection.

With the page visible, type in the composer before and after an agent
clicks a field, its label and a button that focuses the
field on release. The following keystrokes must still reach the composer.
On Windows and X11 verify a nested scroll area with and without
`preventDefault()` before returning to the tab. Check the same document
after returning and compare the two captures. A plain accessibility read
should leave the hidden page idle.

For a file input on desktop WebKit, track who last activated that view.
A page may open its chooser after the click handler returns.
[AppKit](../crates/codenomad-desktop-webview/src/apple_impl/file_panel.rs)
and [GTK](../crates/codenomad-desktop-webview/src/linux_impl/signals.rs)
cancel an agent-triggered chooser until the person interacts with the view.
Have the agent click a label that opens the chooser after a delay. Type in
the composer, then click the input by hand. Only the last step should open
a picker.

On Android, [the picker](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/PreviewFileChooser.kt)
answers the pending WebView callback once, including on cancellation.
Check multiple selection through `ClipData` and a single URI through
`Intent.data`. On cancellation, inspect the input in the page: the engine
decides whether to retain the previous selection.

For `type`, the [page engine](../packages/rune-app/src/preview/native_browser_page/input.rs)
scrolls the target into view, resolves a field, prepares its selection and
passes that field's handle with the text. A label can point to a field
[outside the visible area](../crates/codenomad-desktop-webview/page/native-programs.test.ts).
[Focus with `preventScroll`](../crates/codenomad-desktop-webview/page/functions.ts)
so iOS keeps the adjacent button in view when editing a small field.
Once the field has focus, scroll just enough to reveal it. A hidden or
inert field must leave its label in view if focus fails.
WebView2 uses `Input.insertText`. The [WebKit reader](../crates/codenomad-desktop-webview/page/webkit/read.ts)
checks the document, live field, focus and editable selection immediately
before insertion or deletion in the field's own document. A focus change must leave
the other field untouched. AppKit can discard the selection while returning
the keyboard to the composer. If the selection is lost or the editing
command is unavailable, restore the requested range only on
the same focused field. Check the first edit without clicking in the page.
Rebuild the embedded reader with
`bun scripts/build-webkit-read.ts` and run the [page programs](TEST_CONVENTIONS.md#diagnosing-a-chromium-preview-failure).

`screenshot` takes a PNG of the guest viewport. WebView2 uses its page surface,
[WebKitGTK](../crates/codenomad-desktop-webview/src/linux_impl/page.rs) the visible region of the page,
and [WKWebView](../crates/codenomad-desktop-webview/src/apple_impl/page.rs) and
[Android](../crates/codenomad-desktop-webview/src/android_impl/page.rs) the view bounds.
On Android, [lay out the hidden view](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/WebViewSlot.kt)
before the first input. A resumed WebView can still hold the previous document's
frame. A [page opened in the background](../scripts/rune/QUALIFICATION.md#aperçu-masqué-sur-téléphone)
can show the top of the form and its canvas while lower tiles are missing.
For a hidden hardware view, draw once to allocate tiles, draw again after
`postVisualStateCallback` to establish the full viewport, then wait for
the next visual state before taking the image. For a visible view, one
callback suffices. Draw the guest alone to a private surface and copy
that surface with `PixelCopy`. The software fallback can
omit accelerated canvas content. Never copy the activity window: it can belong
to a different conversation.

On iOS the window compositor can return a transparent image of a hidden layer.
Keep the window reference when creating the guest. A full-screen controller
can temporarily remove the app root. Insert the view and convert its bounds
against the same attached root for on-screen placement. Give a new
preview its [initial size](../packages/rune-app/src/preview/mobile.rs)
at creation so an edit can precede the first on-screen layout. Rune
already accounts for the safe area. On the embedded preview's scroll view,
use `UIScrollViewContentInsetAdjustmentNever`: a second inset can push
the first button above the viewport when another tab owns the keyboard.
The sign-in sheet manages its own insets. Hiding the view alone can
leave its animation running. Detach an idle preview.
For visual commands,
the [UIKit host](../crates/codenomad-desktop-webview/src/apple_impl/ios.rs)
gives that view a hidden, non-interactive window in its original scene.
WebKit can then draw without taking the keyboard. Leave the window hidden
so the snapshot comes from the document. Move the guest up to the top
of the drawing window's safe area if it starts lower. WebKit uses the
window intersection to reveal a focused field and the keyboard's position
for fixed content. Keep the drawing window until the app root is attached.
Move the same view just above the app, below any sheet, and restore its frame.
If UIKit is replacing the scene, a detached view can still supply a
software snapshot. Animation needs a live scene. During a tab switch,
move a pending visual command to the drawing window in the same turn.
Even for a capture started on screen, wait for the page's frame and set
`afterScreenUpdates` to false: the original window may stop presenting
that page before the image arrives.
The [lease check](../packages/rune-app/src/preview/native_browser_bridge/poll.rs)
must still match the tab, connection and document when the image arrives.
Try two pages with different text and switch tabs while capturing one. Check
the image for the requested page, without the toolbar, chat or other windows.

For agent Back and Forward, `preview/native_browser_bridge/traversal.rs` captures the current entry and its immediate neighbour in the same view. WebKit targets that retained item directly; the toolbar uses WebKit's gesture-aware traversal. WebView2 waits for native `HistoryChanged` before reading back the CDP cursor, which can point to a pending navigation. Confirmation requires the captured pair in reverse order and the current native URL mapped to the observed logical address, including after a document load or `popstate` rewrite. Entry identities and native addresses stay inside the host.

WebKit can move its cursor before the page cancels a traversal. Each preview registers `crates/codenomad-desktop-webview/src/webkit_history.js` at document start in every frame, keeping its isolated world alive through the view's user content controller. Within a document, confirmation also requires a fresh trusted `popstate` from the main frame or a same-origin child, counted in the same top document. A different document requires successful native load completion.

Rune serves `browser.probe` and `browser.execute` on a request channel per hold (`packages/rune-app/src/preview/native_browser_hold.rs` → `native_browser_bridge/`; window inbox `CAPACITY = 32`, 55-second command deadline). A command acts on the page of the tab whose hold received it, floating or docked, and fails when that page cannot serve it. A saved server's conversation polls through the relay. `open` and `navigate` wait for the capability before loading. Snapshots and page operations use the exact owned preview registration. Native adapters can take snapshots and run supported page operations on the retained guest while it is hidden. WebView2 also supports background diagnostics. Rune prompts the agent to show the preview if hidden input or capture is refused. Never grant guest pages application or native capabilities through this channel.

On Windows WebView2, `browser.evaluate({ tabID, script, ref? })` accepts an expression or a statement body with `return` and `await` in a direct session preview. Pages served through a capability refuse evaluation to keep their internal loading addresses private. With a snapshot `ref`, pass a function that receives the element. `frameID` is unsupported; omit it for the main frame or use a live element ref. The closed `PageOp::Evaluate` uses `Runtime.evaluate` in the main document and `DOM.resolveNode` / `Runtime.callFunctionOn` for an element, under the same preview lease and document checks as other page actions. It awaits promises and returns a JSON value: `undefined` becomes `null`, and unpaired UTF-16 surrogates in string values become U+FFFD. Scripts run with page-level browser permissions and `userGesture: false`; server files use the separately authorized upload path. Source is limited to 100,000 UTF-16 code units, JSON results to 100 KiB, and exception detail to 800 characters.

The host's remaining command duration sets the CDP main-page execution timeout and the renderer's timer for pending promises. The preview lease enforces the deadline and discards late replies; expiry may leave already-started page code running. WebKit and Android hosts report evaluation as unsupported.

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
