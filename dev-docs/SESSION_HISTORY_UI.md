# Session history UI navigation

Part of [SESSION_HISTORY_NAVIGATION.md](SESSION_HISTORY_NAVIGATION.md).

| Sub-guide | Topics |
|---|---|
| [SESSION_HISTORY_SCROLL.md](SESSION_HISTORY_SCROLL.md) | Transcript scroll ownership and excerpt previews |

## UI navigation

Rune's `packages/rune-app/src/timeline/navigation.rs` resolves a resident
target locally or loads a bounded anchor window. A jump leaves the visible
page in place until the destination is admitted. A newer jump, a transcript
gesture or lost view authority cancels the old request. Missing targets offer
retry; hidden targets report the message-content filter. Search shares the
anchor path and centers its selected match.

`packages/rune-app/src/timeline/rail.rs` projects source markers onto the
fixed-geometry rail (`kept: Option<Vec<usize>>`) without moving markers on
scroll or adding temporary rows. Core markers (`User`, `Assistant`,
`Compaction`) and pending tools always stay; a collapsed tool group keeps its
head marker when any folded member is enabled on the timeline. When the
active marker is filtered off the rail, highlight, preview `"Current"`
description, and auto-reveal fall back to a visible marker in the same
message, or the nearest earlier visible marker. `timeline/search/markers.rs`
keys `MarkerIndex` on `rail_version()` and scans visible rail markers so
`MARK_FALLBACK` follows filter changes.

`packages/rune-app/src/chat/reader/` owns historical and live windows.
Historical windows keep their reading anchor while live work continues.
Paging or jumping into older history preserves the composer's selected model
and agent (`packages/rune-app/src/chat/reader/pages.rs`).
First/Latest and [edge paging](SESSION_HISTORY_SCROLL.md#earlier-messages-are-missing-at-the-top) use
bounded reads. A jump can stay local when the current window contains the endpoint.
For a missed tap after reconnection, check [when the floating Latest button moves](RUNE_WEB.md#a-tap-on-latest-misses-after-scrolling-to-the-first-message).
The reading position is kept with the
[saved copy](CACHE_REFRESH_CONVENTIONS.md#returning-to-a-visited-conversation).
In memory the copy can hold the older page itself. On disk, an older page
keeps the position and carries forward the last messages only while their
[history fence is current](../packages/rune-app/src/chat/session_cache/store.rs).

When returning to a conversation, compare the message and its position on
screen. A shorter cached window can put the same message at a different
scroll offset. [Switching conversations](../packages/rune-app/src/chat/reading/anchor.rs)
detaches the old scroll observer. [Gesture detection](../packages/rune-app/src/chat/reading/replay.rs)
needs a measurement from the new view before it can interpret an offset
change. Check this with the timeline hidden, when restoration can run
before the first measurement, then scroll while the history read is pending.

After restart or a lost connection, reading an older page alone can leave
just the position on disk. The [restart cases](../packages/rune-app/src/launcher/session_switch_ux_tests/saved_after_reconnect.rs)
check that text removed elsewhere stays out of the next startup preview.
Picture sizes at the bookmark reserve space before decoding.
For a place inside a permission decision, [hold the placement read](../packages/rune-app/src/launcher/session_switch_ux_tests/warm_preview.rs) first.
The [cached preview](../packages/rune-app/src/chat/transcript.rs) reserves the
saved depth in the reply without reading decisions. Then hold the first page
of decisions, as in the [receipt test](../packages/rune-app/src/chat/receipts/tests.rs).
The [bound reply](../packages/rune-app/src/chat/reading/anchor.rs) must still
reach the reading line or it can scroll out of view and cancel its own read.
The [receipt reader](../packages/rune-app/src/chat/receipts.rs) gives that
reply a slot even in a full cache. Scroll through 24 consecutive assistant
messages: a row that left the screen can yield its slot while still mounted.
Keep the reservation outside the reply
while measuring its new height. If the list shrinks or disappears, the text
below stays in view while the reader brings back the last remaining line.

Scroll as the decisions arrive, then repeat one and two frames later.
Measure the same visible message from its last drawn position before the
gesture. Give an already queued wheel the frame in which the reserved
reply becomes ready. `Tx::read_scroll_offset` can show a direct scroll before the
viewport observer, or a wheel notch with a `target` still to reach.
Check the target after dispatch: a notch lands directly with reduced motion.
An instant scroll would stop that glide. If a timer lays out the reply
before the wheel in the same frame, [shift both ends of the movement](../packages/rune-app/src/chat/reading/viewport.rs)
by the newly visible height. Near the first message, subtract the distance
Rune already clipped at the top from the destination shift. If the gesture
arrives first, keep the text below the reserved reply in place as it grows.
Split the same upward movement into several ticks, then try it over a
short timeline that forwards the wheel. Both should travel as far as
one tick of the same total length. Reverse direction at the top while
the read is pending: the next message stays where the downward gesture
left it when the decisions arrive.
Then start one gesture a fraction of a point downward and turn it back up:
the handler keeps the whole gesture while the read is pending.
Compare nonzero `Tx::frame_id` values: the clock can advance between two polls
in one frame. Use `wheel_event` to include the application's wheel handler.

Open a file over the conversation and return, then repeat with another tab.
Both hide the transcript. Keep completed decisions while their rows unmount
and restart invalidated reads when the rows become visible.

Native applications write the file once the view
has been still for two seconds, at once when another conversation is opened or
rows are dropped, and on closing (`packages/rune-app/src/chat/session_cache.rs`,
`packages/rune-app/src/chat/session_cache/disk.rs`). The position is only read
under a current placement proof: at startup, a proof outdated on arrival is asked
once more, and the conversation opens at its end if that one is outdated too
(`packages/rune-app/src/launcher/sessions/bind.rs`).
To save rows, a conversation bound through history navigation, a move
or a rebind uses the binding read's proof (`Backend::read_proof`).
After a disconnect, the [reader](../packages/rune-app/src/chat/reader/sync.rs)
keeps each proof with its page until [dispatch](../packages/rune-app/src/chat/events/sync.rs).
Only an installed page can renew the reader's proof. A
[rejected page](../packages/rune-app/src/chat/reader/reconnect_tests.rs)
leaves no proof for a later one.
Reopening reads the window around the position; one which
reaches the latest message is admitted while the answer is still streaming. An
older page shown before its read keeps that read owed, through failures and
reconnections, until a read replaces it or the end is asked for; live messages
wait for it. A message asked for, such as a search result, wins over the saved
position. An undo, redo, revert commit or cleanup drops the saved rows; until
the conversation is opened again only the position is recorded, without any row
or history identity, so it survives any later change and can show no message.
When a saved reading anchor is missing, automatic recovery tries the latest
window. Explicit jumps retain the requested destination for retry
(`crates/codenomad-client/src/backend.rs`, `packages/rune-app/src/timeline/navigation.rs`).

### Which messages survive a jump while the agent is replying?

In the [timeline fixture](../packages/rune-app/src/timeline/tests/anchors_and_paging.rs),
the reader queues `stale_pre_anchor` while a jump to `anchored` is pending.
Another message, `post_anchor_live`, arrives as the UI accepts the jump.
Look at the transcript twice: immediately after installation it contains
only `anchored`; after the next chat poll it also contains `post_anchor_live`.

The order in [`admit_window`](../packages/rune-app/src/timeline/navigation/jump.rs)
explains the difference. For a current jump with a visible destination:

1. The [reader](../packages/rune-app/src/chat/reader/sync.rs) drains events
   from the previous window, retaining inbox and user message IDs needed
   to settle pending sends.
2. `accept()` checks the history revision and signals the waiting
   [client](../crates/codenomad-client/src/timeline/jump.rs). The client can
   resume sending events before the UI installs the page.
3. [`install_anchor`](../packages/rune-app/src/chat/reader/pages.rs)
   installs the window and leaves those new events queued for the chat poll.

The same decision controls [recent errors](DESKTOP_SPEECH_LIVE_HEX.md#why-a-failed-command-can-be-missing-from-recent-errors).
In the [client fixture](../crates/codenomad-client/src/timeline/tests.rs),
accepting a window marked `latest` replaces `known execution error` with
`from the offered window`. Invalidate the history revision or supersede
the jump before acceptance and the original error survives.

### Cold session selection and fast tail

Choose a known session with no warm snapshot. The
[pending view](../packages/rune-app/src/chat/view.rs) paints a loading
skeleton and an inert composer on the first frame (or the scoped prose-only
disk stub when present). When
[`can_prefetch_cold_selection`](../packages/rune-app/src/launcher/sessions/select.rs)
admits prefetch, two reads can overlap the placement check:

- The fast tail requests the last 12 messages (`limit=12&order=desc`).
- The [latest window](../crates/codenomad-client/src/backend/window.rs)
  supplies the larger history page. A hydrated [warm selection](CACHE_REFRESH_CONVENTIONS.md#returning-to-a-visited-conversation)
  can still prefetch this window while skipping the fast tail. Neither read is
  made when the saved position is on a message.

While placement is still in flight,
[`poll_pending_prefetch`](../packages/rune-app/src/launcher/selection.rs)
promotes arrived `window` or visible `fast_tail` rows into the inert pending
preview so messages paint immediately while keeping the original payloads for
authoritative verification when `GET /api/session/:id` completes. A cached
snapshot (live or disk copy) stays as painted until bind. If placement
disagrees (404/403, changed placement or staged revert), the pending preview is
cleared or trimmed on bind.

A staged undo is known before that read: session lists carry it, and the
[event hub](../crates/codenomad-client/src/stream/hub/revisions.rs) keeps it up
to date from the revert events and from undo and redo here. The copy painted on
click and the last messages painted during placement are cut there
([`cut_at_undo`](../packages/rune-app/src/session_snapshot.rs)), and the cut copy
stays at bind when the session confirms the same boundary. A copy saved under an
undo keeps the boundary it was cut at, in the disk file too, and paints at once
when the list carries the same one. Otherwise a copy without the boundary row
proves nothing, since prompt IDs can be random: unless it was saved under a fence
which still holds, it is not painted before the session read.

After [`bind_selected`](../packages/rune-app/src/launcher/sessions/bind.rs),
[`take_fast_tail`](../packages/rune-app/src/chat/reader/preview.rs) (also polled
in [`drain.rs`](../packages/rune-app/src/chat/events/drain.rs)) trims at any
staged revert boundary, declining if outside the tail or if older history remains
with no visible row, and paints up to 12 rows pinned to bottom or upgrades an
unhydrated disk stub. When a staged undo leaves fewer than six of those rows, the
last messages are read again, up to 100 of them. A message over 16 MiB is left
out of the last messages; the others are shown. A disk stub the reader has scrolled up in waits for the
full window. The [history boundary](../crates/codenomad-client/src/backend/fence.rs)
lets the preview survive live SSE deltas while the reader stays provisional
(`blocks_send`).

The full window goes through placement and history stamp checks in
[`InitialWindow`](../crates/codenomad-client/src/recovery/reader/fence.rs).
The reader can fetch the page again via `cold_latest`
([`sync.rs`](../crates/codenomad-client/src/recovery/reader/sync.rs)) when
`WindowFence` lapses. Preview upgrades and
[`handle_sync`](../packages/rune-app/src/chat/events/sync.rs) reuse unchanged
tail `Arc<Message>` rows; admission settles provisional state. If the user
scrolls up while the fast tail is visible,
[`preserve_anchor_on_displacement`](../packages/rune-app/src/chat/reader/reconcile.rs)
captures the live mid-tail bookmark and calls `anchor_in_place` when older rows
prepend, covered in
[`cold_progressive.rs`](../packages/rune-app/src/launcher/session_switch_ux_tests/cold_progressive.rs).

When the window gives up and the screen has no row for the conversation, the
[reader](../packages/rune-app/src/chat/reader/preview.rs) asks for the same fast
tail once, then for the undo boundary from the session
(`prefetch_last_messages`). It stays a provisional preview: the window replaces
it and finds the bookmark untouched. A bookmark on an older message gets no
preview, unless the conversation is opened on it with no row on screen and that
read fails; rows a filter hides stay hidden. Once the window says nothing will ever
read the history, the client stops retrying. It is asked again only when its
rows are dropped or the user retries, and, for a reply it caught under way, when
a failed read reports again: the live reader does not hold that row. That reading
replaces only an unfinished reply, never with less than is shown; rows which
arrive or are sent while it is on its way come after it. When OpenCode answers
again and the screen has no row, the same read does not wait for the window. A
read lost to a reconnection or a failure is made once more, no further.

With a lasting cause (`history_unreadable`), no window is coming and nothing
waits for one: the user can send, queue, run commands and follow the replies
live below the last messages. Revert, fork, edit, undo, redo and cleanup stay
refused, since they need the real history. A lost connection or a passing
failure waits for a window again. Until a window is read, or a new connection or
conversation, the client keeps only the newest rows and the replies still under
way.

Rows on screen stay until something replaces them: the window, another
conversation, or the deletion of this one or its project. A preview whose fence closes
(reconnection, history change, stopped project) loses its authority, not its
display: it stays provisional, so what a provisional row forbids stays forbidden
while the window read goes on. Confirmed rows set aside for a preview come back
instead. A revert made elsewhere drops the preview, whose rows may hold what was
undone. The empty conversation screen needs a window, or a preview, known to be
empty. A cleanup clears an installed window, so the last messages may replace it
while the next one is refused. A copy saved under a fence which still holds, the
last messages and a prefetched page are cut at a staged undo, so they are admitted
as a window: the undo row need not be among their rows. Admission never reopens a
window closed by a change. A copy read from disk or kept through a lost connection
is admitted only when the list and the session agree on the undo it was cut at.
Otherwise, when a confirmed undo leaves none of its rows, it goes, and the
confirmed rows come back or the last messages are read. Admission gives no write:
while the reader is provisional, undo, fork, edit and per-message cleanup are
refused. Redo and the whole-conversation cleanup stay offered, being proven by the
server: a window the server keeps refusing leaves the preview for good.

Cold prefetch runs only before a reader installs. A session move drops
prefetches, retrying once via `retry_cold_selection` on `!placement_current()`
([`reply.rs`](../packages/rune-app/src/launcher/reply.rs)) or emitting
`SessionMoved` and revoking previews on `ColdPlacementChanged`
([`transport/mod.rs`](../crates/codenomad-client/src/recovery/transport/mod.rs),
[`workspace.rs`](../packages/rune-app/src/chat/events/workspace.rs)).

For an already open conversation, distinguish two [reader actions](../packages/rune-app/src/chat/reader/lifecycle.rs):

- After suspension, `resume_watching` restores the bookmark and records
  the manual scroll sequence. `user_scrolled_while_resuming` detects a
  [new gesture before the page arrives](../packages/rune-app/src/chat/reader/resume_tests/manual_scroll_resume.rs).
- When **Latest** needs a fresh read, `jump_latest` targets `JumpLatest`
  and records the scroll sequence. That path can show a
  [temporary latest page](../packages/rune-app/src/chat/reader/tests/preview_and_bookmarks.rs)
  through `preview_latest`. Follow [the window and the next live fragment](STREAMING.md#returning-to-latest-during-a-reply)
  to check when the reader accepts the page.

### Busy-session revert recovery

Fork and revert require settled history; a provisional reader keeps both
actions unavailable (`packages/rune-app/src/chat/message_actions.rs`).
If staging a revert returns HTTP 409 with `SessionBusyError`, Rune sends
`interrupt` with `resume: false`, waits for execution to settle through the
native `/wait` endpoint, then retries staging once. Other staging conflicts
return immediately without interruption or retry
(`crates/codenomad-client/src/message_actions.rs`).

### Forking from an existing message

Choose **Fork after this message** on a saved prompt. The fork should
include that prompt even if the next native message is hidden in the UI.
OpenCode copies every message in one transaction before it answers, so a fork of
a long conversation takes long.
[The forks in flight](../packages/rune-app/src/chat/message_actions/forks.rs)
belong to the application, not to the displayed conversation: the button shows
the copy running and ignores another click, everything else stays usable, and the
copy opens only if its source is still displayed and nothing navigated since the
click; otherwise it stays in the session list.

[The fork client](../crates/codenomad-client/src/message_actions/fork.rs) asks
`POST /api/workspaces/:id/session-history/fork` with the `messageID`
([route](../packages/server-rs/src/sessions/history/navigation/fork.rs)): the
server reads the following message in OpenCode's database, whatever its
distance from the tail, and answers with its machine's time, which is OpenCode's.
Where it cannot read, the client scans
`GET .../message?limit=200&order=desc` backward, for at most 64 pages and 15 s.
It then sends `POST .../fork` (`{"before":"<next>"}`, or `{}` for the tail row)
with a one-hour deadline, and requires `data.fork.boundary` to match (`before`
the next row, `through` the chosen tail).

An answer lost on the way (connection, gateway, OpenCode replaced) is settled by
reading: the same route without `messageID` says whether the server is still
waiting on a fork of this conversation, and a copy of the boundary whose
`time.created` is at or after the server's time is adopted. Two windows forking
the same point at the same moment may open each other's identical copy. The fork
has failed when the server waits no more and no such copy exists, or at once
against a server that gives no time. A lost server ends the `POST` (natively,
TCP keepalive finds one gone silent), closing the source's project ends it with a
refusal that is not shown, and closing the application drops it.

On the server a fork or a session deletion may take up to 30 minutes
([`long_write.rs`](../packages/server-rs/src/sessions/long_write.rs)), including
through [the relay to a registered server](../packages/server-rs/src/previews/backend/relay.rs).
Once sent, it is kept that long after its caller leaves, holds its session
admission and releases the checkout ones, so a worktree deletion never waits on
it. Stopping the server does not wait for it either. While a conversation is
being deleted, `GET /api/session/active` leaves it out and answers for the
others.

OpenCode has one database connection and a copy's or a deletion's transaction
holds it: until it ends, its other requests that read or write the database
wait, a conversation not yet loaded can be slow to open and conversation
statuses can be unavailable.
**Check the sidebar before and after reopening the project.** A fork
appears at the root on both reads. In `session.forked`, `data.parentID`
names the source copied through the chosen boundary. The
[catalogue observer](../crates/codenomad-client/src/stream/catalogue/observe.rs)
requests a refresh. Only `session.created` with a valid parent can emit
[`ChildCreated`](../crates/codenomad-client/src/stream/catalogue/activity.rs).
Compare the [live events](../crates/codenomad-client/src/stream/catalogue/tests.rs)
with the [directory pages](../crates/codenomad-client/src/catalog_tests/session_pages_and_active.rs):
`ses_fork` lists `ses_root` in `fork.sessionID`, while `ses_child_new`
and `ses_child_old` carry `parentID` and appear under `ses_root`.

In the reverse race (`an_append_racing_the_tail_fork_deletes_only_the_created_copy`),
a row `appended` lands after the tail scan, so `{}` creates `copy` with boundary
`{"type":"through","messageID":"appended"}`. Once `data.id` is a valid distinct
session and `data.fork.sessionID` matches the source, the boundary mismatch
triggers `DELETE .../session/copy`. Successful cleanup returns the error
`fork boundary changed`. If cleanup fails, the copy can remain on the server.

### Restoration of structural indexes

[Workspace storage](../packages/rune-app/src/workspace/outlines.rs) retains
completed, display-only indexes. The [client](../crates/codenomad-client/src/timeline/saved.rs)
compresses and checks each saved record independently.
Saving and restoring admit up to 16
indexes and 200,000 total entries, with a 16 MiB retained-index budget and
encoded limits of 8 MiB native and 4 MiB web. A bad record falls back to a
[live scan](#markers-appear-before-the-outline-request) on its own request
lane. An outline that exceeds the cache limits can still be scanned
within the active index budget. Rune drops an uncacheable index when leaving
the view (`crates/codenomad-client/src/timeline/mod.rs`,
`packages/rune-app/src/timeline/mod.rs`). Hiding cancels in-flight scans;
history mutation or a move revokes the outline and excerpt scope.

Disabling restoration clears the saved outline cache. **Clear** freezes
saved-outline reads and writes and captures a cache version. A successful
clear retires entries through that version and keeps newer entries for a
later save. If clearing fails, the resumed load honors invalidations from
before and during the freeze
(`packages/rune-app/src/workspace/persistence.rs`,
`packages/rune-app/src/workspace/outlines.rs`).

#### Markers appear before the outline request

In the [timeline test](../packages/rune-app/src/timeline/tests/rail_mount_and_scroll_corner.rs),
`cached-0` is already visible while `refresh` is set and `scan` is empty.
The [poll](../packages/rune-app/src/timeline/poll.rs) can still project
resident rows and an in-memory outline while it waits to start a new scan.

Check [rail visibility and selection suspension](../packages/rune-app/src/timeline/lifecycle.rs)
and [first draw](../packages/rune-app/src/shell/mod.rs) first. For an
online rail with a pending refresh, `awaiting_initial_window` also waits
for the [reader](../packages/rune-app/src/chat/reader/mod.rs) to install
its window. A visible parked reader eligible for Retry releases that wait.
In the test, [`install(false)`](../packages/rune-app/src/chat/reader/lifecycle.rs)
lets the next poll start the scan. Look for `hist-1` when it finishes.
If the project has no in-memory outline and the scan allows reuse,
[`prepare_seed`](../packages/rune-app/src/workspace/outlines.rs) can also
wait for the saved indexes to load. In the [store-loading test](../packages/rune-app/src/timeline/tests/rail_mount_and_scroll_corner.rs)
`first_outline_scan_waits_for_the_store_but_resident_markers_do_not`,
`row-0` appears while the store is loading. An empty store lets the live scan proceed.

#### A restored timeline scans every message again

Follow [`read_outline_cached`](../crates/codenomad-client/src/timeline/mod.rs)
from the saved markers to the first `outline` request. In the
[sparse range test](../crates/codenomad-client/src/timeline/tests.rs), the
saved markers show `old` and `gone`. Revalidation keeps `old` and replaces
`gone` with `new`.

In the [Web restore fixture](../scripts/rune/web-outline-restore.mjs), the first
512 rows fill a checkpoint. The [launcher](../packages/rune-app/fixtures/launcher-history.mjs)
keeps the next step outside the loaded messages, where a resident row would
hide the indexed tool. On retry, look for `outline-delta` in both the fresh
response and the timeline.

| Observation | What to check |
|---|---|
| `show_saved` receives `None` for a supplied index. | Compare the server, project, root, session, directory and undo boundary. Changing just the undo boundary rejects the saved view. |
| The markers appear, then the first request omits `known`. | Check [`has_complete_metadata`](../crates/codenomad-client/src/timeline/saved.rs). One step with two tools and only `toolName` forces a full scan. `read` followed by `edit` or `grep` gives the same `XX` layout. Only `toolNames` distinguishes the second tool. |
| The request includes `known`. | Count `changed: false` ranges in the response. `Scan::accept_with` copies those entries from the saved index. A change of [projection](SESSION_HISTORY_NAVIGATION.md#read-contract) changes the digests. The live tail is rebuilt on every scan. |

### Markers and the active marker

`packages/rune-app/src/timeline/` combines indexed history with resident blocks
in native order. Text and reasoning runs, tools, compaction and system context
use stable message/kind/ordinal keys. Message content controls visibility;
tools awaiting input can remain visible, and collapsed groups land on their
header. A collapsed tool group in the loaded passage uses its first visible
tool's marker. Expanding it exposes the individual markers with their
Message content icons. A jump can reveal omitted parts before landing. The rail renders
visible fixed-height bands of 64 markers through `crates/rune-theme-codenomad/src/timeline/`;
previews and transcript measurements leave its extent unchanged.

A click holds the active marker until a transcript gesture. Otherwise the
reading line selects the last drawn block above the composer while at the live
bottom of the conversation, and the first drawn block near the top when
scrolled earlier or detached. Manual rail browsing suspends
automatic reveals until a transcript gesture. A conversation narrower than
420 layout units hides the rail. The saved timeline preference governs
visibility on wider conversations; the optional scroll corner
hosts First/Latest while the rail is shown.

#### Landing on a collapsed group

The [local jump fixture](../packages/rune-app/src/timeline/tests/anchors_and_paging.rs)
addresses `step:Tool:1:false`, the second tool in a message containing
`read` and `grep`. With the group collapsed, the header lands at the top
of the transcript. The `grep` card stays hidden and the command channel
stays empty.

1. [Rail projection](../packages/rune-app/src/timeline/projection.rs) keeps
   the group's first tool marker and maps later IDs to it in `folded_tools`.
   [`rail_target`](../packages/rune-app/src/timeline/navigation/jump.rs)
   follows that mapping before looking up the marker.
2. For a resident message, `locate` checks part visibility and accounts for
   any extra reveal steps. [`collapsed_group_target_at`](../packages/rune-app/src/chat/anchors.rs)
   asks the [group projection](../packages/rune-app/src/chat/tool_groups.rs)
   for the header's message and key. A tool in an expanded group keeps
   its own target, even when its individual card is collapsed.
3. If one tool still needs permission, check the
   [five-call fixture](../packages/rune-app/src/chat/tool_groups/tests.rs).
   The pending call between `a, b` and `c, d` stays separate. The two
   collapsed groups start at `a` and `c`.

For reflow, check [passage restoration](../packages/rune-app/src/chat/reading/navigation.rs).
When a saved passage resolves to a collapsed header, offsets
below `−24` reset to zero. The [reasoning fixture](../packages/rune-app/src/chat/reading/tests/user_navigation.rs)
starts 300 units into `m2` and restores the shared header at `m1`.
