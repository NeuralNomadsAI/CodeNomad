# Why did the first words disappear or repeat?

An open conversation can receive a new assistant message twice: once in the
history window returned over HTTP and again as live events received while that
window was loading. Appending every queued fragment duplicates text. Discarding
every fragment loses the beginning of a message whose saved part is still empty.

## Follow one fragment

1. The server [bridge](../packages/server-rs/src/events/bridge/mod.rs) selects
   an ordering key with [`lane`](../packages/server-rs/src/events/bridge/routes.rs).
   [Delivery](../packages/server-rs/src/events/bridge/delivery.rs) checks which
   workspace owns the session before publishing `instance.event`. Record the
   workspace occurrence as well as `data.sessionID` when comparing two windows.
2. The [shared client stream](../crates/codenomad-client/src/stream/hub/shared.rs)
   distributes frames to [scoped subscribers](../crates/codenomad-client/src/stream/hub/subscriber.rs).
   A slow subscriber can overflow while a sibling keeps receiving frames.
   The [overflow fixtures](../crates/codenomad-client/src/stream/hub_tests/overflow.rs)
   also exercise `session.moved` arriving as the queue fills: placement must
   change before the subscriber finishes closing.
3. In the [conversation transport](../crates/codenomad-client/src/recovery/transport/native_events.rs),
   follow the live reader's version check and `seen.insert`, then
   [`handle_native_stream_event`](../crates/codenomad-client/src/recovery/transport/stream_events.rs).
   Even a first delivery can describe text that the history read already
   captured. Compare the assistant message ID, part type and ordinal.
4. [Rune dispatch](../packages/rune-app/src/chat/events/dispatch.rs) sends the
   [history window](../packages/rune-app/src/chat/events/sync.rs) and
   [text deltas](../packages/rune-app/src/chat/events/content.rs) to separate
   handlers. Check the client's emitted `ReaderSync` and `Text` events before
   tracing [when the text reaches the view](#a-long-reply-appears-in-bursts).

## A long reply appears in bursts

Follow the same message ID and text ordinal from [dispatch](#follow-one-fragment)
to the message body and the accessibility tree. In the [Markdown test](../packages/rune-app/src/chat/content_tests.rs)
`long_streaming_markdown_coalesces_deltas_and_closes_immediately`, compare
three observations on the fixture clock:

| Input | What to check |
|---|---|
| Append `FIRST-RENDER`, then `WAITING-TAIL`, advancing 10 ms after each. | `WAITING-TAIL` appears in the message body first. |
| Advance another 210 ms. | `WAITING-TAIL` appears in the tree. |
| Send `TextEvent::End` with `FINAL-TAIL` and advance 10 ms. | The final text appears on that frame. |

**The event is queued, but the body has yet to change.** Check
[`emit_reader_event`](../crates/codenomad-client/src/recovery/transport/wake.rs).
The first delta requests an immediate wake. In the [transport tests](../crates/codenomad-client/src/recovery/transport/tests.rs),
deltas at 1–15 ms share a wake due at 16 ms. Each
[deferred send](../crates/codenomad-client/src/recovery/reader/events.rs)
still queues its own event while space remains. A full channel wakes
the consumer immediately. Compare event counts and wake counts separately.

**The body already contains the fragment.** Check two decisions:

1. **When can the view update?** [`handle_text`](../packages/rune-app/src/chat/events/content.rs)
   checks the open text part's length **before** the append. If that
   part already exceeds 10,000 UTF-16 units and the delta extends it,
   [`apply_text`](../crates/codenomad-client/src/content/text.rs) updates
   the row first. During the [100 ms interval](../packages/rune-app/src/chat/actions.rs),
   the handler can mark a visible update pending and return `Step::Skip`.
   The [event loop](../packages/rune-app/src/chat/events/drain.rs)
   then leaves the revision unchanged for that event.
   [`Display::poll`](../packages/rune-app/src/chat/actions/polling.rs)
   requests a wake at `stream.due`, then advances the stream version
   when due. `handle_text` bypasses this deferral for the first nonblank
   text, the timeline excerpt target and `TextEvent::End`. For an excerpt,
   the revision can advance while long Markdown still waits for the stream version.
2. **Did the visible text change?** In the [burst test](../packages/rune-app/src/chat/document/streaming_perf_tests.rs),
   `m-stream` receives 30 deltas between 1.010 and 1.097 seconds with
   no revision change. The poll at 1.11 adds one revision. After the
   [50,000-unit prose window](TEXT_DISPLAY_BOUNDS.md#bounds) fills, five
   further appends change the hidden count while [`prose_for`](../packages/rune-app/src/chat/document/prose_view.rs)
   reuses the same Markdown prefix. `TextEvent::End` triggers one final
   build with the same display limit.

If the last lines seem frozen and the hidden count grows, [reveal more](../packages/rune-app/src/chat/document/text_window.rs).
If the marker is already in the tree but outside the viewport, check
[scroll ownership](SESSION_HISTORY_SCROLL.md#transcript-scroll-ownership).
With **Hold long assistant replies** enabled, the [long reply test](../packages/rune-app/src/chat/reading/long_reply.rs)
keeps the start in view until the reader scrolls. **Latest** resumes following.

**The fragment is missing after the queue drains.** Check
[stream delivery](#if-the-fragment-never-reached-the-reader) and
[history overlap](#reconstruct-the-overlap). If the [client](../crates/codenomad-client/src/recovery/transport/stream_events.rs)
records `TextFit::Settlement` for this ordinal, follow
[the pending text](#a-large-reply-pushes-earlier-text-out-of-the-window). For
[end-to-end timing](QUALITY.md#choose-a-measurement), record the actual
arrival and presentation times of the same marker.

## The tool card or command appears late

Record the first appearance of the card, the command and the output
separately. Match `data.assistantMessageID` and `data.id` (the call)
within the same workspace and session. In the [client test](../crates/codenomad-client/src/content/tool_live/tests.rs)
`input_appends_but_progress_replaces`, follow the `bash` tool with
message ID `row` and call ID `call`:

| Event | What to inspect in the [live tool](../crates/codenomad-client/src/content/tool_live/apply.rs) |
|---|---|
| `session.tool.input.started` | The tool starts in `streaming` with an empty input string. |
| `session.tool.input.delta` | Two fragments form the string `{"command":"sample"}`. |
| `session.tool.called` | `input` becomes the supplied object and the status changes to `running`. A late input delta is dropped. |
| `session.tool.progress` | The second metadata snapshot replaces the first. Only `output: "second"` remains; the old title disappears. |

**The first event is missing.** Check which [subscriber](../crates/codenomad-client/src/stream/hub/subscriber.rs)
received it. In the [routing test](../crates/codenomad-client/src/stream/hub_tests/filtering.rs),
`ses-a` receives input and progress for `ses-child` only while watching
that child. After the watch is dropped, `session.tool.called` still
reaches both conversation subscribers in `ws-a` and the catalogue.
Trace the [reader](../crates/codenomad-client/src/recovery/transport/stream_events.rs)
separately: a call on an open assistant row with no matching tool part
requests repair.

**The event arrived but the card looks unchanged.** [`handle_tool`](../packages/rune-app/src/chat/events/content.rs)
installs an update to a matching part before returning `Step::Skip` for
a hidden change. In the [hidden `read` test](../packages/rune-app/src/chat/document/local_images/tests/caching.rs),
completion leaves the revision unchanged and invalidates the image
candidates. A later lookup finds the picture.

For an existing, visible call, [`tool_delta_visible`](../packages/rune-app/src/chat/tools.rs)
checks status changes before comparing the [collapsed header](../packages/rune-app/src/chat/tools/render/mod.rs).
A collapsed card can skip a redraw when its header, input availability
and ability to copy output stay the same.

Check grouping separately. In the [grouping test](../packages/rune-app/src/chat/document/streaming_perf_tests.rs),
the chat poll reports a change for each of 100 input updates to `call-write`.
The group projection stays the same until the status changes to `running`.

**The card is visible but the command is missing.** The [expanded `bash` card](../packages/rune-app/src/chat/tools/render/body.rs)
shows **Waiting to run...** while the streaming input is empty. Check
the [input disclosure](../packages/rune-app/src/chat/content_tests.rs)
separately from the card. Once `session.tool.called` supplies the input
object, the [Shell renderer](../packages/rune-app/src/chat/tools/shell.rs)
reads `input.command` for the `$` line.

**The command is visible.** Follow [live Shell output](TEXT_DISPLAY_BOUNDS.md#the-shell-card-shows-only-the-command)
for a running command. For a missing final result, count history reads
in the [SSE test](../crates/codenomad-client/src/streaming_perf_tests/sse_backfill.rs):
ten complete inline results leave the count at one initial read.
The 270 KiB result for `call_big` triggers one more read, which supplies
the full text in `state.content`.

## The tool timer stops before the result arrives

Match the message and call ID in the open conversation. The
[timer](../packages/rune-app/src/chat/tools/duration.rs) stops at `ended`
even while `status` is `running`. In the [card test](../packages/rune-app/src/chat/tools/render/tests/duration_clock.rs),
setting just `ended` on the running `bash` call `live` / `cmd` leaves
`LIVE_BASH_PREVIEW` visible with a fixed `1m 6s`. The completed history
row supplies a different end time and the card shows `1m 7s`.

**`running` with an end time.** Trace the end of the execution through
the [event handler](../crates/codenomad-client/src/recovery/transport/stream_events.rs)
and [`apply_sync_page`](../crates/codenomad-client/src/recovery/reader/sync.rs).
While the reader is checking that execution, an idle page at the live
end triggers two decisions for active tools after the last user message:

- `owed_tools` tracks which calls need another history read. In the
  [reader test](../crates/codenomad-client/src/recovery/reader/tests.rs),
  `m2` / `call_1` started at 10 and still needs confirmation at 42.
- `frozen_tools` records a provisional end time. The [reader](../crates/codenomad-client/src/recovery/reader/dedup.rs)
  uses the execution event's positive `created` timestamp, falling back
  to the tool start if the timestamp is missing or earlier. After merging
  live content, `apply_frozen_tool_end_times` fills a missing `ended`
  on a `streaming` or `running` tool if the timestamp falls at or after
  any known start. Here it writes 42 and leaves the status alone. The
  32 ms interval is below the one-second threshold for a duration label.

**`completed` or `error` with missing output.** A [terminal tool event](../crates/codenomad-client/src/content/tool_live/apply.rs)
can set both status and end time while the full output still needs a read.
Compare two [successful calls](../crates/codenomad-client/src/streaming_perf_tests/tool_settlement.rs):
`ok_empty` supplies `content: []` and returns `ToolFit::Applied`;
`no_content` omits the field and returns `ToolFit::Settled`, asking
the reader to fetch the result.

Compare the incoming HTTP row **before** the
[merge](../crates/codenomad-client/src/content/tool_live/merge.rs) with the
row sent to the view. In the [live tool tests](../crates/codenomad-client/src/content/tool_live/tests.rs),
follow `tool_success_and_failed_settle_immediately_with_end_timestamp`:
`row` / `a` succeeds at 5000. A stale `running` page merges to `completed`
with `ended = 5000` and output `hi`.

For a pending read, `tool_settled` checks the **incoming** call for a
status outside `pending`, `streaming` and `running`. Check the
[decoded output](../crates/codenomad-client/src/content/decode.rs) separately.
In the [backoff test](../crates/codenomad-client/src/recovery/tail_catchup_tests.rs),
the first four reads return `running` for `a1` / `call_1` and the fifth
returns `completed`. If the [retries run out](../crates/codenomad-client/src/recovery/reader/reconcile.rs)
first, the entry leaves `owed_tools` but can remain in `frozen_tools`.
The card can still show `running` with a fixed duration.

**`running` without an end time.** If `started` is present, check
[whether the clock is paused](../packages/rune-app/src/chat/actions/polling.rs)
and whether the header is visible inside the transcript and any nested pane.
The shared clock schedules ticks only while a live timer is visible.

For a background task, follow [the child's latest report](RUNE_MODULES_TRANSCRIPT.md#matching-a-report-to-a-subagent-launch).
For a tool inside its steps, inspect the [child snapshot](../packages/rune-app/src/chat/tools/children/snapshot.rs)
and the [child watcher](../packages/rune-app/src/chat/tools/children/watcher/reconcile.rs).

## Reconstruct the overlap

The [live SSE fixture](../crates/codenomad-client/src/recovery/wake_tests/live_sse_reconciliation.rs)
`streaming_sync_with_empty_assistant_snapshot_preserves_overlap_deltas` holds
the HTTP response open and sends live events. The returned history page contains
two incomplete assistant messages:

| Message | HTTP part | Queued event | Expected client output |
|---|---|---|---|
| `msg_persisted` | Text 0 contains `AB` | Text 0 adds `B` | `ReaderSync` supplies `AB`. Suppress the overlapping delta. |
| `msg_live` | Text 0 is empty | Text 0 adds `Chunk0 ` | Emit the text delta after the page. |
| `msg_live` | Reasoning absent | Start reasoning 0 and add `Reason0` | Emit both the start and the delta. |

Once caught up, [history sync](../crates/codenomad-client/src/recovery/reader/sync.rs)
reads in the background so live deltas keep flowing. When a page or anchor load
cancels that read, `restore_cancelled_sync_flight` schedules it again unless the
reader is then historical or parked. The sync
merges resident content into the page, then compares it with the previous
resident rows. For each unfinished assistant message,
[`OverlapSnapshot::renewed`](../crates/codenomad-client/src/recovery/reader/dedup.rs)
tracks nonempty text and reasoning parts that differ from the live copy
and have `bounded: false`. A tracked part with unchanged text keeps
any fragments already held for comparison across a refresh.

Follow [`unseen_delta`](../crates/codenomad-client/src/recovery/transport/stream_events.rs)
by message ID, part kind and ordinal. A text delta without an ordinal
targets the last resident text part. Reasoning needs an explicit ordinal.
The comparison can continue past `overlap_fence`, which the handler uses
for repeated step starts.

In the [fragment test](../crates/codenomad-client/src/recovery/reader/tests.rs)
the snapshot contains `the cat saw é`. For each tracked part, the reader holds incoming text
while the accumulated string occurs anywhere in that snapshot. Once it
differs, it removes the longest prefix matching the snapshot's end and
releases the remainder.

| Incoming fragments | Text to append |
|---|---|
| `"saw "`, `"é"`, `" the"`, `" dog"` | `" the dog"` |
| `"saw é and"`, `" ran"` | `" and ran"` |
| `"the"`, `" dog"` | `"the dog"` (the first word alone also occurs at the start) |

An exact repetition at the join can delay or hide characters until
[`TextEvent::End`](../crates/codenomad-client/src/content/text.rs) supplies
the whole part. For text beyond the live budget, follow
[final settlement](#execution-ended-but-the-last-message-is-incomplete).

### Returning to Latest during a reply

While offline or reconnecting, [**Latest**](../packages/rune-app/src/main.rs)
scrolls to the end of the loaded window. The [offline case](../packages/rune-app/src/timeline/tests/full_history.rs)
keeps the failed page's retry direction and the existing reader demand.

When [**Latest** needs a fresh page](../packages/rune-app/src/chat/reader/lifecycle.rs),
trace `JumpLatest` in the [reader](../crates/codenomad-client/src/recovery/reader/sync.rs).
The read starts only when `rx.is_empty()`. A backlog can delay it.
Once it starts, new text can arrive during the read. The reader can
[admit the live page](../crates/codenomad-client/src/recovery/reader/fence.rs)
if the history and interruption revisions still match and `newer` is absent.

In the [live SSE test](../crates/codenomad-client/src/recovery/wake_tests/live_sse_reconciliation.rs)
`latest_resumes_live_updates_while_the_reply_keeps_streaming`, watch
`ReaderNavigation` for message `tail`:

1. `B` arrives during the window read. Both the page and the native
   message list contain `AB`. The reader sends `preview: true`.
2. `C` arrives while the reader checks session activity. The same page
   arrives with `preview: false` and `running: true`. [UI dispatch](../packages/rune-app/src/chat/events/dispatch.rs)
   converts this event to `ReaderSync` while its history fence is current.
3. Send `D`. Expect live deltas `C`, then `D`. The [overlap check](#reconstruct-the-overlap)
   holds `B`, matches it to the end of `AB` when `C` arrives, then
   passes `D` through.

**The reply starts in the middle.** Compare the history page with
[`complete_open_reply`](../crates/codenomad-client/src/backend/window.rs).
When the page reaches the live end and its last assistant row is unfinished,
the helper allows two seconds for a native `message?limit=4&order=desc`
read. On `JumpLatest` with an active reading lane, this happens before
the preview. Other syncs try it after missed events or when the page
has no unfinished assistant row already present by ID in the resident window.
The [merge](../crates/codenomad-client/src/content/merge.rs) can extend an
open prefix for a matching message. On timeout or a failed read the
reader keeps the history page. Check the next end event and settled history.

If the preview is visible but [paging still waits](SESSION_HISTORY_SCROLL.md#earlier-messages-are-missing-at-the-top),
check the second event. In the [preview expiry test](../packages/rune-app/src/chat/reader/tests/preview_and_bookmarks.rs),
two successive previews expire back to `confirmed` and its original
`can_older` value.

## Execution ended but the last message is incomplete

The activity indicator can go idle before the final history page arrives.
On a live reader, the [execution event handler](../crates/codenomad-client/src/recovery/transport/stream_events.rs)
publishes `ObservedRunning { running: false }` and schedules a read. To trace
what actually reaches the transcript, follow the next `ReaderSync` in the
[two recovery fixtures](../crates/codenomad-client/src/recovery/tail_catchup_tests/regressions.rs).

### A large reply pushes earlier text out of the window

In `evicted_text_does_not_block_settlement_of_a_late_tail`, the stream starts
three assistant rows: `old`, `pivot`, `late`. The first and last receive text
larger than `LIVE_TEXT_BUDGET`. The reader records text still awaiting
confirmation in `owed`, keyed by message ID and text ordinal.

| Read after execution ends | What to check |
|---|---|
| `latest` returns `old`, `pivot` and an idle session. | The history service already has `old`. The client bounds the resident window. The newer `late` text still needs confirmation. |
| `around` returns `pivot`, `late`, with an older cursor naming `pivot` and no newer cursor. | The settled `ReaderSync` contains both rows in order, the full `late` fragment and an older cursor for paging back. |

In [`apply_sync_page`](../crates/codenomad-client/src/recovery/reader/sync.rs),
inspect the incoming rows **before** merging live content.
[`evicted_live_prefix`](../crates/codenomad-client/src/recovery/reader/dedup.rs)
can retire pending text for rows before the first shared row only when:

- the page reaches the live end and `older.messageID` names its first row;
- that row occurs after at least one resident row;
- the [shared message IDs keep their order](../crates/codenomad-client/src/history/join.rs).

If any check fails, this step retires nothing. After the merge,
`retain_unclosed_owed_text` removes entries whose matching text part has
`TextProvenance::Closed`. A missing part stays pending. When a quiet live
read transitions from busy or terminal to idle with text outstanding, the
reader defers publication and schedules another read after 100 ms. After
three such deferrals, another unresolved read returns
`text settlement remains unconfirmed`.

### The user was reading older messages

In `paging_back_to_live_settles_an_execution_finished_in_history`, execution
ends while the oldest page still has a newer cursor. The
[historical event handler](../crates/codenomad-client/src/recovery/transport/native_events.rs)
records the pending execution check. When the user pages forward, the
accepted `after` page reaches the live end but still shows a `running` tool.
[Page admission](../crates/codenomad-client/src/recovery/reader/pages.rs)
checks `needs_settlement()` and schedules a refresh. The next `around` read
returns the tool as `completed`. Compare the tool call ID across these two
responses. Execution and tool retries use [their own backoff](../crates/codenomad-client/src/recovery/reader/reconcile.rs).

## A subagent report arrives before history

Suppose the same child returns `Done` twice with state `completed`. How
does the reader know whether history already contains the second result?

1. For `session.synthetic`, [`decode_native`](../crates/codenomad-client/src/wire.rs)
   takes `data.messageID` or falls back to the event ID. It limits text to
   256 KiB and [decodes the report](../crates/codenomad-client/src/content/subagent.rs).
2. Before inserting a new live row, the [reader](../crates/codenomad-client/src/recovery/transport/native_events.rs)
   counts resident reports with the same child, state and body. Here
   `prior_matches` is one. `owed_synthetics` tracks up to 16 pending rows
   when the filter allows tasks.
3. On a [live-tail refresh](../crates/codenomad-client/src/recovery/reader/sync.rs),
   an exact ID match settles the entry. For IDs outside the `msg_` prefix,
   [reconciliation](../crates/codenomad-client/src/recovery/reader/dedup.rs)
   also accepts a match count above `prior_matches`. Here one identical
   report is insufficient; two suffice.

The [reader fixture](../crates/codenomad-client/src/recovery/reader/tests.rs)
shows how a missing pending row can survive a refresh within page limits.
The [retry schedule](../crates/codenomad-client/src/recovery/reader/reconcile.rs)
bounds that tracking. For the visible result, follow
[the launch and its card](RUNE_MODULES_TRANSCRIPT.md#matching-a-report-to-a-subagent-launch).

## If the fragment never reached the reader

Start with the scope of the gap. If one subscriber fell behind while its sibling
kept reading, inspect `close_overflow` on the client. If a workspace received
an `error`/`connected` status pair, check [routing and resynchronization](../packages/server-rs/src/events/bridge/routes.rs):
the server can request a fresh read when it cannot establish ownership.
If the shared routing queue exhausted its budget, follow the
[relay](../packages/server-rs/src/events/bridge/lanes.rs) as it reopens the upstream
subscription. See [the relay contract](OPENCODE_COMPATIBILITY.md) for retry limits
and [session recovery](SESSION_RECOVERY.md) for how the client restores state.
