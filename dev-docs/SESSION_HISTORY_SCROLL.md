# Session history: transcript scroll ownership and excerpts

Part of [SESSION_HISTORY_UI.md](SESSION_HISTORY_UI.md) and [SESSION_HISTORY_NAVIGATION.md](SESSION_HISTORY_NAVIGATION.md).

### Transcript scroll ownership

`packages/rune-app/src/chat/reading/` and `packages/rune-app/src/timeline/view.rs`
preserve the reading passage during paging, rail reflow and streaming.
Passage restoration uses the top row from the current scroll generation.
During reflow, either the scroll viewport or the drawn bounds can report
the new size before layout commits. A temporary bottom clamp during this
interval keeps the reading anchor. Live follow can hold at the start of a
long reply. Latest and an [accepted local send](#where-does-the-reader-land-after-send)
resume following.
[Window admission](../packages/rune-app/src/timeline/navigation.rs)
(`input_precedes_admission`) and [automatic rail reveals](../packages/rune-app/src/timeline/navigation/poll.rs)
(`poll_reveal`) yield to queued Rune UI input.

A poll that needs an instant commit defers the start of the glide.
In the [touch fixture](../packages/rune-app/src/timeline/tests/rail_touch.rs),
measure the 50 ms wake from the frame that starts the glide toward `tp-0`.
A tap between markers stops the rail in place. The next check lets it
resume toward the active marker. The fixture uses a local notification
and disables the [outline refresh](../packages/rune-app/src/timeline/poll.rs)
to keep network timing out of the measurement.

#### Earlier messages are missing at the top

Check `history_error` first. It suspends automatic paging. Once online,
use [**Retry** in the composer](../packages/rune-app/src/composer/view.rs).
For a failed page, [`older`](../packages/rune-app/src/chat/reader/pages.rs)
uses `page_retry` before defaulting to `Before`. In the [disconnect test](../packages/rune-app/src/chat/reader/tests/pagination_and_search_sync.rs),
`After` and `Oldest` keep their direction whichever arrives first:
`PageFailed` or the disconnect. A fresh read keeps the interrupted request
on offer while there are more rows on that side. Reaching the edge or
changing the content filter clears it. A visible parked reader takes precedence
and uses [its own retry](../packages/rune-app/src/chat/reader/lifecycle.rs).

**Did the gesture request a page?** Compare the [two edge handlers](../packages/rune-app/src/timeline/view.rs)
at offset zero:

| Gesture | Where to look |
|---|---|
| Scroll up from inside the page. | `observe_history_scroll` sees the offset decrease. The theme's [`user_scrolled`](../crates/rune-theme-codenomad/src/timeline/mod.rs) counts direct input even on an instant frame. At the measured top (offset ≤ 0.5), the observer records `Before` for the [next call to `poll_edge`](../packages/rune-app/src/main.rs). |
| [Turn the wheel up at the top](../packages/rune-app/tests/probes/native_store.rs). | `observe_history_wheel` checks the existing position and wheel direction. A mostly vertical wheel event can request `Before` immediately if the [viewport](../packages/rune-app/src/chat/reading/viewport.rs) passes it through and momentum is off. The offset can stay at zero. |

In the [wheel tests](../packages/rune-app/src/timeline/tests/edge_wheel_burst.rs),
each burst produces one `Command::Page`: `Before` at the top or `After`
at the bottom of detached history. Programmatic positioning, coasting
to the top and elastic return produce none. In the [touch tests](../packages/rune-app/src/timeline/tests/anchors_and_paging.rs),
releasing the finger keeps the pending read. Dragging back cancels it
even while the offset is still negative.

**Where did the request stop?**

1. [UI](../packages/rune-app/src/chat/reader/pages.rs): `request_page`
   stops at `paging`, `stream_offline` or an active **Latest** preview.
   With a reader, check for `Ready` or `Streaming`. `Before` requires
   `can_older` and stops at `reconnect_sync_pending()`. `After` needs a
   reader on detached history. A full command channel can leave `paging`
   true while the send waits for space.
2. [Client](../crates/codenomad-client/src/recovery/reader/pages.rs):
   check the cursor, open and active reader and upstream connection.
   Compare the two tests with `dirty` set. `dirty_live_window` rejects
   `Before` but allows `Oldest`. In `older_messages_load_while_a_reply_is_being_written`,
   `streaming_reconcile` permits `Before` and the page contains `old`, `live`.
   A historical window also permits a neighbor read during a pending
   refresh. A neighbor must advance its cursor.
   For two nonempty windows, the [overlap check](../crates/codenomad-client/src/history/join.rs)
   looks for the resident first row on `Before` or last row on `After`.
3. [Installation](../packages/rune-app/src/chat/events/dispatch.rs):
   `PageOffered` still needs an open ticket and [current history revision](../crates/codenomad-client/src/timeline/jump.rs).
   `PageFailed` on the current ticket records the retry direction.
   An earlier [reader sync](../packages/rune-app/src/chat/events/sync.rs)
   keeps the pending request in place.

**Did the page change but the view stay put?** Compare the installed
message IDs with the [rows that pass the filter](../packages/rune-app/src/chat/transcript.rs).
For `Before`, `install_page` anchors the first visible message shared
with the new page. Check [its position after each read](#where-does-the-reader-land-after-send).

#### Where does the reader land after Send?

In the [composer test](../packages/rune-app/src/composer/aside_and_focus_tests/focus_and_typing.rs),
press Page Up. An empty draft sends nothing and keeps the reader above
the bottom. Sending `New question` returns to the end. Press Page Up
again: appending `reply` leaves the reader above the bottom.

For a typed prompt, [`enqueue_input`](../packages/rune-app/src/composer/actions/send.rs)
can accept the command even while it [waits for channel capacity](PROMPT_DELIVERY.md#two-places-a-prompt-can-wait).
The composer calls [`follow_sent`](../packages/rune-app/src/chat/reader/lifecycle.rs)
after inserting the optimistic row for `Steer`. A queued follow-up also
targets the end before its row arrives. If a preview covers the transcript,
check the saved `Latest` bookmark. Verify [delivery by message ID](PROMPT_DELIVERY.md#which-evidence-settles-the-attempt)
separately.

If reconnection takes the reader back to an old message, compare two tests:

1. **Pending destination.** The [offline send test](../packages/rune-app/src/chat/reader/resume_tests/send_offline.rs)
   installs a window with the live end and sets `offline_send`. Calling
   `follow_sent` changes the pending request from `Around("old")` to
   `Latest` and records the manual scroll sequence. In this state,
   [`blocks_send_while(true)`](../packages/rune-app/src/chat/reader/mod.rs)
   returns false. The [composer](../packages/rune-app/src/composer/actions/send.rs)
   still checks for a pending or unconfirmed send.
2. **Visible passage.** In the [reconnect test](../packages/rune-app/src/chat/reader/resume_tests/manual_scroll_resume.rs),
   scroll away from `cached-20` during a pending resume. Reconnect before
   `ReaderSync` arrives. The top row after sync must match the one reached
   by scrolling. [`reconcile_bookmark_for_sync`](../packages/rune-app/src/chat/reader/reconcile.rs)
   checks for a newer gesture and keeps the measured passage when the
   returned page contains it.

Before sending, the [private OpenCode probe](../packages/rune-app/tests/probes/real_history.rs)
waits for the reader to install the live window. A preview can already
contain all 200 rows. Before each older page, [`wheel_older`](../packages/rune-app/tests/probes/native_store.rs)
positions the view at the top, then turns the wheel up and checks `paging`.
Check that the overlapping row stays in place and that the pages start
at indices 216, 32 and 0 in the stored history. Wait for the live window
again after **Latest**.

Both this probe and the [recovery probe](../packages/rune-app/tests/probes/recovery.rs)
start above the bottom, verify that Send reaches the end, then scroll back
to the first loaded row. Measure drift from **that** position.
With the [synthetic fixture](../packages/rune-app/fixtures/recovery-fixture.mjs),
the probe checks `message-00400` after the first delta, transport recovery,
replay and upstream reconnection. Each offset must stay within half a point.
Removing that row triggers one fresh `latest` read. Count one prompt across
the whole run. The private OpenCode probe checks each sampled frame.

The [private fixture](../packages/rune-app/fixtures/real-history-fixture.mjs)
also checks the exported turn: one user message, one assistant reply and
a successful `idle` marker. The export has 603 rows in total. From index
400, expect 203 stored rows and 202 in the filtered window. Compare every
retained ID and text in order.

#### The last 60 messages are hidden

In the [compact window fixture](../packages/rune-app/src/chat/transcript/first_frame_tests/sparse_tail.rs),
140 Markdown messages precede 60 hidden `read` calls. On the first frame
with these messages, the list must reach the bottom and earlier messages
must fill the viewport. Check both: the scroll position alone can miss a gap.

Follow the two estimates that [`rows`](../packages/rune-app/src/chat/transcript.rs)
passes to the [virtual list](../crates/rune-theme-codenomad/src/transcript/rows.rs):

1. The [tail sample](../packages/rune-app/src/chat/transcript/height_estimate.rs)
   can raise the list-wide estimate for tall messages. Here the sample
   contains only hidden calls, so the list keeps its default estimate.
2. [`empty_row_estimate`](../packages/rune-app/src/chat/transcript/row_estimates.rs)
   still gives each completed, hidden row a one-point estimate before
   measurement. Zero would select the list-wide estimate again. A collapsed
   group keeps its header; only rows with nothing else to show qualify.
   Even a blank reply keeps the normal estimate while streaming.

If the viewport fills slowly, compare `total_builds` across layout passes
with `painted_builds` (nonempty builds) and `mounted` (rows in the final tree).
The fixture bounds all three and [checks coverage](../packages/rune-app/src/chat/transcript/first_frame_tests.rs)
at both edges and between rows. Its detached case targets `filtered-00100`
among 150 hidden rows. Neighboring messages must fill the viewport there;
the bottom check belongs to live follow.

#### A queued prompt disappears during a scroll

In the [wheel replay tests](../packages/rune-app/src/chat/reader/resume_tests/replay_inbox_and_queue.rs),
the reader is restoring a position on queued prompt A, followed by B.
Scroll down 40 px and remove A before the next frame. The top of B should
land 40 px above the top of the transcript, within 3 px in the fixture.

Compare the two ways A disappears. A remote
[inbox removal](../packages/rune-app/src/chat/events/content.rs) can arrive
first, or the [local cancellation](../packages/rune-app/src/chat/queue/sync.rs)
can finish before any inbox event. Both paths compare the old and new
queues before replacing the rows.

[`queue_replay_replacement`](../packages/rune-app/src/chat/reading/frame_restore.rs)
looks forward from A in the old queue for the first item still present
in the new one. It gives B an initial offset of zero. If no later item
survives, it chooses `Latest`. The [replay code](../packages/rune-app/src/chat/reading/replay.rs)
measures the changed layout and applies the accepted wheel movement from
the replacement position. This is how B ends up at −40 px.

For a position measured from the bottom, `bottom_live_row_offset` looks
backward for the last measured row. It checks queued prompts first on the
live page, skipping IDs already among the visible messages. A row anchor keeps the
gesture aligned when the layout changes. `FromBottom` uses the full
distance from the bottom for a measured row and clamps the absolute
offset for its fallback. Compare the [wheel and touch cases](../packages/rune-app/src/chat/reader/resume_tests/deferred_sync_gestures.rs)
when the history update and the gesture arrive in the same frame.

If the user chose Edit, follow the [withdrawn text](PROMPT_DELIVERY.md#where-did-the-queued-prompt-go-after-edit)
separately from the reading position.

#### A search result moves after a filter change

Center a match in a long message, change the Message content filter, then
cancel the jump before the new history window arrives. To explain where the
reader lands, distinguish the requested message from its position on screen.

1. [`refresh_for_filter_change`](../packages/rune-app/src/chat/reader/lifecycle.rs)
   clears prefetched history. When the timeline can resume centering the same
   hit, the reader requests its message with offset `0`. `resume_watching`
   records the manual scroll sequence alongside this provisional position.
2. [`cancel_jump`](../packages/rune-app/src/timeline/navigation.rs) calls
   `keep_search_position` before releasing the pending anchor. The timeline
   checks the hit ID and whether the transcript moved. The reader also checks
   that the manual scroll sequence still matches. If it does, a
   [live row measurement](../packages/rune-app/src/chat/reading/mod.rs)
   can replace the provisional offset.
3. Compare both orders in
   [`cancel_jump_preserves_centered_search_position_until_manual_scroll`](../packages/rune-app/src/chat/reading/passage_tests.rs).
   With a row starting at `−140` and the transcript starting at `100`, the
   saved offset is `−140 − 100 = −240`. Repeat with a manual scroll before
   cancellation. The bookmark stays at `0` in the fixture because cancellation
   skips the old measurement. Inspect [the scroll handler](../packages/rune-app/src/chat/reading/wheel.rs)
   for the user's new position; a pending scroll can advance the sequence
   before the viewport reports its offset.

If a switch from conversation A to B and back is involved, start at
[`bind`](../packages/rune-app/src/chat/actions/lifecycle.rs). Within a workspace
it retains per-session display state while clearing the row guards. The
`session_switch_a_b_a` case in the same fixture checks that leaving A closes
its pending lookup and returning keeps the stale jump and resize anchor cleared.

### Excerpt previews

Focus a timeline marker with the keyboard. Escape dismisses its excerpt
and leaves focus on the marker. In the [rail tests](../packages/rune-app/src/timeline/preview/tests.rs),
hovering opens the preview again, resizing dismisses it and a held touch
keeps it closed. Reading an excerpt leaves the transcript window in place.

If the excerpt is missing, follow these decisions:

1. [`preview_content`](../packages/rune-app/src/timeline/preview/format.rs)
   prefers a resident message matching the marker's kind, ordinal and
   continuation flag (formatting individual tools, subagents with loaded
   background reports, or the selected text run, capped at 4,096 UTF-16 units).
   Resident tool and subagent markers show a lightweight passive header (icon,
   title, detail or agent chip) above the bounded Markdown body. Otherwise it
   uses `tools`/`text` from the cached excerpt, where only subagents keep a
   header (icon and title).
2. `candidates` gives the visible target priority, then works outward from
   the center of the visible rail. It skips reasoning markers, repeated
   message IDs, resident messages and fresh cache entries. In the fixture,
   `marker-39` puts `message-39` first in a batch of 12.
3. The [client](../crates/codenomad-client/src/timeline/previews.rs) rejects
   duplicate or unexpected response IDs. The [server](../packages/server-rs/src/sessions/history/native/preview.rs)
   reads the batch in one transaction.
4. The cache treats both excerpts and missing entries from a successful
   response as fresh for 30 seconds. An absence recorded at 10 seconds
   is fresh at 20 and eligible again on demand at 41.
   Tabs share a 512-entry budget within one window. A changed request list
   cancels the previous read; a failed read keeps earlier excerpts.
