# Browser Automation

CodeNomad serves OpenCode's native browser tools (`tools.browser.*` and the built-in `browser` skill from `opencode.browser`) through the session's web preview in the desktop, Android and iOS apps, including while its conversation is in the background. The backend checks the daemon's version before attaching the tools; the minimum is OpenCode 2.6.7 (`packages/server-rs/src/native_browser/attachment.rs`, `packages/server-rs/src/opencode/admission.rs`).

Native automation instrumentation starts automatically. Do not configure a fixed CDP port or a manual WebView2 profile.

| Guide | Contents |
| --- | --- |
| [BROWSER_PAGE_ENGINE.md](BROWSER_PAGE_ENGINE.md) | Page engine, guarded preview channel, and DOM snapshots/actions |
| [BROWSER_REMOTE_PREVIEW.md](BROWSER_REMOTE_PREVIEW.md) | Remote preview content transport, pages loaded by another computer, and remote-client path capabilities |
| [BROWSER_NATIVE_HOSTS.md](BROWSER_NATIVE_HOSTS.md) | Native hosts (desktop WebView2/WKWebView/WebKitGTK, Android, iOS), live forms, permissions, and sign-in windows |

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
[Preserving a live form across windows](BROWSER_NATIVE_HOSTS.md#preserving-a-live-form-across-windows) for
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
- **Previews across computers.** Each device loads its own page. The preview button sends `openPage: true` with `POST /api/previews` (and the relay's `preview-capabilities`): the server probes the host's own window for the conversation and previews the page it shows, when that page is direct and answers within 2 seconds; otherwise the requested `url`. The answer's `targetUrl` names the page. Restoring a preview or changing tabs keeps the address of that device. `Tab::refresh` lists the available pages: that of the tab [the last message came from](#following-the-user) first, then the preview displayed in front of the user on whichever computer, then the window the agent used last, then the host's. A page the server's relay serves keeps one view without `evaluate` or selector waits (see [Pages loaded by another computer](BROWSER_REMOTE_PREVIEW.md#pages-loaded-by-another-computer)).
- A hold names the Rune preview channel (`X-CodeNomad-Preview-Channel: 1`) and is admitted from local UI requests and, over HTTPS, from paired devices: a phone's own window, or a saved server's conversation relayed by a paired server. The server refuses a hold without that header. Preview commands travel on hold channels only. The local gate checks the immediate peer is loopback and rejects a device cookie, `X-CodeNomad-Server-Request` or `Via` (`packages/server-rs/src/auth/mod.rs`). For channel polls and replies, the server checks the caller class, then resolves the channel by live hold UUID (`packages/server-rs/src/native_browser/channel.rs`, `packages/server-rs/src/native_browser/mod.rs`). Rune checks the owning window and exact backend binding before dispatching to the preview (`packages/rune-app/src/preview/native_browser_hold.rs`, `packages/rune-app/src/preview/native_browser_bridge/`).
- `packages/server-rs/src/native_browser/` (`mod.rs`, `attachment.rs`, `tab.rs`, `channel.rs`) keeps one attachment per session across holding views. The attachment of a session that ran or had a preview outlives its last hold, so OpenCode keeps listing the browser to it between two turns. It closes when its place is needed (16 attachments per server, the longest without a view first), when its projects close, after 45 seconds without any hold on the server, or when it ends for any reason (OpenCode closes it for a deleted or moved session); it is opened again only for a new hold. A command arriving without a hold waits up to 5 seconds for one, then is refused. The attachment requires a server-local Location for all browser operations, including reads: a native `location.workspaceID` is rejected before checkout ownership lookup. The server verifies ownership with `worktrees::ownership::resolve_checked` and rechecks it before every command. Probes name verified owners so only their project occurrences can serve the session. No tab owns the attachment: while one verified tab remains, it keeps its connection and the command in progress, and publishes the pages again. Internal `rpc.experimental.browser.control` events stay on the server bus. Cancellation and attachment closure abort the server-side command wait. Commands already dispatched to the native view may take effect.
- The server exposes the primary preview of every tab holding the conversation, each
  followed by its direct desktop child windows
  ([`tab.rs`](../packages/server-rs/src/native_browser/tab.rs),
  [`actions.rs`](../packages/server-rs/src/native_browser/tab/actions.rs); see
  [Preserving a live form across windows](BROWSER_NATIVE_HOSTS.md#preserving-a-live-form-across-windows)).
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

## Design constraints

Execution re-reads session ownership through the shared connection and validated worktree inventory; never let a caller-provided location or session ID alone grant access.

Native/HTTP deadlines bound developer automation tools, so dispatched work continues until its deadline after turn interruption. OpenCode's browser tools cancel through the attachment instead.

## Focused Validation

- Rune automation bridge: unit and offscreen tests in `packages/rune-app/src/platform/automation/tests.rs`, `driver_tests.rs`, and `offscreen_tests.rs`.
- Rune preview and viewport picker: unit tests in `packages/rune-app/src/preview/tests.rs`.
- Rust server automation and native browser holds: tests in `packages/server-rs/src/native_browser/tests.rs`, `packages/server-rs/src/automation/`, and `packages/server-rs/src/previews/ssh/tests.rs`.
- For Web preview history, compare [Back followed by a save or reload](RUNE_WEB.md#web-preview-iframe-navigation-after-back) with the [Chromium checks](TEST_CONVENTIONS.md#diagnosing-a-chromium-preview-failure).
- WebView storage and policy: unit tests in `crates/codenomad-desktop-webview/src/storage.rs` and `policy.rs`.

## Agent conventions

- Live open/restore/navigation resolves the owning backend before HTTP. Follow the [remote preview transport contract](BROWSER_REMOTE_PREVIEW.md#remote-preview-content-transport) for capability cleanup and revocation.
- Hide native child WebViews whenever a modal, floating drawer, or overlay occludes the preview slot (`occludes_preview` in `packages/rune-app/src/shell/shortcuts.rs`).
- Native session previews share cookies and site storage across sessions and projects in their [platform preview store](BROWSER_NATIVE_HOSTS.md#rune-embedded-view-contract). Iframe fallbacks keep their sandbox; never grant guests native capabilities.
- Never accept caller-supplied protocol names in the preview or desktop automation channels. Admit caller-supplied JavaScript only through the session preview's typed `evaluate` action. Keep `codenomad.inspect` / `codenomad.act` confined to in-window controls and explicit receipts.
