# Browser native hosts

Part of [BROWSER_AUTOMATION.md](BROWSER_AUTOMATION.md).

## Native Hosts

| Rune host | Native preview engine | Agent browser automation | Device profiles | Element comments |
| --- | --- | --- | --- | --- |
| Windows | WebView2 (`crates/codenomad-desktop-webview/src/windows_impl.rs`) | Supported | Chromium mobile (`windows_impl/mobile.rs`) | Supported (`windows_impl/comment.rs`) |
| macOS | WKWebView (`crates/codenomad-desktop-webview/src/apple_impl.rs`) | Supported | Native WebKit mobile | Supported |
| Linux (X11 or XWayland) | WebKitGTK (`crates/codenomad-desktop-webview/src/linux_impl.rs`) | Supported | Native WebKit mobile | Supported |
| Android | `android.webkit.WebView` (`crates/codenomad-desktop-webview/src/android_impl.rs`, `packages/rune-app/src/preview/mobile.rs`) | Supported ([phones](#phones)) | Responsive canvas | Unavailable |
| iOS | WKWebView (`crates/codenomad-desktop-webview/src/apple_impl.rs`, `packages/rune-app/src/preview/mobile.rs`) | Supported ([phones](#phones)) | Responsive canvas | Unavailable |
| Web (WASM) | Sandboxed iframe (`packages/rune-app/src/preview/web.rs`, `web/bridge.rs`) | Unavailable | Dimensions only | Supported |

Linux requires an X11 parent handle, including under XWayland. With a native
Wayland parent, [WebView creation](../crates/codenomad-desktop-webview/src/embedded.rs)
returns `UnsupportedPlatform`. The [preview panel](../packages/rune-app/src/preview/view.rs)
reports the unavailable view; the [offline HTML reader](FILES_PANEL_READER.md)
shows the source.

Windows pointer, key and text input use the WebView2 CDP target directly, and PNG capture uses its page surface. A hidden guest keeps its previous bounds, or starts with the session's configured viewport and applies its mobile profile before loading. Device emulation and compact viewport picker details are in [BROWSER_DEVICE_EMULATION.md](BROWSER_DEVICE_EMULATION.md).

### Phones

On Android and iOS the [mobile host](../packages/rune-app/src/preview/mobile.rs)
serves holds. Agents can open pages, navigate, move through history, read the
page (`snapshot`, `find`), choose in select lists, fill text fields, `click`,
`check`, `hover`, `scroll` and take a `screenshot`. They cannot send keys
(`press`), upload files or run `evaluate`. Phones also have no diagnostics,
floating window or agent popup. Android has no isolated world: the page reader
and the history witness share the page's own.

Phones have no native input injection here: the shared reader
[dispatches the events](../crates/codenomad-desktop-webview/page/webkit/pointer.ts).
They are untrusted (`isTrusted=false`), never apply CSS `:hover` or `:active`,
and do not enter cross-origin frames. The primary button and single clicks
only. A dispatched `click` keeps its coordinates and runs the control's default
action. For top-level clicks on an ordinary `target="_blank"` HTTP(S) link
without `download` or `rel="opener"`, the click listener runs last in the
bubble phase and temporarily retargets the link to `_self` once so it loads in
place without replaying the click or changing engine activation. `drag` reaches
pointer and mouse listeners; it starts no HTML
drag-and-drop. WebKit can scroll for a dispatched `wheel` by itself and Chromium does
not, so the reader applies a delta only when nothing moved. Each pointer and
wheel step carries the document token: the reader dispatches nothing for
another document and answers `refused`, which
[the bridge](../packages/rune-app/src/preview/native_browser_bridge/poll.rs)
never counts as a delivered press.

The phone's server, reached over HTTPS, counts as another computer's
(`needs_backend_proxy` in `packages/rune-app/src/preview/mod.rs`). Its gate
admits a paired device's hold as `BrowserHoldCaller { local: false }`
(`packages/server-rs/src/auth/remote/gate.rs`), with
`X-CodeNomad-Preview-Channel: 1`.

A phone also attaches its window to the
[developer channel](../packages/rune-app/src/platform/automation/http_channel.rs)
of each server it connects to, to answer `preview.targets` and `preview.hold`
only: `codenomad.preview` lists its tabs and opens a page there whatever
conversation it shows, and a standalone server with only a phone attached gets
the preview tools. Its `developer.targets` names no window, so
`codenomad.inspect` never reaches it. Its name is Android's device name or
`UIDevice.name`, which iOS reduces to the model.

### Rune embedded-view contract

On macOS, Rune paints the window at layer position 1 on CPU and Metal.
When [showing an embedded view](../crates/codenomad-desktop-webview/src/apple_impl/lifecycle.rs),
keep it at Rune's native view level (2), including after moving between windows.
A page can receive clicks behind the canvas. Check the actual window as well as
the page capture: type into the page, detach, dock, then open a menu over it.

- `crates/codenomad-desktop-webview/` (`lib.rs`, `policy.rs`, `storage.rs`, `windows_impl.rs`, `apple_impl/`, `linux_impl.rs`, `android_impl.rs`) owns native child WebView creation, parent-window attachment (`Win32`, `AppKit`, `UIKit`, `X11`, Android JNI), geometry, visibility, closure, cookie seeding for SideCars, isolated storage and mandatory navigation/permission/download protections. macOS WKWebView saves downloads (including `Content-Disposition: attachment` responses) in `~/Downloads` under `policy::download_destination`: one safe file name, a ` (n)` suffix instead of overwriting, never opened. WebView2 and WebKitGTK keep their own destinations; WebKitGTK refuses to overwrite.
- Native views follow the preview bounds and hide whenever overlays or modals occlude the preview (`packages/rune-app/src/shell/shortcuts.rs` `occludes_preview`). A session switching out of the preview slot keeps the same hidden native guest (`packages/rune-app/src/preview/native_browser_views.rs`); showing it applies the latest bounds before revealing the retained document. On Android and iOS, Rune opens in the system browser the allowed download URLs of an unrestricted preview or SideCar, and a SideCar's allowed new-window URLs (`packages/rune-app/src/preview/poll.rs`).
- **Floating window** ([`detached.rs`](../packages/rune-app/src/preview/detached.rs))
  moves one tab's page into a shared-state window owned by the main window
  (Win32 owner, X11 `transient_for`; independent on macOS), leaving the conversation
  in the main window. The floating guest serves its conversation's hold through its
  tab's connection, including when minimized. The application has one floating window:
  floating another page first docks this one back into its tab.
  **Dock in conversation** or the header's preview button docks it back (returning an
  inactive session to its parked slot). One window (`keep_running`) serves the run,
  so hiding keeps it open. The [floating toolbar](../packages/rune-app/src/preview/detached/view.rs)
  keeps the [viewport picker](../packages/rune-app/src/preview/tests/viewport_picker.rs)
  and omits Comment mode.
  See [Preserving a live form across windows](#preserving-a-live-form-across-windows)
  for transfer, child-window and close semantics.
- Typed/restored URLs accept credential-free HTTP(S); file and application schemes remain blocked (`policy.rs`).
- `ViewKind::WebPreview` (`browser/shared-v1`) and `ViewKind::SideCar` (`sidecars/shared-v1`) use separate stores scoped to the `(profile, configIdentity)` pair on Windows/Linux and on macOS with WebKit's identified-store API (macOS 14+; `crates/codenomad-desktop-webview/src/storage.rs`). Without that API, previews use WebKit's default persistent store and SideCars use a nonpersistent store (`crates/codenomad-desktop-webview/src/apple_impl/support.rs`). A SideCar at its own address uses `sidecars/direct-v1` (`ResolvedStorage::direct_sidecar`): cookies ignore ports, and `sidecars/shared-v1` holds the session seeded for proxied SideCars. iOS uses the same identified stores for one application profile (iOS 17+) and the same fallbacks.
- On iOS, `apple_impl/ios.rs` finds the window through `UIApplication` (Rune gives no window handle there) and adds the web view above Rune's view; `apple_impl/web_view.rs` declares `WKWebView`, which `objc2-web-kit` binds for macOS only. Swiping from an edge goes back or forward. An unrestricted page gets JavaScript dialogs; a restricted one has them cancelled and has no long-press menu. Seeded SideCar cookies are deleted on close. A content process ended by the system reloads its page; a view left without a page shows the preview's error, and the next link, address or Reload builds a new one (`close_failed_view` in `packages/rune-app/src/preview/host_common.rs`). The pinned-TLS bridge takes its loopback port back after a suspension (`crates/codenomad-client/src/previews/pinned.rs`), and `scripts/rune/bundle-ios.sh` excepts `127.0.0.1` from App Transport Security for the bridge (iOS 17+; iOS 16 allows cleartext to IP addresses by default).
- Rune's Web preview (`packages/rune-app/src/preview/web.rs`, `web/bridge.rs`) accepts messages only from the active guest's window proxy, issued proxy path and expected origin (`null` on the application host or the exact `http://<capability>.preview.localhost:<port>` origin), restricting guest navigation with `frame-src`. Address and history retain logical site URLs.
- Native WebViews read Comment mode selections with a fixed main-frame program in an isolated world (`packages/rune-app/src/preview/comment.rs`, `crates/codenomad-desktop-webview/src/lib.rs`). For WebAssembly previews the proxy injects the comment handler into the guest page (`packages/server-rs/src/previews/rewrite.rs`, `packages/server-rs/src/previews/runtime.html`); Rune checks the active guest's window, expected origin, issued proxy base and current document ID before accepting its messages (`packages/rune-app/src/preview/web/bridge.rs`). Confirmed comments enter the current conversation's draft.
- [Conversation links](FILES_PANEL_READER.md#where-a-link-opens) in installed apps use the tab's preview by default when available. Direct selects the thread's conversation before opening its preview. A loopback URL reaches the project's computer in the preview and the reader's device in an external browser.
- A preview page belongs to the tab it was opened in (`PreviewKey` in [`state.rs`](../packages/rune-app/src/preview/state.rs)): two tabs on one conversation each have their page, address, viewport and history, each with its own primary preview and direct child windows. A tab without a page starts at the conversation's last address. Closing a tab closes its pages and their child windows; deleting the conversation closes it in every tab of its server.

### Which pages a deleted conversation closes

Two servers can each list a conversation with the same ID. After
[cleanup succeeds](SESSION_LIFECYCLE_RECOVERY.md#blank-session-cleanup), the
[catalogue handler](../packages/rune-app/src/preview/session.rs) releases
the [native hold](../packages/rune-app/src/preview/native_browser_hold.rs)
by connection and closes the pages recorded for the server that confirmed
deletion, in every tab. A page without a recorded server follows its tab: it
closes for the reporting tab, or, for a deletion from the server itself, for a
tab using that server.

In the [Scrub Sessions fixture](../packages/rune-app/src/shell/blank_cleanup/tests/confirm_and_sweep.rs),
both rows disappear. The page of `ses_blank_2` closes with its session;
the other tab keeps the page of `ses_blank_1`. The
[parked preview fixture](../packages/rune-app/src/preview/tests/ownership_and_proxy.rs)
delivers the same deletion first to another tab, then to the page's tab.

### A deletion arrives after switching servers

If a page closes when another tab deletes a conversation, check which
server sent the result. A [sidebar deletion](../packages/rune-app/src/shell/session_actions/poll.rs)
keeps the backend that performed the write. If a project switch
[drops its receiver](../packages/rune-app/src/shell/session_actions/mod.rs),
look for the [catalogue event](../packages/rune-app/src/workspace/state/idle_markers/hints.rs).
A [reader event](../packages/rune-app/src/chat/transport.rs)
captures its [source](../crates/codenomad-client/src/http/mod.rs) when the
stream starts. Both compare that source with the [tab's connection](../packages/rune-app/src/workspace/state/cleanup.rs)
before closing an open preview.

In the [late event fixture](../packages/rune-app/src/workspace/state/tests/drafts/recovery.rs),
the second tab has a page of `ses_copy` when the first tab's deletion arrives.
The page closes on the original connection and stays open on another
server. Check [browser holds](../packages/rune-app/src/preview/native_browser_hold/tests.rs)
separately: two connections can share a URL before their identities are
known. Only the originating connection loses its hold.

### A floating preview is missing after restart

With startup restoration enabled, open a page in conversation A and choose
**Floating window**. Leave it open and quit the desktop app. Compare the
[saved tab](../packages/rune-app/src/workspace/snapshot_encode.rs) in two cases:

| Before quitting | `activeSessionId` and `viewState.previewOpen` | On return to that tab |
|---|---|---|
| Keep A selected, or switch to another project tab. | A, `true` | Once A reconnects, its preview opens docked. |
| Select B in the same tab and leave B in chat. | B, `previewOpen` omitted | B opens in chat. Select A and open its preview to recover its saved address. |

[Switching tabs](../packages/rune-app/src/workspace/state/tabs/activation.rs)
captures the outgoing tab. [Quitting](../packages/rune-app/src/lifecycle.rs)
captures the active tab before releasing the pages. Each
[capture](../packages/rune-app/src/workspace/state/panel_state.rs) asks whether
the tab [has an open preview](../packages/rune-app/src/preview/mod.rs) for
its selected conversation. A can [stay live while B is selected](../packages/rune-app/src/preview/detached/authority.rs).
The [address and history](#a-closed-preview-reopens-at-an-unexpected-address)
are saved separately.

If the flag is present, trace `restore_preview` from
[`hydrate`](../packages/rune-app/src/workspace/state/persistence_state.rs)
to the [active tab's poll](../packages/rune-app/src/workspace/state/polling.rs).
The poll waits for chat and a matching session binding. In the
[restore tests](../packages/rune-app/src/workspace/state/surface_restore_tests.rs),
`ses_restore` reopens at `/two` with Back and Forward available.
[Binding another conversation](../packages/rune-app/src/workspace/state/drafts/delivery.rs)
before restoration cancels the pending open.

### A closed preview reopens at an unexpected address

Start with the [two-server fixture](../packages/rune-app/src/preview/tests/server_history.rs).
Visit `/a` and `/a/next` on A, close the preview, then open a session
with the same ID on B. B starts at the default URL. After saving and
restarting A on another port, A can still go Back to `/a`.

- **In memory**, a change of server in a tab
  [releases the old guest and proxy](../packages/rune-app/src/preview/session.rs),
  then [retains logical navigation](../packages/rune-app/src/preview/history.rs)
  separately. A second tab on B leaves A's page and history alone. A
  deletion can remove A's saved list while a page of B stays open.
- **At restart**, the [storage key](../packages/rune-app/src/preview/persistence.rs)
  combines the server identity, saved-server route and session ID. The
  [route](../crates/codenomad-client/src/http/mod.rs) excludes the host's
  changing port. A connection awaiting identity keeps navigation in memory.
  Entries keyed by session ID alone remain until eviction or a successful
  clear. Opening a project requires a matching server key. The store keeps at most 64
  histories within 256 KiB when [restoration is enabled](../packages/rune-app/src/workspace/persistence/preview_history.rs).
- **At the relay**, inspect the `url` sent to `preview-capabilities`.
  The fixture gives the host and `studio` the same server ID. The first
  request through `api/backends/studio/` carries the default URL because
  the host's saved address belongs to a different route.

### The page returns now but opens elsewhere after restart

Close and reopen the preview in one tab. This can use the
[tab's page entry](../packages/rune-app/src/preview/session.rs). The history of
each page, open or closed, [outlives its tab](../packages/rune-app/src/preview/tests/lifecycle.rs).
Each conversation has one saved entry, written by the tab that navigated last.
Before restarting, compare the history revision with `saved_preview_history`
and `attempted_preview_history` in the
[window writer](../packages/rune-app/src/workspace/persistence/preview_history.rs).
These counters start at zero in a new window. After restart, check the
[decoded history](../packages/rune-app/src/preview/persistence.rs) and
[which server key the tab requests](#a-closed-preview-reopens-at-an-unexpected-address).

In `failed_preview_history_write_suppresses_retry_until_new_revision_or_explicit_retry`,
a disk error leaves revision 1 attempted and revision 0 saved. Further
polls leave the writer idle. [`Persistence::retry`](../packages/rune-app/src/workspace/persistence/snapshot.rs)
makes revision 1 eligible again. A new navigation also starts a new
half-second delay. Check `flush_preview_history` separately on exit:
it compares the current revision with the last successful save.

### Forward after reopening a native session preview

Visit A, B and C, go Back to B, then close and reopen the preview.
The [new view](../packages/rune-app/src/preview/sync.rs) starts with a copy
of the session's logical history in `native_restore`. Compare two cases in
the [lifecycle tests](../packages/rune-app/src/preview/tests/lifecycle.rs):

- **Reopen at B.** The first native history report shows both Back and
  Forward unavailable. The [toolbar](../packages/rune-app/src/preview/navigation.rs)
  can still reach C through
  [`restore_native_step`](../packages/rune-app/src/preview/state.rs).
- **Push another entry at B.** After that initial report, `pushState` at
  the same URL makes native Back available while native Forward stays
  unavailable. [`apply_session_events`](../packages/rune-app/src/preview/poll.rs)
  detects this transition (`gained_back`) and drops C from both `history`
  and `native_restore`. Keeping either copy could bring C back.

The three `same_url_push_after_reopen_*` cases deliver `HistoryChanged`
alone or with `SourceChanged` on either side. For the Web iframe, follow
[visit and reload detection](RUNE_WEB.md#web-preview-iframe-navigation-after-back).

### Preserving a live form across windows

Type `draft` into `#field` in a direct desktop preview. Keep the primary
page's `tabID` from `tabs.list({})`. Which actions keep this form alive?

1. **Site-requested new tab.** An ordinary `target="_blank"` link or an unnamed
   `window.open` with a URL and default chrome navigates the opening view in place.
   Back uses that view's history. On Windows, macOS, Linux, Android and iOS
   [the link policy](../crates/codenomad-desktop-webview/src/page_js/tab.js), injected in web previews only,
   also handles Ctrl+click and middle-click inside the top document. Frames and
   explicit `rel="opener"` links keep the browser's own targeting rules.
   `NewWindowRequested` supplies only a URL: reopening it with `Navigate` would
   turn a form POST into a GET.
2. **User-initiated site popup.** A gesture-driven popup (`width=600,height=800`)
   opens a floating child under primary `PlatformHost::popups` (nested popups
   included, cap eight; [`native.rs`](../packages/rune-app/src/preview/native.rs)).
   [WebView2](../crates/codenomad-desktop-webview/src/windows_impl/handlers.rs)
   binds the original request via `SetNewWindow` for user-initiated popups,
   named windows and forms. The opener owns the child while WebView2 creates
   its controller, so changing the remote grant also closes a pending window.
   A remote site's child inherits the preview's permissions. From a relayed page,
   the agent continues to target the main page.
   WKWebView returns a child with the supplied config, and WebKitGTK lets
   `NewWindowAction` proceed to `create` with the original request and applies
   window geometry in `ready-to-show`. The opening page stays live for
   `postMessage` and `window.closed`, subject to opener policy.
   The native adapter creates the child before showing it.
   [`poll_popups`](../packages/rune-app/src/preview/native.rs) decides when to
   present a site request. Behind another tab the child may load, draw and
   reply immediately. On return, show a surviving child once, without
   activation. Capture the opener's visibility when the engine asks, before
   GTK's `ready-to-show` or a tab change. Only activate a child if the opener
   was visible then and is still visible when handling the request.
   An explicit `tabs.focus` can raise it first. Its own visual
   commands use the same [frame demand](../packages/rune-app/src/preview/native_browser_bridge/frames.rs)
   as the primary. Keep title and close events with the child's actual
   window during offscreen rendering.
3. **The agent calls `tabs.open` again.** When `popupCapable` is true,
   [`Tab::run`](../packages/server-rs/src/native_browser/tab/actions.rs) dispatches
   `popup` via
   [`dispatch.rs`](../packages/rune-app/src/preview/native_browser_bridge/dispatch.rs)
   into an independent child sharing the preview store without an opener link;
   `focus` (default `true`) controls activation and `focusedTabID` only. Proxied
   pages and a remote project's
   [own addresses](BROWSER_REMOTE_PREVIEW.md#pages-loaded-by-another-computer) navigate the primary view in place. Use the returned
   child `tabID` for `snapshot` or `navigate`, then the original `tabID`
   to check the form. Focus alone never selects a command target.
4. **Detach, re-dock and close.**
   [`detach_active`](../packages/rune-app/src/preview/detached/lifecycle.rs) and
   `redock` move `PlatformHost` (primary plus live `popups`) via `transfer_to` and
   `reparent`, waiting on `Document::geometry`; DOM state, uploads, registrations,
   `tabID`s and leases survive (`View::same_target_class`), and failed transfers keep
   the old parent. Re-docking hides the window and returns the live guest to its tab
   (or parked slot). Closing the detached window closes the primary and its
   children.

Another tab on the same conversation opens
[its own page](../packages/rune-app/src/preview/session.rs) and leaves this
form alone. A [proxy](../packages/rune-app/src/preview/state.rs)
needs the same connection to reuse its content address.
[Changing servers](#a-closed-preview-reopens-at-an-unexpected-address)
closes that page and selects the destination server's history.

**`tabID`, invalidation and isolation.**
[`Tab::refresh`](../packages/server-rs/src/native_browser/tab.rs) mints `tab_<uuid>`
per `(opener registration, registration)`; each page keeps its own witness, generation,
refs, uploads and diagnostics. A page whose window does not answer leaves the list and
keeps its ID (sixteen at most), which it takes back when the window, or the reconnected
tab, reports the same registration. IDs live as long as the session's attachment.
Manual close, `window.close()`, `tabs.close({tabID})`, changing the site's grant, or
closing the owning tab or detached window drops the child and its `tabID`: stale
`tabID`s and targets fail in `Tab::run` and `route`
([`native_browser_bridge/mod.rs`](../packages/rune-app/src/preview/native_browser_bridge/mod.rs))
without parent fallback, and `tabs.close` refuses the primary.

`SideCarPreview::direct` ([`state.rs`](../packages/rune-app/src/preview/state.rs)) decides
which SideCars the desktop view opens at `http://127.0.0.1:<port>/`: strip mode over HTTP, on
the server this app started or rejoined (`Launcher::runs_server`). A loopback address alone may
be a tunnel, so it stays on `/sidecars/<id>/`, as does CodeNomad's own port, which the proxy
refuses. The direct view is locked to that port, under
`127.0.0.1` or `localhost`, and gets no CodeNomad cookie. Editing the
endpoint replaces the view.

Desktop SideCars load allowed window URLs in place. On macOS and Linux,
an unrestricted SideCar can request that navigation from script without
a gesture. [WebView2](../crates/codenomad-desktop-webview/src/windows_impl/handlers.rs)
checks `IsUserInitiated` first.
Offline HTML blocks new windows. Witnesses:
[links and POSTs](../crates/codenomad-desktop-webview/page/native-programs.test.ts),
[`reparent_test.rs`](../crates/codenomad-desktop-webview/src/windows_impl/reparent_test.rs),
[`tab_contract.rs`](../packages/server-rs/src/native_browser/tests/tab_contract.rs),
[`native_browser_bridge/tests.rs`](../packages/rune-app/src/preview/native_browser_bridge/tests.rs).

### Sign-in windows on Android and iOS

In a web preview, restricted or not, a user-gesture window opens in one full-screen modal
view over the application, with `window.opener` intact: Android
[`PreviewPopup`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/PreviewPopup.kt),
iOS [`ios_popup.rs`](../crates/codenomad-desktop-webview/src/apple_impl/ios_popup.rs).
The bar shows the committed page's origin and Close. Under the preview's relay prefix it names
the project's own origin instead
([`popup_display_origin`](../crates/codenomad-desktop-webview/src/policy.rs), mirrored in
`WebViewHost.kt`), as the preview was when the popup opened. The popup keeps the preview's URL
guards, sends no address or history to the preview, and loads its own window requests in itself.
Create the child as soon as the engine asks, even behind another tab. Only
present it when the opener is visible. A reply or `window.close()` may arrive
first; keep the original request and never reopen a closed child. A window
already shown stays open while the preview is hidden and closes with it.
When the opener asks again from behind another tab, keep its latest pending
child separate from the sheet in use. On iOS [preview polling](../packages/rune-app/src/preview/poll.rs)
retries presentation while the opener is visible, including after a UIKit transition.

On Android, the `WebViewTransport` message [replaces the child’s web contents](https://chromium.googlesource.com/chromium/src/+/main/android_webview/docs/how-does-on-create-window-work.md).
Queue `onPause()` behind that message and check that the same child is
still pending. An earlier pause can leave the actual page animating.
Use [two sign-in forms](../scripts/rune/QUALIFICATION.md#fenêtre-de-connexion-sur-téléphone)
to check that the visible one keeps its keyboard and animation.
Android's Back goes back in the popup, then closes it; iOS swipes through its history.
SideCars hand new windows to the system browser when unrestricted.

On Android every view sharing a lost renderer must handle
[`onRenderProcessGone`](../packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/WebViewSlot.kt)
or the system closes the whole application. Discard each affected view. Leave
site requests to an explicit reload: the last action could have submitted a form.
The [offline reader](FILES_PANEL_READER.md) can render the draft again locally.

### The cursor moves but typing still goes to the page

On Windows, the focused Rune input can differ from the window receiving
keystrokes. Click a field in the page, then click the address bar or composer.
Check the recipient of a native key and the page's input value. Injecting text
straight into a Rune control skips this transition. The
[host window procedure](../crates/codenomad-desktop-webview/src/windows_impl/focus.rs)
reclaims keyboard focus on a host press, including touch. A hover leaves focus
in the page. Detaching the preview installs the same procedure on its new parent.

### Preview permissions

- **Windows WebView2:** `PermissionRequested` denies every request it receives in restricted previews, including automatic download batches. In ordinary previews it defers permission kinds 5–13 to WebView2 and denies all others, including camera, microphone, geolocation and notifications (`crates/codenomad-desktop-webview/src/windows_impl.rs`).
- **Linux WebKitGTK:** `connect_permission_request` denies every request it receives in both ordinary and restricted previews, including user media, geolocation, notifications and device info (`crates/codenomad-desktop-webview/src/linux_impl.rs`).
- **macOS and iOS WKWebView:** Previews fall back to WebKit's default user prompt for camera and microphone. [Apple documents the media-capture prompt default](https://developer.apple.com/documentation/webkit/wkuidelegate/webview(_:requestmediacapturepermissionfor:initiatedbyframe:type:decisionhandler:)).
- **Android WebView:** `WebChromeClient.onPermissionRequest` denies all requests it receives; `onGeolocationPermissionsShowPrompt` denies geolocation without remembering the decision. Geolocation is also disabled in the view settings (`packages/rune-app/android/src/main/java/ai/neuralnomads/codenomad/rune/WebViewHost.kt`).
- **Web (WASM):** Rune sets the iframe's `allow` attribute to `microphone 'none'; camera 'none'` (`packages/rune-app/src/preview/web.rs`).
