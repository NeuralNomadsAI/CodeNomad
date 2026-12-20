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

## If the fragment never reached the reader

Start with the scope of the gap. If one subscriber fell behind while its sibling
kept reading, inspect `close_overflow` on the client. If a workspace received
an `error`/`connected` status pair, check [routing and resynchronization](../packages/server-rs/src/events/bridge/routes.rs):
the server can request a fresh read when it cannot establish ownership.
If the shared routing queue exhausted its budget, follow the
[relay](../packages/server-rs/src/events/bridge/lanes.rs) as it reopens the upstream
subscription. See [the relay contract](OPENCODE_COMPATIBILITY.md) for retry limits
and [session recovery](SESSION_RECOVERY.md) for how the client restores state.
