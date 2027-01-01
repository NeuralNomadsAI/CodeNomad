# Rune modules: transcript, history and media

Part of [RUNE_MODULES.md](RUNE_MODULES.md).

### Transcript, history and media

- The Files reader keeps a `StageZoom` per image. It uses `rune_kit::image_zoom::Stage::build_auto` for the initial measurement, then passes the space above the floating controls to `Stage::build`. Rune tracks both rectangles so the fit and pan bounds follow reader resizes. [Enlarged transcript images](#switching-images-while-a-read-is-pending) use `Preview::build_auto` with the native zoom and close controls. `chat/media.rs` owns `ImageZoom` and `chat/actions.rs` advances its glide. Both views use `Kit::metrics.image_zoom`.

- `chat/reader/` admits bounded history, fences late completions and reconciles with the native stream. Cold prefetch requires an agreeing server, native session, project, directory and undo boundary. A gap or streaming activity leaves the placement-checked first window provisional. Live history governs mutations, prompt receipts and attachment admission. A parked tab retains its observer but releases reader state and resumes around the top reading anchor or tail. Start passive panel and outline reads after the foreground conversation draws its first window, empty state or error.
- `chat/session_cache.rs` retains settled warm snapshots (up to 120 rows and 4 MiB per session on native, 2 MiB on WebAssembly), including message parts. On native desktop, total warm retention is sized to ~1.5% of physical memory (clamped to 32–512 MiB) without a fixed session-count cap; mobile keeps up to 12 sessions and 24 MiB, and WebAssembly keeps up to 12 sessions and 8 MiB. The separate prose-only startup snapshot retains up to 12 sessions, 32 rows and 48 KiB per session; the native disk file is capped at 1 MiB (`chat/session_cache/disk.rs`).
- `chat/reading/` and `timeline/` own bookmarks, directed edge paging and jump cancellation. **Hold long assistant replies** detaches following when the start of the active reply would scroll out and allows a return to the tail while it streams (`chat/reading/long_reply.rs`). The rail follows the last drawn block at the live bottom, and the first one otherwise. Outlines restore as bounded checked structure with per-open-session invalidation, and revalidate by checkpoint. Hover/keyboard previews use resident text or cancellable `outlinePreview` batches. The non-modal search separates literal and ranked broker reads, checks current filtering and placement on a jump, and can open the matching tool/reasoning content without changing saved filters.
- `chat/transcript.rs` and `chat/tools/` display ordered native text, reasoning and tool snapshots. Live deltas retain native identity and phase; bounded authoritative history repairs missing transitions. Filters preserve the visible message-relative reading anchor and keep pending input tools reachable. Token lines group relevant assistant steps and format counts in the active locale. Tool source, ANSI output, JSON, diffs and Mermaid use bounded presentation and preserve copyable native content. Expanded root running shell/bash cards with a valid `metadata.shellID` and empty `metadata.output` stream live output by cursor through `chat/tools/live_shell.rs` (256 KiB tail per card, up to 8 cards, visible read lane with transient backoff, silent stop on 404/405/501, and last live text preserved across pending backfill until authoritative final output arrives). Native inbox entries at the live tail reconcile independently of history and retain an edit/recovery slot when an in-flight cancellation meets a changed draft.
- `chat/media.rs` and `chat/attachments.rs` keep image sources, filenames and owned download authority separate. `chat/document/local_images.rs` can match an exact normalized absolute path to a completed tool image in the owning conversation. A relative suffix must resolve uniquely and requires complete history: the root history must be attached with no older pages, and a child uses its own verified tool history with no older pages. Unmatched paths fall back to their labels. Public HTTP images load without credentials or a referrer, and Web requires CORS for bytes. Passive raster decoding enforces format, byte and dimension bounds. Owned images can use [deferred references](ARCHITECTURE_BOUNDARIES.md#deferred-transcript-media). Attachment enlargement is keyboard-operable and restores focus on close.
- Permission receipts are demand-loaded read-only annotations: visible message rows request anchored receipts, and the session disclosure shows unanchored receipts. Automatic refresh starts each mounted scope at its first page. **Load more decisions** follows the latest server cursor one page at a time, including through empty pages. Hidden tabs retain invalidations and suspend reads. See [Reviewing a permission patch](#reviewing-a-permission-patch) for dock patch approval and denial. Native answers preserve free text across display reveals.
- Inbox entries appear in authoritative order at the live tail; committed history wins over overlapping rows. Cached entries stay inert until the active reader generation has revalidated the inbox. One in-flight queue mutation disables its controls. An edit cancellation that settles after the draft changes or the conversation suspends saves the cancelled text in the original conversation's recovery slot.

### When attachment names appear before their thumbnails

In the [binding tests](../packages/rune-app/src/chat/media/binding_tests.rs),
`m_visible` already contains `alpha.png` and `beta.png` when the conversation
first renders. Keep the viewport still. Compare the two `prefetched_visible_attachments`
cases: one delivers `Event::Connected` after the first frame, the other
renders several frames after switching from `ses_prev` to `ses_short`.

1. **Before connection**, expect zero `session-attachment` reads.
   [Switching sessions](../packages/rune-app/src/chat/actions/lifecycle.rs)
   unbinds the previous backend. For a deferred attachment,
   [`attachment_chip`](../packages/rune-app/src/chat/media/view.rs) can
   show the filename immediately. It installs `on_visible` only when
   `presentation_active` and `can_observe` both hold. A pending session
   selection also blocks reads.
2. **On connection**, [`handle_connected`](../packages/rune-app/src/chat/events/connection.rs)
   renews the input scope and binds the backend. In
   [`observation_key`](../packages/rune-app/src/chat/media.rs), the scope,
   binding generation and observation flag join the image storage key.
   The new key lets Rune report visibility again at the same scroll position.
   The callback checks the scope and generation before starting a read.
3. **After connection**, look for both `-enlarge` buttons and exactly two
   attachment requests for `ses_short/m_visible`, one each for ordinals
   `0` and `1`. A request for `ses_prev` points to a stale binding;
   one for `m_offscreen` means the fixture fetched `off.png` outside the viewport.

For a reconnect, follow `terminal_ruptures_block_stale_reads_and_resume_after_real_bind`.
Clear the attachment log and close the incoming channel. The log stays
empty until a fresh connection triggers both reads again.

#### Which tabs lose access when a connection expires?

In the [two-server fixture](../packages/rune-app/src/chat/media/binding_tests/connections.rs),
tabs 0 and 1 share a connection to `srv-a`. Tab 2 uses `srv-b`. Both
servers call the workspace `owned` and the session `ses_short`. Clear
both attachment logs and expire tab 0 while tab 2 is active.

1. Compare the picture backend with the expired client using
   [`same_connection`](../crates/codenomad-client/src/http/auth.rs).
   [`authentication_required`](../packages/rune-app/src/settings/connection.rs)
   requests revocation before comparing the expired client with the current
   connection. Check that tab 2 keeps both enlargement buttons
   without a fresh read. Revisit tabs 1 and 0: expect zero reads on A.
2. Repeat with tab 1 active. [`poll_cached`](../packages/rune-app/src/workspace/state/observation.rs)
   parks the active tab while processing tab 0. [Settings](../packages/rune-app/src/settings/mod.rs)
   records the expired client during that interval. When the
   [workspace poll](../packages/rune-app/src/workspace/state/polling.rs)
   restores the workspace, `resume_workspace_picture_unbinds` repeats the
   check across the active transcript, cached tabs and stashed temporary tab.
   On tab 1, `assert_pictures_unbound` expects no backend, zero decode
   slots and zero live `-enlarge` buttons. The [shared helper](../packages/rune-app/src/chat/media/binding_tests.rs)
   `live_media_keys` skips elements marked `exiting`.
3. Replace A's client while tab 0 is cached. In
   [`renew_connection`](../packages/rune-app/src/workspace/state/lifecycle.rs),
   follow `rebind_after_send` for the saved session. Expect zero reads on
   the old connection and two visible attachments after the new binding.

For a catalogue `Stopped` event, inspect
[`unbind_stopped_pictures`](../packages/rune-app/src/workspace/state/panel_state/detached.rs).
It matches the workspace ID and, when available, the catalogue connection.
Check the picture binding directly: `deliver_detached_events` also reports
events handled by Git, Files and status services.

### Switching images while a read is pending

Open `First.png` with **Enter** in the [navigation tests](../packages/rune-app/src/chat/media/navigation_tests.rs).
At fit scale, **Right** skips `Notes.txt` and shows `Second.png`. In Hebrew,
**Left** advances. [The key handler](../packages/rune-app/src/chat/media/view.rs)
consumes both bare arrows while zoomed. **Escape** fits the image again.
At fit scale, **Escape** closes the preview and returns focus to `First.png`,
even after visiting other images.

[`GalleryScope`](../packages/rune-app/src/chat/media/gallery.rs) collects images
as they appear in one response or attachment group. Navigation stops at
the ends. Each tool call in a [child task](../packages/rune-app/src/chat/tools/task/steps.rs)
has its own gallery.

In the HTTP fixture, `A.png` and `C.png` are ready. `Slow.png` sits between
them. Trace [`step_preview`](../packages/rune-app/src/chat/media/full_res.rs)
with the current and pending indices side by side:

1. Open A. The server sees no request for Slow.
2. Step forward. `GET /slow.png` starts and A stays visible. Step back
   before the reply. The request disconnects and A stays selected.
3. Step forward twice. The second step starts from the pending index,
   reaches C and cancels the new read for Slow. `promote` advances the
   generation, clears the pending target and resets zoom.
4. `Shared.png` reuses the visible row's read. The decoder can finish
   between looking up the image and deciding whether to fetch it. While
   the row still holds the image, let [its poll](../packages/rune-app/src/chat/media/poll.rs)
   consume the result. `Broken.png` exercises this order on a decode error:
   only `Missing.png` should reach the server. Its `404` moves to C;
   stepping back skips both failed items and returns to A.

For a disappearing source, follow the [ownership tests](../packages/rune-app/src/chat/media/authority_tests.rs).
Remove the child while `ChildB.png` is loading. The second **Right**
lands on C exactly once. Removing the source of the **displayed** image
closes its preview. At the end of the [window poll](../packages/rune-app/src/main.rs),
[`reconcile_preview`](../packages/rune-app/src/chat/media/poll.rs) checks
the transcript revision and row count, child generation, queue revision,
detached state and child epochs. This catches a queued prompt removed
after media polling. Leaving the conversation cancels pending preview reads.

### Downloading a transcript attachment

Open the [attachment fixture](../packages/rune-app/src/chat/attachments/tests.rs)
with `Inline.png`, `Local.png`, `Bad.png` and `Notes.txt`. Only `Inline.png`
has a download button. Its valid inline image is available without a backend.
The two `file:` URLs and the invalid image bytes supply no downloadable source.

[`download_source`](../packages/rune-app/src/chat/attachments.rs) prefers a
[stored file reference](ARCHITECTURE_BOUNDARIES.md#deferred-transcript-media) when present.
`Reader::request_source` checks that the source still belongs to the transcript,
then acquires a preview read permit. Follow two ways to lose the source:

- **While waiting for bytes:** remove the message. `poll` cancels the pending
  read before starting a save, even if a result is waiting.
- **While the desktop save dialog is open:** the callback checks the input
  scope. `confirm_save_dialog` checks the active save token and source again
  before starting the write. Dismissing an older dialog leaves a newer save
  alone. Web uses `download_file` directly.

### Matching a report to a subagent launch

Open the first card in the [two-launch fixture](../packages/rune-app/src/chat/tools/task/tests.rs).
Both launches use the same child session and call ID. The first card shows
`Bounded prompt` and `First result`. The [transcript](../packages/rune-app/src/chat/transcript.rs)
hides the synthetic rows that carry the reports.

| Time | What arrives |
|---|---|
| 10 | First launch acknowledged |
| 20 | `First result` |
| 30 | Second launch acknowledged |
| 40 | `Second result` |

For a completed `task` or `subagent` tool whose metadata still says `running`,
the [card renderer](../packages/rune-app/src/chat/tools/render/body.rs) uses
[`resolve_delivery`](../packages/rune-app/src/chat/tools/task/delivery.rs) for two decisions:

- **Body.** Starting at the tool's start time (or message creation time),
  find the first report for this child. The next launch strictly after that
  report ends the interval. Use the latest report inside it, breaking ties
  by row ID. Here the first card's interval ends at 30. Until a report is
  available, the output stays empty.
- **Status and end time.** Look for the latest report at or after the child's newest
  launch. Between 30 and 40, the first card can still show `First result`
  while the child is running. A `completed` report settles the status;
  `error` and `cancelled` both map to the error state.
  Each timer measures from its own tool start to the terminal report's
  creation time. In the [duration test](../packages/rune-app/src/chat/tools/render/tests/duration_clock.rs),
  launches 15 seconds apart share an end time. The cards show `21s` and
  `6s`. For other tools, check [the call's own timer](STREAMING.md#the-tool-timer-stops-before-the-result-arrives).

If a result disappears after a refresh, follow
[the live report into history](STREAMING.md#a-subagent-report-arrives-before-history).
For a nested card, inspect the parent child's retained steps and reports
instead of the top-level message list.

### Reviewing a permission patch

Start copying a long patch. While the clipboard operation is pending, replace
the patch on the same permission request. The clipboard can receive the old
text, but approval must stay locked for the new patch. Follow
`copy_completed_after_replacement_cannot_review_the_new_patch` in the
[dock tests](../packages/rune-app/src/agent/shortcut_tests/diff_review.rs).

- **Read and copy.** Deferred patches load for the selected request in
  [`permissions_sync.rs`](../packages/rune-app/src/agent/permissions_sync.rs).
  [`permission_diff.rs`](../packages/rune-app/src/agent/permission_diff.rs)
  splits patches into pages of up to 10,000 UTF-16 units. One page meets the
  review requirement immediately. For a longer patch, reach the final page
  or copy the full text successfully. A NUL character disables the copy path.
  `reconcile` replaces the review when the fingerprint changes. The callback
  holds only a weak reference to the original review's copy state.
- **Approve or deny.** Buttons (`allow_once`, `allow_always`, `reject`) and
  shortcuts in [`view.rs`](../packages/rune-app/src/agent/view.rs) call
  `reply_permission` ([`actions.rs`](../packages/rune-app/src/agent/actions.rs))
  to queue `PendingJob::Act` on [`worker.rs`](../packages/rune-app/src/agent/worker.rs).
  `can_reply_permission` requires `Review::can_approve` and blocks `Deferred` or
  `Unavailable` patches. Denial checks `can_reject_permission` alone, stays
  available, and sends `diff = None`.
- **Client and relay.** In
  [`agent_api/actions.rs`](../crates/codenomad-client/src/agent_api/actions.rs),
  approvals re-read pending state and send `x-codenomad-permission-review: v1`
  with the SHA-256 `x-codenomad-permission-diff` proof.
  [`finalize.rs`](../packages/server-rs/src/opencode_proxy/mutation/finalize.rs)
  and [`controls.rs`](../packages/server-rs/src/opencode/controls.rs) recheck
  the exact pending request (`404`) and proof (`400` missing,
  `409 permission_diff_changed` on mismatch). Denial skips the pre-read and
  diff proof. The server uses `read_denial` to check the request and session
  IDs while streaming the response.
- **Witnesses.**
  [`diff_review.rs`](../packages/rune-app/src/agent/shortcut_tests/diff_review.rs)
  tests dock gestures against `PendingJob` and a memory clipboard. HTTP
  revalidation, `409` conflict and streaming denial live in
  [`permissions_tests.rs`](../crates/codenomad-client/src/agent_api/tests/permissions_tests.rs)
  and [`session_controls.rs`](../packages/server-rs/src/auth/remote_tests/session_controls.rs).

### Choosing a message action

Suppose the transcript contains a saved user prompt, its completed reply and a
new reply still streaming. Check [which actions the row offers](../packages/rune-app/src/chat/message_actions/menu.rs)
before tracing the request. With settled history, the earlier prompt can
still offer Fork and Undo, and the completed reply can offer Fork. An
optimistic user row and the unfinished reply are ineligible fork targets.
The [streaming fixture](../packages/rune-app/src/chat/message_actions/tests/fork_and_streaming.rs)
compares these rows in the same frame.

The [action checks](../packages/rune-app/src/chat/message_actions/state.rs)
also require a current selection and authoritative history. During a
provisional preview or a pending reconnect sync, visible rows can still be
waiting for confirmation. Keep disabled menu entries inert and explain their state.

- [**Fork after this message**](SESSION_HISTORY_UI.md#forking-from-an-existing-message)
  copies context through the chosen message. Rune checks the returned
  boundary before opening the new conversation.
- [Undo from a user message](SESSION_DRAFTS_RECOVERY.md#undo-and-redo-on-a-message)
  stages a revert in the same conversation.
  The [receipt handler](../packages/rune-app/src/chat/message_actions/dispatch.rs)
  can replace an existing unsent draft with the original prompt text.
  It checks the input scope, [draft text, attachments and Shell mode](../packages/rune-app/src/composer/actions/mod.rs)
  and whether the composer device is busy. Redo clears the confirmed boundary.
- [**Remove tools and reasoning from this response**](SESSION_PRUNING_SAFETY.md#message-prune-flow)
  waits for idle. Pruning confirms the preview, indices and revision,
  then reloads native history after
  the write attempt.
