# Browser Automation

CodeNomad serves OpenCode's native browser tools (`tools.browser.*` and the built-in `browser` skill from `opencode.browser`) through the session's web preview in the desktop, Android and iOS apps, including while its conversation is in the background. The backend checks the daemon's version before attaching the tools; the minimum is OpenCode 2.6.7 (`packages/server-rs/src/native_browser/attachment.rs`, `packages/server-rs/src/opencode/admission.rs`).

Native automation instrumentation starts automatically. Do not configure a fixed CDP port or a manual WebView2 profile.

## Browser session instructions

The server writes the instruction entry `codenomad.browser`, the short entry of the
preview's guide
([`browser-guide.json`](../packages/server-rs/src/browser-guide.json)), while a
preview can be driven (`preview_available`, `packages/server-rs/src/automation/mod.rs`)
and where OpenCode has the instruction-entry routes: before the sends it makes or
forwards, and when a conversation of a folder it serves starts working, in an open
project only while another running server advertises an automation bridge
([how it writes](AGENT_MEMORY.md#session-instruction-synchronization)). It writes
it once per conversation and server run and never removes it, so a user's removal
stands. A turn of OpenCode's TUI, of a subagent or of a schedule reads the entry
from its second model request.

The entry starts with the one call that opens a page, so an agent asked for the
preview neither loads the skill nor inspects windows first. Keep that call first
and the entry within 600 characters: add notes to the guide's other parts, which
[`tools.codenomad.help({topic: "browser"})`](AGENT_MEMORY.md#native-tool) answers
in full ([`help/`](../packages/server-rs/src/help/mod.rs)).

`tabs.list({})` returns an empty inventory until the session has a preview.
`tabs.open({url, focus?})` creates the primary preview without selecting its project
or conversation; the same renderer appears when the owning tab shows that
conversation. `tabs.focus({tabID})` selects the primary tab or raises a child window
without switching conversations; see
[Preserving a live form across windows](#preserving-a-live-form-across-windows) for
subsequent opens, `tabs.close` and child-window rules.

`tabs.open({})` (or `url: "about:blank"`) opens the preview as the preview button does, in the
tab of the last message. A page already there, docked or floating, is shown as it is, with the
same `tabID` and `generation`. Otherwise it is the conversation's last address, else
`http://localhost:3000`, and on another computer the page shown on the host. When that address
does not load, the call succeeds and the returned page carries `loadError`.
Revealing an idle page needs a wake for confirmation since it keeps the document.
On Android count full navigations in `onPageStarted`. The URL policy callback
can miss a load by the app, a POST or a history move. Check Back and Forward
after an agent opens a page: both the address and the command reply must change.
After a scripted form submission, Android's toolbar can skip the form in both
directions. The agent uses `copyBackForwardList()` and `history.go()` to visit
the adjacent entry. Verify Back gets the form without resubmitting the POST.

## Integration and shared bridge

Browser previews are an ordinary desktop feature and must work in user projects outside the CodeNomad source checkout.

- Rune holds selected sessions, sessions with a live or pending preview, sessions observed working in connected project tabs, and the tabs [`codenomad.preview`](#choosing-another-tab-or-computer) asks for (`packages/rune-app/src/preview/native_browser_hold.rs`). A background turn can acquire a hold before it has a preview. After selection moves away, a session without a preview or live work retains its hold for up to 60 seconds after its last page command, then releases it; its attachment stays (below). At the 16-session cap, a non-idle hold needing a new slot can displace a session only if every hold for it is an idle Rune channel with no pending command or preview; without an eligible session the server rejects the new hold (`packages/server-rs/src/native_browser/mod.rs`, `packages/server-rs/src/native_browser/channel.rs`). Holds (`PUT/DELETE /api/native-browser/holds/:holdId`) renew every 15 seconds and expire after 45 seconds.
- **Previews across computers.** Each device loads its own page. The preview button sends `openPage: true` with `POST /api/previews` (and the relay's `preview-capabilities`): the server probes the host's own window for the conversation and previews the page it shows, when that page is direct and answers within 2 seconds; otherwise the requested `url`. The answer's `targetUrl` names the page. Restoring a preview or changing tabs keeps the address of that device. `Tab::refresh` lists the available pages: that of the tab [the last message came from](#following-the-user) first, then the preview displayed in front of the user on whichever computer, then the window the agent used last, then the host's. A page the server's relay serves keeps one view without `evaluate` or selector waits (see [Pages loaded by another computer](#pages-loaded-by-another-computer)).
- A hold names the Rune preview channel (`X-CodeNomad-Preview-Channel: 1`) and is admitted from local UI requests and, over HTTPS, from paired devices: a phone's own window, or a saved server's conversation relayed by a paired server. The server refuses a hold without that header. Preview commands travel on hold channels only. The local gate checks the immediate peer is loopback and rejects a device cookie, `X-CodeNomad-Server-Request` or `Via` (`packages/server-rs/src/auth/mod.rs`). For channel polls and replies, the server checks the caller class, then resolves the channel by live hold UUID (`packages/server-rs/src/native_browser/channel.rs`, `packages/server-rs/src/native_browser/mod.rs`). Rune checks the owning window and exact backend binding before dispatching to the preview (`packages/rune-app/src/preview/native_browser_hold.rs`, `packages/rune-app/src/preview/native_browser_bridge/`).
- `packages/server-rs/src/native_browser/` (`mod.rs`, `attachment.rs`, `tab.rs`, `channel.rs`) keeps one attachment per session across holding views. The attachment of a session that ran or had a preview outlives its last hold, so OpenCode keeps listing the browser to it between two turns. It closes when its place is needed (16 attachments per server, the longest without a view first), when its projects close, after 45 seconds without any hold on the server, or when it ends for any reason (OpenCode closes it for a deleted or moved session); it is opened again only for a new hold. A command arriving without a hold waits up to 5 seconds for one, then is refused. The attachment requires a server-local Location for all browser operations, including reads: a native `location.workspaceID` is rejected before checkout ownership lookup. The server verifies ownership with `worktrees::ownership::resolve_checked` and rechecks it before every command. Probes name verified owners so only their project occurrences can serve the session. No tab owns the attachment: while one verified tab remains, it keeps its connection and the command in progress, and publishes the pages again. Internal `rpc.experimental.browser.control` events stay on the server bus. Cancellation and attachment closure abort the server-side command wait. Commands already dispatched to the native view may take effect.
- The server exposes the primary preview of every tab holding the conversation, each
  followed by its direct desktop child windows
  ([`tab.rs`](../packages/server-rs/src/native_browser/tab.rs),
  [`actions.rs`](../packages/server-rs/src/native_browser/tab/actions.rs); see
  [Preserving a live form across windows](#preserving-a-live-form-across-windows)).
  Probes and hold renewals report preview ownership separately from page
  availability. The first page, `focusedTabID` and the target of commands without a
  `tabID` belong to the tab the last message came from, then to an active preview,
  then to the last window used by a browser command. Commands without a `tabID` go
  to that tab's main page, even while `focusedTabID` names one of its child windows.
  A command with a `tabID` runs on that page or fails. `tabs.open` goes to the tab the last message came from when it
  holds the conversation; otherwise it uses the chosen owner, even
  when all previews are off-site, then the window that took the conversation last. It
  fails while the window of the last message's tab does not answer.
  Inventory
  publications and commands serialize per session (`PROBE = 5 s`, `COMMAND = 55 s`);
  different sessions can use different guests concurrently. Unsupported options and
  operations name a supported alternative where available.
- The server gives `tools.codenomad.inspect`, `act` and `screenshot` over `client-mcp` while a preview can be driven (`packages/server-rs/src/automation/developer/tools.rs`, definitions in `developer/tools.json`): the three are listed together. `preview_available` holds for the desktop server (`--desktop-daemon`), for a child backend started with `CODENOMAD_NATIVE_PARENT=1`, and for any other server once a window has attached.
- Developer inspection takes a window on the tab [the last message came from](#following-the-user) first, then ranks the windows attached to the server by the invoking session's presence: visible, open in another tab or listed in the local launcher, elsewhere, then unknown, with remote windows after all of these. `inspect({targets:true})` lists eligible windows; `inspect({target})` selects an exact returned identifier. A plain inspection keeps its selected window. Presence ranks discovery; actions use the invoking session's inspection pin for the exact window, run and document (`packages/server-rs/src/automation/developer.rs`). Document changes require a fresh inspection; a lost window requires a new selection.

## Following the user

The agent works in the tab the user last wrote from. For each conversation, the server
keeps the workspace UUID of the tab whose prompt, slash command or shell line was
accepted on `/workspaces/{id}/instance`
(`packages/server-rs/src/last_tab.rs`), in memory, for 128 conversations. Each tab of
each device owns its workspace ([Projects and tabs](PROJECTS.md)). Messages the server
or OpenCode send by themselves take other paths and leave it as it is.

That tab orders the choices above: its page comes first, and `tabs.open` goes to it.
Without it, or while it holds no preview lease, they keep their usual order. A command
reads it when it starts, and a `tabID` keeps naming its own tab's page. While that tab
has no page, the agent can still list and use the page of another tab.

In `developer.targets`, a window showing the conversation carries the tab's
`workspaceId`. When the conversation moves to another tab, its inspection is
forgotten, so `act` and `screenshot` answer `inspect-required`; an
`inspect({target})` made afterwards stands until the next move.

### Choosing another tab or computer

The preview, the window channel and the browser hold use the same
[connection identity](../crates/codenomad-client/src/native_browser.rs).
Check a paired HTTPS server through a loopback port forward: the phone
alone must advertise its project and accept a page. A saved server uses
the relay path on its host. The host's own HTTP session stays local.

`tools.codenomad.preview`
([`explicit.rs`](../packages/server-rs/src/native_browser/explicit.rs)), served
over `client-mcp` while a preview can be driven, shows a page elsewhere;
`browser.*` keeps the order above.

- `targets` lists the connected project tabs of every attached window whose
  workspace owns the conversation, whatever conversation they show
  ([`preview.targets`](../packages/rune-app/src/platform/automation/preview.rs)),
  and the views holding it. A target is `<windowInstance>/<tab>/<workspace>`:
  `windowInstance` as in `developer.targets`, then the window's key for the tab,
  since two tabs can show one workspace. Holds carry both and the computer's name.
- `open` sends `preview.hold`: the application holds the conversation for that tab
  for 90 seconds, selecting and focusing nothing, under the ordinary rules
  (floating page, 16 sessions); the open preview then keeps the hold. `tabs.open`
  then runs on that view with `focus: false`, in the conversation's attachment
  task, so the returned `tabID` is that of `tabs.list`. Without `url` the page
  stays as it is; with `url` on an open direct page it opens a child window, as
  `tabs.open` does. A target that disappeared fails: no other window receives it.

Each running server registers itself in `automation-bridges/`, one file per server with its loopback address and a per-process 256-bit token, removed on graceful shutdown; `plugins: false` marks one that installs no plugin in OpenCode, and servers read it to see each other (`packages/server-rs/src/automation/registry.rs`).

## Desktop instrumentation

Native instrumentation prepares the current Rune desktop process at startup in `packages/rune-app/src/platform/automation/` (`mod.rs`, `actions.rs`, `keys.rs`, `snapshot.rs`, `restart.rs`, `windows.rs`). Never launch or own another CodeNomad process, or start, stop or replace the shared OpenCode daemon through instrumentation. `.opencode/skills/codenomad-automation/SKILL.md` holds the inspect, edit, build, relaunch, reconnect and evidence workflow.

- Rune drives its own native windows directly through `AutomationCompositor` / `LiveChannel` (`rune_theme_codenomad::automation`) without opening a debugging port. It serves `developer.targets`, `developer.status`, `developer.execute`, `developer.restartScope`, and `developer.reconnect` through `packages/server-rs/src/automation/developer.rs`, cohabiting under `automation-bridges/`.
- Each window long-polls `/api/native-developer/channel?window=<runId>` on its own PC's desktop server and on every other computer's server it is connected to, over that connection's own transport: the local relay for a saved server, or a direct paired HTTPS connection (`platform/automation/http_channel.rs`, `crates/codenomad-client/src/native_developer.rs`). The local listener requires a signed-in session and the remote gate a paired device. Remote attachments add `computer=<name>`, share the scope `rune:remote` and a `runId` per process. They cover the selected server, the home server and each open project tab's server, except those waiting for a sign-in, and stay while a server is unreachable. When a connection to the same server is replaced, the old one finishes its current poll and runs the command it returns; replies use the current connection. A server that refuses the route is asked again at most every ten seconds.
- `packages/server-rs/src/automation/developer/windows.rs` keeps one channel per `runId` (queue, liveness and pending commands). `developer.targets` merges every attached window, the server PC's own first; rows from another computer carry `remote: true` and `computer`, and its inspections name that computer. A command goes to the window whose `runId` it names. Without an explicit choice, a window on the tab [the last message came from](#following-the-user) comes first, then any window of the server's PC wins over a remote one, whatever its presence; equally ranked windows of different runs return `ambiguous-target`. Commands carry their remaining time (`timeoutMs`), so clocks may differ between computers. A reply upload may use all of it; if it fails or exceeds 16 MiB, the window posts a short error instead.
- Rune registers `main`, Settings (`settings`) and Developer Tools (`developer-tools`) when ready and removes each on close (`platform/automation/windows.rs`). Each row carries an exact target identifier, a title in the opening locale and `state: "open"`. Hiding or minimizing a window keeps the same incarnation; reopening after close issues a new one. On Wayland, a hidden Settings window whose native surface Rune has destroyed is unavailable until it is shown again. The native default is `main`, also the target for relaunch. Inspect an exact target before using its refs or taking a screenshot; an explicit target on the Rust bridge must match the inspection receipt for those operations.
- Rune services window automation on the window thread's app wake, including when the OS withholds redraws (`SNAPSHOT_WAIT_TIMEOUT = 600 ms`, `COVERED_DRAW_RETRY_BUDGET = 1500 ms`, `LIVE_ACTION_TIMEOUT = 2500 ms`, `SCREENSHOT_TIMEOUT = 10 s`). Inspection and gestures use the window's live layout; captures render that layout at the last nonzero size and scale. Inspection preserves native focus. Automated gestures run the same application commands and confirmations as user input, including window controls and opening Settings. After opening Settings, use `inspect({targets:true})` then `inspect({target})` for the `settings` window; select `main` again after closing. Pointer actions respect overlays. OS popup menus and file dialogs require a native presenter.
- Runtime diagnostics retain the latest 32 entries in memory (512 characters per entry in `platform/automation/mod.rs`), exposed via `developer.status` and `codenomad.inspect`.
- `codenomad.act({ action: "restart" })` relaunches the inspected executable and config source through native graceful shutdown (`packages/rune-app/src/platform/automation/restart.rs`, `packages/server-rs/src/automation/developer/restart.rs`). It carries `RUNE_AUTOMATION_PROFILE` for an unpinned profile and clears that variable for a pinned profile, which uses ordinary profile selection. The bridge verifies the inspection pin and sends its `runId`, `nativeIdentity`, `windowId`, `windowInstance` and fresh UUID v4 `restartId` to `developer.restartScope`. `developer.reconnect` asks the new registration, and the inspected one since a remote window restarts without its server, for the one-shot handoff (`--codenomad-automation-relaunch` / `CODENOMAD_AUTOMATION_RELAUNCH`, 190-second receipt lifetime) and issues a fresh inspection pin. Transport uncertainty permits read-only reconnection; never resend the restart.
- Actions, ref expansions, screenshots and restart require the exact receipt from a successful inspection in the invoking session (`packages/server-rs/src/automation/developer/pins.rs`). A server that is a child of its window (`CODENOMAD_NATIVE_PARENT=1`) stops with it: there a restart through the server ends with a closed connection instead of the new inspection.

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

Native remote previews pass a logical address with their registration and run in restricted mode (`active_restricted` in `packages/rune-app/src/preview/host_common.rs`). On desktop engines restricted mode keeps the ordinary preview browser policy for context menus, clipboard, link dragging, status bar, link previews and developer tools. Printing and page dialogs also keep their ordinary preview policy on engines that support them. A content address that reaches a context menu, the clipboard or a printout only loads from this machine while its capability lives. See [Preview permissions](#preview-permissions) for each engine's permission behavior. On desktop engines, a site can open a [sign-in window](#preserving-a-live-form-across-windows) through a user gesture and automatic JavaScript popups stay disabled in restricted previews; on macOS and Linux, a popup without a document title names the project's logical origin for relayed pages. The Android and iOS apps open [sign-in windows](#sign-in-windows-on-android-and-ios) in restricted previews too. Downloads follow the ordinary desktop preview policy; the Android and iOS apps suppress downloads in restricted previews. Agent snapshots and supported page operations stay available through the hold-scoped channel. Agent diagnostics are available only on Windows WebView2 (`crates/codenomad-desktop-webview/src/windows_impl.rs`, `linux_impl.rs`, `apple_impl/`).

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

Paired remote browsers (Remote Control or [direct HTTPS](REMOTE_ACCESS_ADMISSION.md#direct-https-devices),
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

## Design constraints

Execution re-reads session ownership through the shared connection and validated worktree inventory; never let a caller-provided location or session ID alone grant access.

Native/HTTP deadlines bound developer automation tools, so dispatched work continues until its deadline after turn interruption. OpenCode's browser tools cancel through the attachment instead.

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
reports the unavailable view; the [offline HTML reader](FILES_PANEL.md)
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
- `ViewKind::WebPreview` (`browser/shared-v1`) and `ViewKind::SideCar` (`sidecars/shared-v1`) use separate stores scoped to the `(profile, configIdentity)` pair on Windows/Linux and on macOS with WebKit's identified-store API (macOS 14+; `crates/codenomad-desktop-webview/src/storage.rs`). Without that API, previews use WebKit's default persistent store and SideCars use a nonpersistent store (`crates/codenomad-desktop-webview/src/apple_impl/support.rs`). iOS uses the same identified stores for one application profile (iOS 17+) and the same fallbacks.
- On iOS, `apple_impl/ios.rs` finds the window through `UIApplication` (Rune gives no window handle there) and adds the web view above Rune's view; `apple_impl/web_view.rs` declares `WKWebView`, which `objc2-web-kit` binds for macOS only. Swiping from an edge goes back or forward. An unrestricted page gets JavaScript dialogs; a restricted one has them cancelled and has no long-press menu. Seeded SideCar cookies are deleted on close. A content process ended by the system reloads its page; a view left without a page shows the preview's error, and the next link, address or Reload builds a new one (`close_failed_view` in `packages/rune-app/src/preview/host_common.rs`). The pinned-TLS bridge takes its loopback port back after a suspension (`crates/codenomad-client/src/previews/pinned.rs`), and `scripts/rune/bundle-ios.sh` excepts `127.0.0.1` from App Transport Security for the bridge (iOS 17+; iOS 16 allows cleartext to IP addresses by default).
- Rune's Web preview (`packages/rune-app/src/preview/web.rs`, `web/bridge.rs`) accepts messages only from the active guest's window proxy, issued proxy path and expected origin (`null` on the application host or the exact `http://<capability>.preview.localhost:<port>` origin), restricting guest navigation with `frame-src`. Address and history retain logical site URLs.
- Native WebViews read Comment mode selections with a fixed main-frame program in an isolated world (`packages/rune-app/src/preview/comment.rs`, `crates/codenomad-desktop-webview/src/lib.rs`). For WebAssembly previews the proxy injects the comment handler into the guest page (`packages/server-rs/src/previews/rewrite.rs`, `packages/server-rs/src/previews/runtime.html`); Rune checks the active guest's window, expected origin, issued proxy base and current document ID before accepting its messages (`packages/rune-app/src/preview/web/bridge.rs`). Confirmed comments enter the current conversation's draft.
- [Conversation links](FILES_PANEL.md#where-a-link-opens) in installed apps use the tab's preview by default when available. Direct selects the thread's conversation before opening its preview. A loopback URL reaches the project's computer in the preview and the reader's device in an external browser.
- A preview page belongs to the tab it was opened in (`PreviewKey` in [`state.rs`](../packages/rune-app/src/preview/state.rs)): two tabs on one conversation each have their page, address, viewport and history, each with its own primary preview and direct child windows. A tab without a page starts at the conversation's last address. Closing a tab closes its pages and their child windows; deleting the conversation closes it in every tab of its server.

### Which pages a deleted conversation closes

Two servers can each list a conversation with the same ID. After
[cleanup succeeds](SESSION_RECOVERY.md#blank-session-cleanup), the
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
   [own addresses](#pages-loaded-by-another-computer) navigate the primary view in place. Use the returned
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
The [offline reader](FILES_PANEL.md) can render the draft again locally.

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

## Focused Validation

- Rune automation bridge: unit and offscreen tests in `packages/rune-app/src/platform/automation/tests.rs`, `driver_tests.rs`, and `offscreen_tests.rs`.
- Rune preview and viewport picker: unit tests in `packages/rune-app/src/preview/tests.rs`.
- Rust server automation and native browser holds: tests in `packages/server-rs/src/native_browser/tests.rs`, `packages/server-rs/src/automation/`, and `packages/server-rs/src/previews/ssh/tests.rs`.
- For Web preview history, compare [Back followed by a save or reload](RUNE_WEB.md#web-preview-iframe-navigation-after-back) with the [Chromium checks](TEST_CONVENTIONS.md#diagnosing-a-chromium-preview-failure).
- WebView storage and policy: unit tests in `crates/codenomad-desktop-webview/src/storage.rs` and `policy.rs`.

## Agent conventions

- Live open/restore/navigation resolves the owning backend before HTTP. Follow the [remote preview transport contract](#remote-preview-content-transport) for capability cleanup and revocation.
- Hide native child WebViews whenever a modal, floating drawer, or overlay occludes the preview slot (`occludes_preview` in `packages/rune-app/src/shell/shortcuts.rs`).
- Native session previews share cookies and site storage across sessions and projects in their [platform preview store](#rune-embedded-view-contract). Iframe fallbacks keep their sandbox; never grant guests native capabilities.
- Never accept caller-supplied protocol names in the preview or desktop automation channels. Admit caller-supplied JavaScript only through the session preview's typed `evaluate` action. Keep `codenomad.inspect` / `codenomad.act` confined to in-window controls and explicit receipts.
