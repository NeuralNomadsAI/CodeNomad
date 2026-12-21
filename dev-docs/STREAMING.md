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
   tracing a display problem into the renderer.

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

[History sync](../crates/codenomad-client/src/recovery/reader/sync.rs) records
`stamp` before reading. For a non-quiescent page it builds
[`OverlapSnapshot`](../crates/codenomad-client/src/recovery/reader/dedup.rs)
from the returned rows **before merging resident content**. Otherwise text
already on screen could make an empty saved part look populated.

When `live_version` has advanced, the overlap covers `stamp < v <= live_version`.
Within that interval `is_overlap_delta` suppresses deltas for recorded parts of
incomplete assistant rows. It compares part identity, without comparing strings.
Reasoning with a positive unit count qualifies even when its text is empty.
The first later stream event reaching this check clears the overlap. A repeated
letter after the boundary can therefore be a legitimate continuation. The fixture
sends `Chunk1` after the overlap and checks that the reader emits it.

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
[the launch and its card](RUNE.md#matching-a-report-to-a-subagent-launch).

## If the fragment never reached the reader

Start with the scope of the gap. If one subscriber fell behind while its sibling
kept reading, inspect `close_overflow` on the client. If a workspace received
an `error`/`connected` status pair, check [routing and resynchronization](../packages/server-rs/src/events/bridge/routes.rs):
the server can request a fresh read when it cannot establish ownership.
If the shared routing queue exhausted its budget, follow the
[relay](../packages/server-rs/src/events/bridge/lanes.rs) as it reopens the upstream
subscription. See [the relay contract](OPENCODE_COMPATIBILITY.md) for retry limits
and [session recovery](SESSION_RECOVERY.md) for how the client restores state.
