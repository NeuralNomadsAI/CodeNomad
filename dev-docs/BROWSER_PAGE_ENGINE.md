# Browser page engine and remote transport

Part of [BROWSER_AUTOMATION.md](BROWSER_AUTOMATION.md).

| Sub-guide | Topics |
|---|---|
| [BROWSER_REMOTE_PREVIEW.md](BROWSER_REMOTE_PREVIEW.md) | Remote preview content transport, pages loaded by another computer, and remote-client path capabilities |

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
