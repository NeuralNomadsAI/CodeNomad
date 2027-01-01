# Rune in the Browser and on Mobile

## Shared contract

The client, state, and screens in `packages/rune-app` target desktop, browser (`wasm32-unknown-unknown`), Android and iOS. The mobile app uses the touch shell and a remote server (`packages/rune-app/build.rs`, `src/platform/`). The browser uses its origin and cookie store for asynchronous requests and EventSource (`crates/codenomad-client/src/{backend,stream_browser}.rs`).

`--ui-dir` selects the Rune WebAssembly bundle (`public/` beside the binary by default, or `Contents/Resources/public` inside a macOS `.app`). For [paired headless access](../docs/help/en/remote-control.md#headless-server-headless-server), start with `codenomad-rs serve --remote-control` and pair using the printed link. The OpenTunnel transport in `packages/server-rs/src/remote_control/` reuses the shared `default` profile (`$XDG_DATA_HOME/opentunnel` or `~/.local/share/opentunnel`) and forwards traffic to the local loopback HTTP ingress without the PROXY protocol. A paired device loads the HTML shell, WASM module, scripts, and fonts from the same origin as the API. The `/` entry guides devices without a session cookie through pairing. On the direct HTTPS listener, the origin must be admissible and the certificate verified by the device.

Desktop capabilities stay isolated behind platform adapters (`packages/rune-app/src/platform/`). Selecting a server folder retains an explicit path on the web. Local process launch belongs to the desktop host. Multi-window, file, notification, and clipboard features report their available capabilities before presenting controls.

The pairing page (`scripts/rune/bundle-web.mjs`) embeds the generated theme and strings for every app locale and removes the one-time code from the URL fragment before exchange. On stream loss, the browser checks [device access](REMOTE_ACCESS_ADMISSION.md#admission) and keeps the open document and draft through [pairing recovery](#the-pairing-dialog-appears-after-pairing-in-another-tab).

Host the Rune web bundle on a dedicated origin so browser storage and service-worker scopes stay isolated from other web applications. Before importing `./app.js`, `scripts/rune/web-bootstrap.mjs` (`boot.js`) performs a bounded service-worker self-heal derived from its bundle scope (`new URL('./', import.meta.url).href`): it unregisters only registrations whose absolute `scope` equals that bundle scope and whose worker slots (`active`, `waiting`, `installing`) all resolve to `<scope>sw.js` (excluding any entries in `OWN_SERVICE_WORKERS`). A lingering `<scope>sw.js` `controller` also triggers recovery when no non-legacy registration occupies that scope, lacks a valid absolute `scope`, or references `<scope>sw.js`. When healing with no owned worker registered, it deletes only Workbox's scope-qualified precache entry (`workbox-precache-v2-<scope>`) and reloads at most once per tab behind the `codenomadRuneSwHeal` `sessionStorage` guard. Third-party workers, sibling-path registrations and caches, registrations with missing, malformed, mismatched, or mixed worker slots, and unscoped generic caches (such as `asset-cache` or bare `workbox-precache-v2`) stay untouched. `scripts/rune/web-sw-self-heal.test.mjs` and `scripts/rune/bundle-web.test.mjs` verify this contract across dedicated and shared-origin scenarios.

The session list publishes the first page for the opened directory and follows declared worktree cursors (`packages/rune-app/src/workspace/state/catalogue.rs`, `shell/sidebar/`). Collection and results belong to the project tab. A pagination error leaves loaded rows visible; use **Retry** to recover the failed page. An explicit refresh starts from the first page. Search reads the same folders independently of displayed pages and cancels on project or query change.

After a stream drop, [recover the same conversation](#the-server-restarts-while-session-search-is-open) and preserve the open document and draft. Reload the ordinary session catalogue even while search is open. Never replay a pending mutation as part of recovery.

**Settings → General** writes host contrast, with **Auto** following `prefers-contrast: more` (`packages/rune-app/src/settings/web_contrast.rs`). **Providers** reads the captured project's catalogue even without an open conversation and cancels on invalidation before refreshing the same project. `bun packages/rune-app/fixtures/providers-web-fixture.mjs target/rune-web-connected` exercises Providers and verifies saving contrast from **On** to **Off** in Chromium against a built WASM bundle.

**Stats** reads the OpenCode service cache and aggregate through the project's backend in the browser's time zone. Hiding the document cancels reads and pending requests; returning to the foreground revalidates. Activity counts stay readable in the accessibility mirror. `bun packages/rune-app/fixtures/providers-web-fixture.mjs target/rune-web-connected --stats` exercises Stats.

**Right-panel scripts** run in Rune Web through PsychoScript (`codenomad-panel-script`), sharing the same right-panel tabs, activation toggles in **Customize right panel**, `@codenomad` host calls and `session.context` updates as desktop apps (floating detached windows and direct loopback viewport streams stay desktop-only). `bun packages/rune-app/fixtures/panel-scripts-web-fixture.mjs target/rune-web-connected` verifies `.tsx` rendering, `formatTime`, `session.context`, `preferences.set` and activation toggling in Chromium.

## Reading position after reloading the tab

With **Restore previous state** on, the [browser store](../packages/rune-app/src/platform/storage/web.rs)
keeps positions in this tab's `sessionStorage`. The [transcript cache](../packages/rune-app/src/chat/session_cache/disk.rs)
saves the message ID, offset and picture dimensions for up to twelve recent
conversations, scoped to the server and folder. The server supplies the text.
Clearing startup state or turning restoration off removes the positions.
If a draft or startup write runs out of space, the store drops the positions
and retries that write once.

On `pagehide`, [Rune’s quit callback](../packages/rune-app/src/lifecycle.rs)
saves a last scroll that is still waiting for the view to settle. This also
runs for a cached page, so it leaves the workspace open. Only the browser
store handles departure and the release of server records.

Scroll up in a long conversation and reload the tab as soon as the text moves.
Check the first `session-history/window` request for `around` and the saved
message ID. Compare that message's position on screen before and after reload.
If the message is gone, expect a second read for `latest`. Open the same
conversation in a separate tab and verify that scrolling there leaves the
first tab's position intact.

## Web preview iframe navigation after Back

The [view store](../packages/rune-app/src/preview/native_browser_views.rs)
keeps each preview's wrapper, guest and message listener together. Switching
between two forms must leave both documents loaded. Close one and check
that only its frames disappear. The wrapper hides the inactive guest;
the [guest runtime](../packages/server-rs/src/previews/runtime.html)
keeps it from taking focus and pauses the foreground animation. Independent
updates from a timer or new data use a separate queue. If the browser
delivers a second tick, run both update batches together and leave the
animation paused. Timers, network requests and the browser's own queues
remain under browser and site control. Verify that scrolling past a root
styled `height: 100%` leaves the visible page active.

`history.go()` traverses the browser's joint history. Even a nested frame
can leave steps behind after its preview closes. With several previews,
the toolbar uses the selected page's URL journal, which can reload that page.
[FrameSteps](../packages/rune-app/src/preview/bridge/steps.rs) allows native
traversal for a single preview between entries observed since the last frame
closed. Visit a link in a nested frame, close its preview, then go back in
the other preview: one click must move the remaining page.

After Back, a new visit can replace the forward branch without changing the
history length. A reload can leave that same length and keep the branch.
To distinguish them, trace two signals from
[`runtime.html`](../packages/server-rs/src/previews/runtime.html):

1. A trusted, eligible link click or form submission calls `willVisit`
   during capture. It signals the port established at load and posts
   `codenomad-preview-visit-intent` to the parent.
2. The incoming document reports its `documentID`, `entryID`, `historyLength`
   and whether the navigation timing entry identifies a reload.

[`FrameBridge`](../packages/rune-app/src/preview/web/bridge.rs) accepts a visit
hint from either channel for 30 seconds. When the document changes and the
length stays equal, it maps `Load` to `SameLengthLoad` on a reload or without
a fresh hint. [`BrowserHistory::record_frame`](../crates/codenomad-client/src/previews.rs)
first looks for an existing entry key. With a new key and a keyed current
entry, `Load` pushes and truncates forward history; `SameLengthLoad` replaces
the current slot.

- **`#save` vs `#save-link`**: capture-phase `submit` (`#save`) and `click`
  (`#save-link`, where `anchor.target` ignores `<base target="_blank">`) emit both
  visit messages before `preventDefault()`, `POST`, and `location.assign("next")`.
  The new load reports `reload: false`, stays `Load`, and Back restores `"current"`.
- **Cancel then reload (`#link`, `#cancel`)**: capture-phase `willVisit` arms
  `visit_intent`, then `location.reload()` reports `reload: true`, forcing
  `SameLengthLoad` so Forward keeps `"next"`.

Compare the [Chromium fixture](../packages/server-rs/src/previews/runtime.test.mjs)
with the [Rust history tests](../packages/rune-app/src/preview/bridge.rs).
The former observes guest messages and browser state through a stub wrapper;
the latter supply history actions directly. At the boundary, a delayed
`location.assign()` can outlive the hint and a `location.replace()` after
a cancelled click can consume it. Check the elapsed time for equal-length loads.

## Qualification risks

The root [`Cargo.toml`](../Cargo.toml) pins Rune. Qualify browser adapters on their actual targets; keep simulated runs and physical-device observations separate.

| Risk | Inspected Rune mechanism | Required qualification |
| --- | --- | --- |
| Mobile keyboard and IME | Rune's browser text bridge and `packages/rune-app/src/composer/` | Android and iOS phones: focus, keyboard open/close, IME composition, autocorrect, draft and selection preservation |
| Accessibility | Rune's browser accessibility mirror and the application's localized roles and live regions | Traversal, reading order, focus, roles, states, streaming announcements, and permission requests with a screen reader |
| Phone usable viewport | Rune's `Cx` viewport and keyboard metrics (`visible_viewport`, `unoccluded_viewport_size`, `keyboard_inset`, `keyboard_resizes_viewport`); the generated HTML requests `interactive-widget=resizes-content` | Portrait and landscape, open keyboard, browser bar, safe area, zoom and resize |
| Touch scrolling | Rune pointer adapters and `packages/rune-app/src/chat/` transcript scrolling | Streaming reads, inertia, selection, jump-to-bottom and anchor-preserving pagination |
| Load time and transfer size | WebAssembly target and asynchronous graphics initialization | Raw and compressed byte sizes per asset, throttled network, cold/warm start, first useful paint |
| Performance and power | Single-threaded web loop with demand-driven rendering | Physical phone: frame times, streaming responsiveness, memory, thermals, and battery drain over a representative session |
| Host capabilities | Rune web adapter and CodeNomad platform boundary | Capability flags, navigation, and actionable errors for unavailable desktop actions |

Isolate Rune defects in a minimal scene before filing upstream. Keep application fixes with the owning CodeNomad module.

Project tabs expose separate selection and close controls. Shared action menus explicitly supply a menu role (`crates/rune-theme-codenomad/src/action_menu/surface.rs`). Keyboard interaction routes through Rune's focus handling; mirror buttons supply assistive activation. Exercise both paths.

On touch layouts, fixed project-bar controls use 44 × 44 CSS px targets (`crates/rune-theme-codenomad/src/tabs/actions.rs`). `crates/rune-theme-codenomad/src/tabs/tests.rs` exercises pointer click, keyboard focus, Enter/Space activation, and separate touch-bar action dispatch.

## Reproducible verification

`bun packages/rune-app/fixtures/launcher-fixture.mjs --web` checks cookie sign-in, two session pages, exact history and unauthenticated refusal against a private Rust server and simulated OpenCode. Run the same command with `--web-mobile` for mobile tab-bar controls, IME input, resize, SSE recovery and draft preservation across re-pairing. The paired-browser smoke also checks that the HTTPS launcher and pairing recovery keep the hidden password proxy out of the accessibility tree and Tab order (`scripts/rune/web-live.mjs`).

### The server restarts while session search is open

In the [mobile Web fixture](../scripts/rune/web-live.mjs) (`phone-dpr1-control`), leave a draft in
`ses_existing` and search for `Another session`. [`restartWeb`](../packages/rune-app/fixtures/launcher-fixture.mjs)
restarts the server at the same HTTPS address, checks `serverId` and opens
the same folder independently. Keep that workspace ID as `witness`.

1. **Check the old ID.** After a connection loss and a failed history read,
   the [reader](../crates/codenomad-client/src/recovery/reader/sync.rs)
   emits `WorkspaceMissing` only on confirmed absence. Compare the three
   [inventory responses](../crates/codenomad-client/src/catalog_tests/workspace_lifecycle.rs):
   a `401` leaves the old ID's presence unknown, a `200` containing it
   confirms its presence, and a `200` listing only a different ID for the same folder
   confirms the old occurrence is gone.
2. **Follow the new ID.** The [launcher](../packages/rune-app/src/launcher/reopen.rs)
   rechecks the server identity and the old ID's absence. It opens the saved
   folder, verifies the returned path and new ID, then binds the saved session.
   If the new workspace stopped while
   the reply was pending, [reply handling](../packages/rune-app/src/launcher/reply.rs)
   enters `RestoreFailed` before adoption. The desktop and mobile apps show
   **Retry** instead, and [open the saved folder again](../packages/rune-app/src/launcher/projects.rs)
   (`reopen_missing`) when it is chosen.
3. **Check both views.** While search stays open, the history request for
   `ses_existing` must use the tab's one new workspace ID. The inventory
   must still contain `witness` separately. Close search and look for both
   `Existing history` and `Linked checkout next page`. In the conversation,
   check `Mobile Rust restart history`, the original URL and the unsent draft.

### The pairing dialog appears after pairing in another tab

The original tab can receive a status response issued before the second
tab paired. Check the order of the two `GET /api/auth/status` responses
in the [mobile Web fixture](../scripts/rune/web-live.mjs) (`--web-mobile`,
`phone-dpr1-control`).

1. Revoke the device and hold the first response. [`start_check`](../packages/rune-app/src/platform/pairing.rs)
   already listens for focus and visibility changes. Pair in the second
   tab and return to the first. If headless Chromium emits neither signal,
   the fixture dispatches `focus`. [`request_recheck`](../packages/rune-app/src/platform/pairing_state.rs)
   queues one follow-up while the first request is in flight.
2. Release the stale response: `authenticated: false`, `pairingRequired: true`.
   The dialog opens and `poll` starts the queued check. If the first response
   already confirms authentication, `settle` cancels the redundant check.
3. Release the fresh response. [`authenticated: true`](../crates/codenomad-client/src/http/url.rs)
   clears the dialog. The fixture blocks the event stream until this point
   to show that returning to the tab can trigger recovery on its own.

If the dialog closes but history stays stale, check `retry_pending` in
`poll`. Reconnection can wait for the observed workspace tab to become
active and for pending composer or launcher work to finish. In the fixture,
`verifyRecovery` checks one new `EventSource`, the latest history for
`ses_existing`, the original URL and the unchanged draft.

### A tap on Latest misses after scrolling to the first message

Follow `ses_existing` in the [mobile Web scenario](../scripts/rune/web-live.mjs)
with `--web-mobile`. Watch `target.kind` in each [history request](../crates/codenomad-client/src/backend/window.rs)
to `POST /api/workspaces/{id}/session-history/window` for that session.

1. **During reconnection**, tapping **Scroll to first message** produces
   neither `oldest` nor `before`. The [reader test](../packages/rune-app/src/chat/reader/reconnect_tests.rs)
   shows why: the connection can be ready while the history refresh is
   pending. If the first message is already loaded, the reader can still
   [scroll locally](../packages/rune-app/src/chat/reader/pages.rs).
2. **After recovery**, tap the enabled button. For `oldest`, expect HTTP
   `200`, `status: "window"` and `message-00000` first. `Mobile history row 0`
   can appear while the transcript is still moving.
3. **Before tapping Latest**, wait for the first button to disappear.
   [`scroll_button_visibility`](../packages/rune-app/src/timeline/view.rs)
   removes it at the top. The [floating row](../crates/rune-theme-codenomad/src/transcript/messages.rs)
   centers the remaining button, so measure its bounds again. Expect
   HTTP `200` for `latest` and `Mobile recovered history` on screen.

This sequence exercises the floating buttons. The [timeline corner](../crates/rune-theme-codenomad/src/primitives.rs)
keeps both buttons mounted. A [reader already at the live end](../packages/rune-app/src/chat/reader/lifecycle.rs)
can also return to the bottom without a network read.

### Why does a panel test request the GitHub repository?

[`Launcher::new`](../packages/rune-app/src/launcher/mod.rs) starts the
Home star count before the user selects a project. On Web,
[`GithubStars::start`](../packages/rune-app/src/launcher/github_stars.rs)
reads `codenomad:github:stars` from local storage and starts a background
GET. A `403` leaves the previous count in place. A successful response
with `{"stargazers_count": 0}` replaces it with zero. With no count,
the [launcher tooltip](../packages/rune-app/src/launcher/view.rs) shows
only the label. For `12500` the English caption reads `12.5K` and the
tooltip includes `12,500`.

If a browser run reports a GitHub error, check the request URL and the
order of setup in the [panel fixture](../packages/rune-app/fixtures/panel-scripts-web-fixture.mjs).
It registers [`routeGithubStars`](../scripts/rune/web-workspace-policy.mjs)
before `page.goto`. Only `GET https://api.github.com/repos/NeuralNomadsAI/CodeNomad`
receives the local count from this handler. Its `Access-Control-Allow-Origin`
matches the fixture origin, including the port. The fixture still collects
page exceptions and console errors and requires an empty error list.

### Did Tab leave the floating Files drawer?

Run the [launcher fixture](../packages/rune-app/fixtures/launcher-fixture.mjs)
with `--web-mobile-drawers`. In the 390 × 844 phone case, open the worktree
picker. The first **Escape** closes the picker, the second closes the
drawer. **Enter** reopens the drawer from its toggle.

Follow `activeDescendant` in the [browser scenario](../scripts/rune/web-mobile-drawers.mjs)
as you press **Tab**. When the [Files search field](../packages/rune-app/src/files/view/content_search.rs)
gets focus, the browser exposes `input[type="search"]` outside Rune's
accessibility mirror. `isOwnedFilesSearchInput` checks both places:

- In the right panel, **Files** is selected. Its region contains one
  search landmark with the localized label for `files.contentSearch.ariaLabel`
  and at most one matching mirror textbox before the mirror settles.
- Across the page, exactly one `searchbox` has that accessible name,
  and the focused native search input is that control.
- When one matching mirror textbox is still mounted inside that search
  landmark, the check waits up to `FILES_SEARCH_MIRROR_SYNC_MS` (1,200 ms,
  covering the mirror's coalescing and scroll-deferral cycle) for it to
  detach, then re-verifies the selected tab, unique search landmark,
  unique focused `searchbox` and zero matching mirror textboxes. A
  persistent textbox, wrong focus or duplicate control fails the check.

Tab cycles through the drawer and panel toggles back to the left toggle.
[`panel_keys`](../packages/rune-app/src/shell/mod.rs) consumes bare **F6**
while the drawer floats. Press **Shift+Tab** and inspect `phone.filesTabWrapped`
in `mobile-drawers-proof.json` for the control reached inside the panel.
Compare the [native fixture](../packages/rune-app/src/shell/mobile_drawer_tests.rs):
from `sessions-panel-toggle`, **Shift+Tab** reaches the last Files control
and **Tab** returns to the toggle.

### Did the reading position move when the keyboard opened?

Run the [launcher fixture](../packages/rune-app/fixtures/launcher-fixture.mjs)
with `--web-keyboard-viewport`. The [Web driver](../scripts/rune/web-restore.mjs)
uses six touch-enabled Chromium profiles: 320, 360 and 390 CSS px on the
short edge, each in portrait and landscape. Each profile exercises a
permission in `ses_existing` and a question in `ses_another`.

Trace `keyboard-390-landscape` in the
[resize scenario](../scripts/rune/web-keyboard-viewport.mjs). The driver
changes the viewport from 844 × 390 to 844 × 245 and back.

1. **Establish the starting passage.** `scrollHistoryToTopOfStack` brings
   the outer stack back to the top. `wheelHistory` scrolls inside the
   conversation. The accessibility mirror can lag behind the canvas, so
   the driver tracks the first mounted paragraph and its relative position.
   It waits for that mark to stay stable for 450 ms before taking `anchor`.
2. **Compare like coordinates.** Open `keyboard-390-landscape-proof.json`
   after a successful run. Under `keyboard.permission` or `keyboard.question`,
   compare `anchor`, `shortMatched` and `matched`. The same paragraph must
   appear before, during and after the height change. Its `top` is relative to the history region,
   with at most 2 CSS px of drift from the starting offset on each check.
3. **Check the editor separately.** Across each resize the composer must
   retain focus, the multiline draft and the selected range and direction.
   The scenario also checks the partially filled interruption field, reveals
   the dock actions and Send within their bounds, and clicks the model picker.
   It clears the partial input before clicking **Deny** (`POST 200`) or
   cancelling the question (`DELETE 200`).

For Android emulator checks, `interactive-widget=resizes-content` lets
Gboard resize the layout viewport. See the [fixture limits](../scripts/rune/web-README.md)
for the distinction between emulated resizing and a phone's on-screen keyboard.

### Build the Web bundle

From the repository root, build and check for `wasm32-unknown-unknown`:

```powershell
rustup target add --toolchain 1.99.1 wasm32-unknown-unknown
cargo +1.99.1 build --locked --target wasm32-unknown-unknown -p codenomad-client -p rune-theme-codenomad
cargo +1.99.1 check --locked --target wasm32-unknown-unknown -p codenomad-rune-app
```

Install [`wasm-bindgen-cli` at the version locked in `Cargo.lock`](../BUILD.md#core-toolchain) and make it available on `PATH` or set `RUNE_WASM_BINDGEN` to its executable. Build a production bundle in the launcher fixture's default directory (`target/rune-web-connected`), keeping raw `app_bg.wasm` for the Providers and Stats fixture. For another output directory, set `RUNE_WEB_DIR` for the launcher and pass the directory to the Providers fixture.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $PWD.Path 'target'
bun install --frozen-lockfile --ignore-scripts
cargo +1.99.1 build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app
rustup run 1.99.1 bun scripts/rune/bundle-web.mjs --wasm "$env:CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm-dist/codenomad-rune.wasm" --out target/rune-web-connected
```

For the launcher fixture, build the debug backend at its default path or set `RUNE_SERVER_EXE` to an absolute executable path:

```powershell
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml --target-dir packages/server-rs/target
bun ./node_modules/playwright/cli.js install chromium
```

Set `CODENOMAD_BROWSER_PATH` to use an existing Chromium instead. On Windows and macOS, also run `cargo +1.99.1 build --locked -p codenomad-host-process --bin codenomad-fixture-job` or set `CODENOMAD_FIXTURE_JOB_EXE` to the built executable's absolute path.

`bun scripts/rune/web-loopback-links.mjs <bundle>` uses the `transcript-loopback` scene from a `test-support` bundle in mobile Chromium. Without a project connection, the browser opens the page. A long press offers **Open in browser** and **Copy link**. In a paired browser, check a remote `localhost` page with a tap and a mouse click separately. Rune delivers the tap to [the application](FILES_PANEL_READER.md#where-a-link-opens); the browser follows a hovered HTML link itself. Changing **Open links outside CodeNomad by default** leaves those destinations unchanged.
