# Cache and refresh conventions

## Common rules

Separate three decisions when a refresh races a user action:

| Decision | Evidence required | Example |
|---|---|---|
| What can stay visible? | Keep the last successful display during passive refresh while its owner remains valid. Preserve selection, open state, focus and actions by stable identity. | A [stale queue](SESSION_RECOVERY.md#why-can-a-queued-prompt-stay-visible-with-its-actions-disabled) still permits copying. A credential switch clears Usage. |
| Which result can replace it? | Match attachment, target and request generation. An obsolete request can release only its own busy state. A partial read proves absence only within verified coverage. | [Two Forms on different worktrees](SESSION_RECOVERY.md#pending-request-recovery-after-reconnect) can have different outcomes in one scan. |
| What can the user change? | Recheck ownership and transaction preconditions. A dependent read must see the confirmed mutation. Surface explicit failures and preserve a safe retry. | [Truncated status](FILES_PANEL.md#when-git-status-reaches-the-entry-limit) revokes an already prepared Git action. |

Share a read only across matching identities and authority. Coalesce
invalidations during that read into one follow-up. TTL expiry marks the
entry stale for its next demand.

**Shared writes.** [Preferences reattachment](SETTINGS_STATE_AND_DRAFTS.md#which-language-choice-survives-a-reconnect)
preserves a write barrier only for the same verified owner. Preferences and
conditional Missions writes also serialize against each other on `config/ui`.
If a Missions write invalidates the snapshot, publish a fresh read before
the next Preferences patch. Trace [admission](../packages/rune-app/src/settings/preferences/sync.rs)
and [document settlement](../packages/rune-app/src/settings/preferences/document/runtime.rs).

## Implementations and limits

| Area | Behavior | Implementation |
| --- | --- | --- |
| Secondary client reads | Two shared slots on WebAssembly, eight on native. Visible requests advance ahead of queued background work, yielding after four consecutive overtakes. One independent preview slot; waiting and loaded reads observe cancellation. | `packages/rune-app/src/platform/reads.rs` |
| Recent transcript | On native desktop, the warm cache retains settled sessions up to 120 rows and 4 MiB per session within a byte budget sized to ~1.5% of physical memory (clamped to 32–512 MiB) with no fixed session-count cap. Mobile keeps 12 sessions, 4 MiB/session and 24 MiB overall; WebAssembly keeps 12 sessions, 2 MiB/session and 8 MiB overall. A current history fence qualifies reuse of live entries. Native startup's separate prose-only display cache admits up to 12 sessions, 32 rows and 48 KiB per session; scoped disk entries and evicted disk stubs paint on click while a fresh point read verifies the saved identity and placement. The live window settles send authority. | `packages/rune-app/src/chat/session_cache.rs`, `packages/rune-app/src/chat/reader/` |
| Timeline | One outline scan lane, separate from transcript and previews. [First draw and reader state](SESSION_HISTORY_UI.md#markers-appear-before-the-outline-request) govern when checkpoint revalidation can start. The excerpt cache revalidates on demand. | `packages/rune-app/src/timeline/`; [navigation](SESSION_HISTORY_NAVIGATION.md) |
| Files and Git | Physical checkout snapshots and scoped invalidations; one in-flight request plus coalesced demand per read lane. Hiding or changing scope cancels obsolete reads. Local readers can stay demanded even with the panel hidden. | `packages/rune-app/src/files/`, `packages/rune-app/src/git/`; [Files panel](FILES_PANEL.md) |
| Worktree display and authority | Display freshness lasts 10 to 180 seconds, in proportion to the scan; lazy revalidation can serve the last good snapshot while scanning. Initial display reads and blocking invalidations await a current scan. [Placement, Git and Files](WORKTREE_FAMILY_TRANSACTIONS.md#why-does-a-checkout-lookup-wait-for-discovery) try native registrations when discovery is cold. Validated reads wait for current discovery data; explicit fresh callers join a fresh scan. Event reads keep their own entries and join or reuse a recent discovery scan. | `packages/server-rs/src/worktrees/inventory/cache.rs`, `packages/server-rs/src/worktrees/ownership/` |
| Status services | Background Shells and Automations read on visible demand, with dirty state for trailing invalidations. Automations also refresh around due times. The goal waits for a settled conversation display. Permissions uses confirmed readback for edits. | `packages/rune-app/src/shell/status_background_shells/`, `packages/rune-app/src/shell/status_automations/`, `packages/rune-app/src/shell/status_goal.rs`, `packages/rune-app/src/shell/status_permissions.rs` |
| [Live shell tool output](TEXT_DISPLAY_BOUNDS.md#the-shell-card-shows-only-the-command) | Expanded root running shell/bash cards with `metadata.shellID` and empty `metadata.output` read by cursor (~1 s cadence, 128 KiB pages, one flight per card) on the visible shared read lane with exponential backoff on transient errors. Stops silently on 404/405/501 and cancels on collapse, completion, session switch, stream loss or connection replacement. | `packages/rune-app/src/chat/tools/live_shell.rs` |
| Session model selection | Native model events trigger an authoritative session read. Refresh requests during a read or action coalesce into one follow-up. Only a reply from the current model generation can update the selection. | `crates/codenomad-client/src/recovery/transport/`, `packages/rune-app/src/agent/poll.rs`, `packages/rune-app/src/agent/session.rs` |
| Provider Usage | Reads on visible demand. A change in connection authority, selected directory, provider or model clears quota data and cancels the pending read. A failed read clears the displayed quota. | `packages/rune-app/src/shell/status_usage.rs` |
| Integration binding | The Integrations owner scopes detail reads to the current session and connection. Catalogue event hints coalesce over 300 ms with one trailing refresh; session epochs qualify binding and host-offer responses. | `packages/rune-app/src/settings/integrations/state.rs` |
| Agent tool links | The server holds one `client-mcp` WebSocket per linked folder and per name: `missions` on the open projects and their folders at work, `codenomad` ([direct, session search, help and memory](AGENT_MEMORY.md#native-tool)) on the same ones while Missions run, else only on folders at work in the last 30 minutes, a send or an opened conversation included. A linked folder stays loaded in OpenCode. | `packages/server-rs/src/tool_link.rs` |
| Browser attachments | The server holds one open `experimental.browser/attach` request per conversation, at most 16, [kept between turns](BROWSER_AUTOMATION.md). | `packages/server-rs/src/native_browser/` |
| Missions | The directory and selected detail use separate read lanes. Detail transfers keep a bounded logical read budget; activity and further pages follow their own demand. See [Missions](MISSIONS.md). | `packages/rune-app/src/missions/directory/`, `packages/rune-app/src/missions/detail/` |

The goal accepts a scoped native change snapshot in place, cancelling an older
read; an incomplete hint dirties the entry. Automations coalesces shell-exit
hints and can read again after 1.5 seconds if settlement output is still pending.
Keep those refreshes with the visible Status owner.

For Provider Usage, a same-directory `provider.updated` keeps the displayed
quota and coalesces one follow-up if a read is in flight. Credential updates
and switches, `integration.updated`, `config.updated` and `server.connected`
revoke quota authority and clear the display
(`crates/codenomad-client/src/stream/routing.rs`,
`crates/codenomad-client/src/provider_usage.rs`,
`packages/rune-app/src/shell/status_usage.rs`).

### Saving the first notification route

Enable History for Copy while `osNotificationsEnabled` is false. The
[checkbox](../packages/rune-app/src/settings/preferences/notifications.rs)
can show the pending choice immediately. Compare the first request in the
[Preferences fixture](../packages/rune-app/src/settings/preferences/tests/notifications.rs)
with the capabilities confirmed for that server:

- **With `settings-atomic-patches`.** `PATCH /api/storage/config/ui?conditional=atomic-v1`
  carries just `settings.notificationRouting.copy.history = true`.
  The [server](../packages/server-rs/src/settings/store.rs) reads the file
  under the write lock. If the table is absent, it [fills the other cells](../packages/server-rs/src/settings/patches.rs)
  from the current defaults. In the [server fixture](../packages/server-rs/src/settings/tests/transcript_defaults.rs),
  System stays off for updates and completed sessions. A later patch
  disabling Screen for Files preserves History for Copy.
- **Without it.** Before creating the table, Preferences requests
  `GET /api/storage/config/ui?authoritative=1`. If that returns 503,
  Retry reads again before sending a patch. When the fresh document still
  lacks the table, [`build_patch`](../packages/rune-app/src/settings/preferences/document/runtime/dispatch.rs)
  starts with [all ten rows](../packages/rune-app/src/settings/notification_routing.rs)
  and applies the edit. Once the table exists, later edits can send just
  the changed cells.

For an alert arriving during the save, follow
[the confirmed configuration](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#when-a-notification-waits-for-settings).

### A bulk Git action spans several requests

Select 280 short paths and stage them. In the
[batching fixture](../crates/codenomad-client/src/git/tests.rs),
`path_batches` splits those names into 256 and 24, preserving order.
The [client](../crates/codenomad-client/src/git/mutations.rs) also caps each
batch at 16,000 bytes of path names. Long names can force an earlier split.

The [server](../packages/server-rs/src/git/mod.rs) validates the checkout and
paths for each request. When investigating a partial result, distinguish
these two boundaries:

- **Inside one unstage request**, [Git command batches](../packages/server-rs/src/git/unstage.rs)
  contribute to a single index publication. The
  [server fixture](../packages/server-rs/src/git/tests/status_and_staging.rs)
  exercises 320 paths.
- **Across HTTP requests**, [`git_move_paths`](../crates/codenomad-client/src/git/mutations.rs)
  waits for each [acknowledgement](../crates/codenomad-client/src/git/wire.rs)
  before sending the next batch. If the second request fails, the first
  batch may already be visible in the index. The client stops at the error.

Trace [`settle_mutation`](../packages/rune-app/src/git/settle.rs) on both
success and failure. It invalidates the index and history and flags Files
for refresh. Check the [new inventory](FILES_PANEL.md#when-git-status-reaches-the-entry-limit)
before deciding which paths still need action. Never replay the whole
selection automatically after losing a response.

### Client-state capture checkpoints

Rune's window snapshot waits for 250 ms of quiet. Explicit flush captures the
live eligible state. Native file drafts save independently with a 250 ms
debounce capped at two seconds from the first dirty change when the writer is
free. An in-flight save or a write error awaiting retry defers the next write.
The WebAssembly branch attempts eligible file-draft persistence when polled.
Failed writes leave the data available for recovery.
See `packages/rune-app/src/workspace/persistence.rs` and
`packages/rune-app/src/workspace/save_snapshot.rs`.

### Stats restoration and native cost

The [Stats cache](../packages/server-rs/src/usage/cache.rs) stores service-wide
metrics and period choices in `state.ui.serviceUsage`. The owner hash binds host, authenticated channel
and opened folder for period selection; restoring metrics also requires the
authenticated native discovery identity. Period and timezone qualify the
snapshot; malformed or oversized entries are misses.

The client attaches a late discovery identity only to a snapshot with the
same owner and live connection token. A conflicting owner or identity
invalidates the display; a token change also invalidates a snapshot whose
discovery identity is still unknown (`crates/codenomad-client/src/settings/stats.rs`).

When both `scope` and `tools` are omitted, the
[handler](../packages/server-rs/src/usage/mod.rs) requests native `session.stats`
with `tools: none`. [Filtered reads](SETTINGS_STATS_NOTIFICATIONS_UPDATES.md#reading-project-stats-without-changing-the-saved-period)
bypass period selection and cache publication.

For unfiltered reads the handler assigns receipt order before connection
acquisition and uses a bounded 64-entry
frontier. Up to 32 optional publications can resolve identity within its
ten-second discovery deadline and save only while their connection, workspace
and receipt remain current. The live response can finish before that save.
Rune's Stats owner reads on demand and coalesces terminal activity on a
five-second cooldown (`packages/rune-app/src/settings/stats.rs`).

### Event relay ordering and recovery

Close workspace B while workspace A has a delivery (`E1`) blocked on
linked-worktree ownership verification, leaving only A open. Later events for A
on that session (`E2`, `E3`) wait behind `E1` and drain as `E1`, `E2`, `E3`.
Once that delivery queue empties, `E4` switches back to inline delivery on the
root lane ([concurrent delivery](../packages/server-rs/src/events/bridge/tests/lanes_load.rs)).

The [bridge](../packages/server-rs/src/events/bridge/mod.rs) keys root FIFO
lanes with [`lane`](../packages/server-rs/src/events/bridge/routes.rs) by
session (including moves, deletes and `form.created`), then PTY, Shell or Form
ID, or envelope Location (`directory` and `workspaceID`).
[`enqueue_root_with_raw`](../packages/server-rs/src/events/bridge/lanes.rs)
marks `session.moved` and `session.deleted` placement changes at ingress
([routing](../packages/server-rs/src/events/bridge/tests/routing.rs)).
[`route_with_raw`](../packages/server-rs/src/events/bridge/delivery.rs)
snapshots live `store.workspaces` under one lock; multiple workspaces fan out
onto `deliver:<workspace_id>:<lane_key>` queues, incrementing `deliver_lanes`.

[`App::remove`](../packages/server-rs/src/workspaces.rs) wakes
`workspace_closed`, pruning closed recipients and resync timers
([close tests](../packages/server-rs/src/events/bridge/routes/close_tests.rs)).
With one workspace left, `route_with_raw` calls `enqueue_deliver_if_active`.
While `deliver:<workspace_id>:<lane_key>` stays in `queues` (including while
its last job runs), new arrivals queue behind it. When `Lanes::drain` next sees
it empty, it removes the key and decrements `deliver_lanes`, restoring inline
delivery.

Compare the opposite orders before tracing client rendering ([streaming text](STREAMING.md)):

- **Single workspace from the start:** 16 concurrent sessions (320 events:
  locationless deltas plus unique `permission.asked`, `session.text.ended` and
  `session.execution.succeeded`) run inline with `active_deliver_lanes() == 0`,
  strict order, zero loss and one emission per action ([concurrent delivery](../packages/server-rs/src/events/bridge/tests/lanes_load.rs)).
- **Closing the active target:** closing during location lookup omits the
  workspace from the snapshot; closing during ownership lookup drops the stale
  delivery at `workspace_live_in_store` (`id`, `path`, `location`, `created_at`,
  generation, endpoint) while siblings keep delivering
  ([ownership and close](../packages/server-rs/src/events/bridge/tests/owner_and_move.rs)).
  A resync before pruning falls back to open workspaces ([regression events](../packages/server-rs/src/events/bridge/tests/regression_events.rs)).

Ownership answers from the filesystem before the registered-only scan
([placement](WORKTREE_SESSION_PLACEMENT.md)), fenced by worktree
invalidations and source/recipient lifetime ([OpenCode compatibility](OPENCODE_COMPATIBILITY.md)
covers fallbacks, retries and backoff). `server.connected` carries an opaque
daemon token that survives verified same-source reconnects and rotates on
replacement, clearing remembered recipients. Routing limits are 2,048 jobs,
32 MiB retained across wire text and decoded `Value` under one `BytesLease`,
and 60 seconds including queue time (`run_before_deadline`). Rejecting a job
(admission, fan-out or `enqueue_deliver_if_active`) or timing out cancels
`lanes.failed`, drops buffered frames ([reconnect backlog](../packages/server-rs/src/events/bridge/tests/reconnect.rs)),
publishes an `error` status and reopens `/api/event` on the same daemon
connection ([regression events](../packages/server-rs/src/events/bridge/tests/regression_events.rs)).

[`events/hub.rs`](../packages/server-rs/src/events/hub.rs) allows 4 MiB of
backlog per subscriber beyond its largest queued frame, with 32 MiB retained
across subscribers. This lets a legal frame exceed 4 MiB. The hub folds
superseding events and triggers resynchronization on overflow.

### UI event stream liveness

The server pings `/api/events` every 15 seconds and closes on a 45-second
pong gap. The client watchdog also detects a silent stream after 45 seconds,
checking every 15 seconds and on wake probes. Native local backpressure
pauses the watchdog. A reconnect revalidates authoritative data
(`packages/server-rs/src/events/mod.rs`,
`crates/codenomad-client/src/stream/staleness.rs`).

When the stream reopens, the conversation reads its worktree inventory
(`packages/rune-app/src/git/lifecycle.rs`) and model list again. The model list
follows the session read; if that one fails, the next successful one reads the
list, once (`packages/rune-app/src/agent/session.rs`).

On the first [accepted `connected`](../crates/codenomad-client/src/stream/sessions/relay.rs)
after losing OpenCode, the
[stream](../crates/codenomad-client/src/stream.rs) allows up to 250 ms
for `server.connected` so the two signals can share a conversation read.
An initial subscription skips that wait. A [late hello](../crates/codenomad-client/src/recovery/transport/native_events.rs)
can require another read if the installed page missed events.
In the [live reply cases](../packages/rune-app/src/launcher/session_switch_ux_tests/live_return.rs),
the reader recovers missing words while the reply is still streaming.
The [read](../crates/codenomad-client/src/recovery/reader/sync.rs) starts
with an empty event queue. At [admission](../crates/codenomad-client/src/recovery/reader/fence.rs),
an unrelated workspace event in the queue alone cannot invalidate the page.

## Initial session hydration

Rune resolves the selected conversation and its placement independently of
secondary panel reads, then admits the live transcript. A verified warm or
startup display may paint first. Catalogue refresh keeps a partial root
page additive and checks worktree ownership before reconciling absent
families. Live execution and interruption observations can supersede an
older activity read (`packages/rune-app/src/launcher/sessions/`,
`packages/rune-app/src/workspace/state/catalogue/`,
`packages/rune-app/src/workspace/state/idle_markers/`).

### Returning to a visited conversation

At native startup the folder and the [saved positions](../packages/rune-app/src/chat/session_cache/disk.rs)
load in parallel. The [launcher](../packages/rune-app/src/launcher/poll.rs) leaves
the restore reply queued until the positions are loaded or the file is unavailable.
Binding early would save the end of the conversation over the unread position.
The [startup fixture](../packages/rune-app/src/launcher/session_switch_ux_tests/stale_restore.rs)
delivers the folder first and checks the drawn message and the absence of a latest read.

In the [warm preview fixture](../packages/rune-app/src/launcher/session_switch_ux_tests/warm_preview.rs),
leave a conversation mid-history and return. Compare three moments:

1. **Before placement:** the [cache lookup](../packages/rune-app/src/chat/session_cache/store.rs)
   checks server, project, workspace, history fence and filter, serving scoped
   disk stubs after restart or pressure eviction when no live hydrated entry
   exists. A readable hydrated hit skips the
   [fast tail](SESSION_HISTORY_UI.md#cold-session-selection-and-fast-tail)
   but can still [prefetch the history window](../packages/rune-app/src/launcher/sessions/select.rs);
   an unhydrated disk stub or an uncached selection also runs the fast tail and
   promotes arrived prefetch rows into the pending preview while placement is in
   flight. The [first frame](../packages/rune-app/src/chat/view.rs) shows the incoming
   bookmark and usage. The copy holds the rows around the bookmark, so an older
   page is painted again, the answer the reader stopped on included while still
   being written. Until its read answers, live rows are held back as on any older
   page (`Demand::publish_over`). A bookmark on a message replaces the latest window: it is not
   prefetched, the history around it is read once bound. A copy which cannot open
   at the bookmark (its row is not held, or the copy is prose only) is not
   painted: other messages would show first, then jump. Keep the preview inert: static file chips, suspended
   observers, timeline and image reads, and no departing permissions.
   A lost connection (CodeNomad or OpenCode) does not remove a visited
   conversation: while `content_current()` holds, so no undo, pruning, move or
   stopped workspace was received, it returns with its position as a preview
   without authority. Leaving it offline still records where it was read, only
   from a screen showing that scope, placement and filter, scrolled to its place.
   Another server, a new login or a lost pairing clears the cache. Binding keeps
   the rows the click showed: a placement proof outdated by a reconnection is read
   again under the same copy, and a bound scope with no copy keeps what is on
   screen, unless its content changed or another placement is proven.
2. **After binding:** the [reader](../packages/rune-app/src/launcher/sessions/bind.rs)
   is still provisional. Actions requiring live history wait for
   [synchronization](../packages/rune-app/src/chat/events/sync.rs), which can reuse unchanged rows.
3. **If the switch aborts:** restore the active position. Check
   [selection validity](../packages/rune-app/src/launcher/selection.rs) for
   ticket, connection, auth, readability or history changes. A move or
   deletion invalidates one session; a stopped workspace loses its entries.
   Revocation, pairing loss, forgetting saved state or a
   [sibling clear](../packages/rune-app/src/chat/cross_lot_f01_tests/multi_window_restart.rs)
   invalidates the warm cache. Revert or history fence expiry also expires a bound preview.

### Loading older sidebar sessions

If a new conversation is missing, compare the [creation event](../crates/codenomad-client/src/stream/catalogue/activity.rs)
with the [tab receiving it](../packages/rune-app/src/workspace/state/idle_markers/hints.rs).
For a root in the active folder, the sidebar inserts one row even if it has
no title yet. The [local reply](../packages/rune-app/src/launcher/reply.rs) can arrive
on either side of the event. Both use the session ID to avoid a duplicate.
Hidden tabs, linked folders, forks and overlapping catalogue
reads use the tab's [scheduled refresh](../packages/rune-app/src/workspace/state/catalogue.rs).
On web and mobile, a live creation in that folder needs no project scan.
Reconnecting refreshes the tabs on that connection to recover missed events.
If the server loses its OpenCode stream while the browser stays connected,
the workspace's return to `connected` schedules the read. An overflow of
activity hints covers all tabs on that source.
Compare the [creation and rename cases](../packages/rune-app/src/workspace/state/idle_markers/tests/hydration.rs).

In the [paging fixture](../packages/rune-app/src/shell/sidebar/tests/paging_and_shell.rs),
page two returns HTTP 500. `root-1` stays visible and the client stops
after one request for that page. Once the server recovers, **Retry** brings
back both `root-1` and `root-2`.

1. [`poll`](../packages/rune-app/src/shell/session_actions/poll.rs) takes
   the next cursor and requests a background read, leaving the sidebar
   interactive. An open search with a nonempty query or a catalogue refresh
   prevents a new automatic page request.
2. Before appending rows, the client checks the project ID, connection
   generation, `listing_epoch` and expected cursor. The
   [launcher](../packages/rune-app/src/launcher/sessions/listing.rs)
   records the consumed cursor and appends unseen IDs. Compare these rows
   with [the visible tree](UI_SHELL.md#why-an-archived-parent-stays-visible).
3. [Retry](../packages/rune-app/src/shell/sidebar/view.rs) requests the
   first page again. Applying it advances `listing_epoch`, resetting the
   automatic page count and cursor history. Page two can use the same cursor.

Check the [automatic limits](../packages/rune-app/src/shell/session_actions/mod.rs)
if paging stops without an error: 128 background pages, 16 MiB of IDs and
titles, or a repeated cursor fingerprint. The launcher also applies its
own 1,000-page and 24 MiB limits.

## Agent conventions

- Keep selected transcript reads and mutations independent of secondary
  queue pressure. Hold a secondary permit through body reading and validation.
- Preserve ownership fences at the authoritative read or write. Reuse an
  existing lane and invalidation mechanism before adding a cache or timer.
- Share one 20-second deadline and one transient GET retry across session
  pre-dispatch proofs, permission mode, and a permission receipt page. Include
  lock waits and final ownership checks. Active-session point reads share one
  retry and use their phase deadlines, reserving filter time for the scoped
  list. A dispatched write settles on its original request
  (`packages/server-rs/src/opencode_wire/proof_read.rs`).
