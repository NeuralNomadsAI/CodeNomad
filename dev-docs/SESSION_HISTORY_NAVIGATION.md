# Global timeline and bounded navigation

The authenticated Rust broker exposes three fixed read-only operations under
`POST /api/workspaces/:id/session-history/`: `outline`, `outlinePreview` and
`window`. It validates each request and response and rechecks placement and
staged revert after native I/O (`packages/server-rs/src/sessions/history/`).
Never expose generic RPC or SQL.

Plugin-fallback navigation reads and session attachment
reads reuse a verified database binding only for the same `ctx.storage` object,
resolved path, device and nonzero inode. Otherwise the plugin issues a fresh
`ctx.storage` challenge and checks its nonce through the read-only SQLite
connection (`packages/opencode-plugins/src/opencode/session-pruning/history-database.ts`).

## Native history reads

`POST /api/workspaces/:id/session-history/outline`, `outlinePreview` and
`window` (plain, `X-CodeNomad-User-Files: reference-v1` and filtered) read directly from the local daemon's SQLite database through
`packages/server-rs/src/sessions/history/native/` (bundled `rusqlite`, single
read-only transaction, `ROLLBACK` on exit) and fall back silently to the
bundled plugin on any binding doubt, unknown schema, busy/I/O error, unresolved
blobs directory for a disk media ref, size-limit ambiguity near byte ceilings
or unexpected row shape (logging one bounded cause line per action and daemon
generation to `history.native` without file paths or conversation content).
[Searches](SESSION_HISTORY_QUERIES.md#native-search), the `session-attachment`
download, a panel's `images`, `imageRead` and `imageReference`, the media
route's undo check (`outlinePreview`) and the lookup of the
[Images conversation](SESSION_PRUNING_RPC.md#images-conversation) are native
too; pruning runs on the plugin.

- **Attachments** (`user_files.rs`) give `sessionAttachment`'s answers for the
  download and its confirmation, under the database proof. They share the two
  search slots: a read waits for one at most half of the time its request has
  left, and at most 5 s, before the plugin answers. The route waits for plugin
  readiness only when it asks the plugin.
- **Image gallery** (`gallery/`, `gallery_image.rs`) gives the answers of
  `images` (`assets-gallery.ts` and its proof), `imageRead` and
  `imageReference`, split storage included, under the same database proof and
  slots. The page cursor is the plugin's, so either side continues it. One
  message is parsed at a time and only what the proof reads of it is kept. A generation's first 64 references
  are proven and the rest count as `otherRefs`, so an entry always fits a page. File names follow the daemon's path
  style; a shape whose Node path rules `gallery/paths.rs` leaves out goes to the
  plugin.

- **Filtered windows** (`window_filter.rs`, `window_scan.rs`,
  `window_assemble.rs`, `window_usage.rs`) give the plugin's answers: the same
  visibility and usage SQL, scan cap and byte budget. Selection holds only the
  kept rows' headers; each returned row is projected once to measure it and
  once to write it, so one message is held at a time. An assistant or `idle`
  row whose stored data, or one of its parts, exceeds 16 MiB is shown without
  the filter parsing it.

- **Oversized messages** differ from the plugin: the native reader never refuses
  a page for one row over 16 MiB (a user row read by reference: over 44 MiB, or
  whose text alone is over 16 MiB). The window returns its `id`, `type`, `time`
  and `tooLarge: true`, without content; the outline keeps its entry, its preview
  is empty, and Rune shows **Content too large to display.** in its place.

- **Candidate path**: mirrored from `database-path.ts` using the daemon's
  frozen environment (`daemon_environment_from_config`, `XDG_DATA_HOME`,
  `OPENCODE_DB`, `OPENCODE_DISABLE_CHANNEL_DB`) and the channel derived from
  a numeric `major.minor.patch` `endpoint.version`. The same daemon environment
  resolves the `blobs/` directory (`<opencodeDataDirectory>/blobs` when
  `OPENCODE_DB` relocates the database, otherwise sibling to the canonical
  database file). A set non-local `XDG_DATA_HOME` or a rooted, UNC, WSL,
  drive-relative or `:memory:` `OPENCODE_DB` is refused outright. Only loopback
  daemons with an attested PID, a non-WSL local binary, and a canonicalized
  local regular file are eligible. Resolved candidate paths, blobs directories
  and lasting negative causes (refused path, unknown schema) are cached per
  daemon generation; transient errors stay uncached.
- **The server's own `OPENCODE_DB`**: the daemon environment above leaves it
  out, while an OpenCode started outside CodeNomad may carry it. When the server
  process has it, the file it names (same path and `blobs/` rules) is a second
  candidate: the only one when the usual file is absent; otherwise one proof
  below stores one value, looks for it in both files and keeps the one holding
  it. An empty variable counts as absent. Remaining case: the variable set only
  in the terminal that started OpenCode. No OpenCode route gives its database
  path, so that database is not read and cleanup is refused.
- **Database binding proof** (`proof.rs`):
  1. Once per `(endpoint url, pid, version, generation, canonical path, file
     identity)` (cached in an 8-entry LRU), the daemon stores a fresh random
     value through `POST /api/experimental/space/write` (OpenCode 2.4.3 or
     later), and the value must be read back with its revision from the `space`
     table of the candidate file. Another database, or a copy made before the
     write, cannot hold it. The space `codenomad.database-proof` has one key,
     overwritten each time: one row, no deletion marker. One proof runs per
     daemon and file: it goes on when the request that started it stops waiting,
     ends with its daemon or after 30 s, and every read asking meanwhile waits
     for it within its own limit; a navigation read holds no slot meanwhile.
     While the plugin can answer instead, a window waits at most 3 s and
     searches, attachments and gallery reads at most 500 ms; otherwise a read
     waits until its request's deadline. A 404 or 405 is remembered for the
     daemon generation, apart from the resolved path, which `history::database`
     still returns; any other failure is retried by the next read. Two servers
     sharing one daemon can cover each other's value: a row at a later revision
     than the one just written is written again, once.
  2. On every read (zero extra HTTP calls), inside the same SQLite `BEGIN`
     transaction as the scan, `session_v2` must match the pre-read
     `GET /api/session/{id}` placement snapshot on `id`, `project_id`,
     `directory`, `workspace_id`, `time_created`, `revert.messageID`,
     and lower bound `db.time_updated >= before.time.updated`. After the scan,
     the existing `placement.latest()` call enforces upper bound
     `db.time_updated <= after.time.updated`, allowing live message appends
     during the read.
  - **Limits**: SQLite finds the write-ahead log by file name. On macOS and
    Linux, if the main file alone is replaced under a running daemon while its
    `-wal` stays, the new file is read through that log and passes the proof;
    this already corrupts the daemon's own database. Replacing the file with
    its `-wal` and `-shm` is refused, and Windows refuses the replacement
    itself. Custom-channel builds whose version omits a numeric
    `major.minor.patch` base, and external daemons whose `OPENCODE_DB` the
    server does not have, fall back to the plugin where it can answer.
- **Read-only WAL behavior**: connections open with `SQLITE_OPEN_READ_ONLY |
  SQLITE_OPEN_NO_MUTEX`, `busy_timeout = 1000 ms`, and `PRAGMA query_only = ON`,
  so the broker never creates, writes or checkpoints the main database file.
  Immediately before calling `sqlite3_open_v2`, the worker verifies that the
  daemon endpoint is current and its attested PID is alive, avoiding opens on a
  stopped database. While the daemon stays open, its read-write connection owns
  `-wal` and `-shm` and removes them on clean close after readers finish. If
  the daemon exits in the race window between the liveness check and open,
  SQLite in a writable directory creates a 0-byte `-wal` and a `-shm` file and
  leaves both on disk after the read-only connection closes (a read-only handle
  cannot unlink WAL sidecars until the next read-write close); in a read-only
  directory open fails with `SQLITE_READONLY` and falls back to the plugin.
- **Held outlines**: the server keeps each outline's header rows and projected
  entries in memory (`native/outline_cache.rs`), per daemon generation,
  database file identity, session and projection. Together they use at most
  1/128 of physical memory, least recently read dropped first; a conversation
  larger than that is dropped at the end of the page that crosses it. Every page
  compares, inside its read transaction, the session's `event_sequence.seq`,
  its newest message `seq` and the number of pruning receipts in `kv`:
  - all equal: held rows are served and only pages past them are read;
  - events advanced: rows before the newest held assistant step (and before
    the last 64 rows) are kept once a count over the `(session_id,seq)` index
    proves none was removed, and the rest is read again. A committed revert
    also re-reads the newest step it leaves;
  - receipts changed (a prune or trim of any conversation), a count mismatch, a
    missing table or a dropped database binding: everything is read again.

  This relies on OpenCode changing messages only in transactions that advance
  `event_sequence`, and rewriting in place only the newest assistant step
  (other rows' outline entries never depend on their content). A CodeNomad
  writer that bypasses events must commit a `pruning/receipt/` entry with its
  change. An edit of older rows that does neither stays unseen until the held
  outline is dropped.
- **Schema, post-processing and cancellation**: base-schema inspection and
  session/head witness checks run before split-storage inspection so an
  unrecognized database falls back rather than returning
  `blocked: unsupported_storage`. Blocking work runs on `spawn_blocking` under
  `OUTLINE_SLOTS` / `ResponsePool::HistoryOutline` (`outline`, `outlinePreview`)
  or `WINDOW_SLOTS` / `ResponsePool::HistoryWindow` (`window`), calling
  `rusqlite::InterruptHandle::interrupt()` when the request is dropped or times
  out. Native `window` payloads pass through the same streaming schema check,
  `reference-v1` validation, deferred media rewriting and session/revert
  conflict + `refs_valid` revalidation as plugin `window` responses, with the
  post-read timestamp bracket enforced on the native path only. Checkpoint
  digests and JSON payloads match the plugin across `outline`, `outlineLayout`,
  `outlineLayoutToolsV1`, `outlinePreview`, `window`, `windowUserFilesV1` and
  `windowFilteredV1`.
- **Waiting before the plugin**: a `window` waits for its native memory
  reservation at most half of the time its request has left, and at most 1 s,
  before taking the plugin's smaller one. The Images conversation, which no
  plugin answers, waits for the proof as long as the proof runs and for a slot
  up to 5 s, within its deadline. A read that falls back because the session
  moved or changed its undo boundary answers `blocked: conflict` without the
  plugin.

## Read contract

The bundled plugin implements these operations in
`packages/opencode-plugins/src/opencode/session-pruning/`:

- `outline-index.ts` returns structural entries (ID, sequence, role, part
  counts and representative tool name), up to 16,384 entries per page.
  `outlineLayout` adds runs of thinking (`R`), text (`T`) and tool markers
  (`X`) in native part order. A layout describes at most 1,000 parts, with a
  gap marker and omitted-run counts for larger steps. The scan checks its
  1,048,576-character layout threshold between checkpoint ranges. The last
  range can cross the threshold while projecting up to 512 rows.
- A single `X-CodeNomad-Outline-Tools: 1` header selects
  `outlineLayoutToolsV1`. The saved-server relay forwards this option only
  for `POST /api/workspaces/:id/session-history/outline`, using the same
  single-value check. Otherwise the broker starts with `outlineLayout`.
  The fallback order is `outlineLayoutToolsV1` → `outlineLayout` → `outline`,
  advancing only on a declared `rpc.method_not_found` (HTTP 400 or 404).
  In the named projection, assistant steps with multiple tools supply
  `toolNames` in visible `X` order, including empty names, each bounded to
  256 UTF-16 units. The gap consumes native tool ordinals but no names:
  `X-X` with three tools names ordinals 0 and 2. Without `toolNames`,
  only ordinal 0 can use `toolName`. The client counts the displayed names
  and their storage in both active and saved index budgets.
  Named checkpoints use a distinct digest. A page that reaches the 24 MiB
  or 400,000-node budget splits the range at its last admitted row, with
  the checkpoint digest and cursor covering exactly that prefix.
- The scan captures a sequence horizon. Up to 512 supplied checkpoint
  digests cover contiguous ranges of up to 512 rows each. Each digest hashes
  the row IDs, types, sequences, update stamps and stored byte lengths.
  An edit outside the live tail that preserves all those fields can skip
  reprojection and leave the cached outline stale. The live tail always
  reprojects and grows before a new range starts.
  Deletions preserve earlier range boundaries. In its own read transaction,
  each page recounts all undo-visible messages through the captured horizon
  before scanning its bounded checkpoint ranges and projecting changed ranges.
- `outline-preview.ts` reads up to 12 IDs in priority order, with up to 4,096
  UTF-16 units each of prose and tool excerpt per message. Missing rows are
  skipped; a requested body over 16 MiB blocks the request with
  `unsupported_storage`. The reader yields between projected messages.
- `navigation-store.ts` reconstructs up to 200 native messages by `seq` for
  `around`, `before`, `after`, `oldest` or `latest`. Undo-boundary lookup,
  anchor selection and message reconstruction share one SQLite read
  transaction and snapshot across yields. An around window can
  contain 80 predecessors and 120 rows starting at the target. Neighbor
  windows overlap by up to 16 rows, with fewer possible under the attachment
  reference budget. Staged undo excludes the boundary and everything
  after it in sequence. A missing boundary row leaves the full sequence
  visible. A target absent from the undo-visible sequence returns
  `anchor_missing`. The content-filter pass preserves an explicitly requested
  anchor row even when it would normally be filtered out.
  [Window admission](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store.ts)
  checks stored size before projection. Any selected ordinary row over
  16 MiB blocks the page, even an outer row whose hidden output would
  shrink. Boundary rows and user messages read by reference take separate
  paths. On an unfiltered read, more than 24 MiB of ordinary rows in
  storage also blocks the page before projection. The projected limits
  are 16 MiB per message and 24 MiB per window.
  A [filtered page can end early](#a-filtered-page-ends-after-two-messages)
  to fit the window. An oversized projected message or a required set of
  rows that cannot fit returns `blocked: unsupported_storage`.
- `X-CodeNomad-User-Files: reference-v1` selects attachment labels and
  SHA-256 references. A projected window includes `userFiles: "reference-v1"`,
  which the client checks when decoding (`crates/codenomad-client/src/history.rs`).
  The 64 MiB raw-input budget can shorten the page before
  projection; if the required rows cannot fit, the read returns
  `blocked: unsupported_storage`. With filtering active, assistant rows count
  as zero bytes toward that raw budget; their projected bytes count toward
  the output limits. Add `userFiles=reference-v1` to the `/api/events` stream
  URL alongside its required `clientId` and `connectionId` to select
  references for queued input. The relay projects queued frames over
  16 Mi UTF-16 units before routing, within the 32 MiB routing budget.
  For streams without the opt-in, the hub skips the projected frame and
  queues a workspace error followed by the current workspace status when
  known. The stream closes after draining that queue
  (`packages/server-rs/src/events/bridge/mod.rs`,
  `packages/server-rs/src/events/hub.rs`, `packages/server-rs/src/events/mod.rs`).
  The owned `session-attachment` read fetches up to 8 MiB by message, ordinal
  and digest, with a current-digest confirmation before returning bytes.
  An attachment referenced only in the queue can be downloaded only after
  its user message is stored. Downloads require inline bytes or a blob
  linked to the exact session and message. A stored external URI remains
  unavailable (`user-files.ts`).
- `X-CodeNomad-Window-Filter` selects `windowFilteredV1` with semicolon-separated
  selectors such as `tools=all;reasoning=1;system=1`. `tools` also accepts a
  comma-separated list of supported tool names. Each selector may appear once.
  The whole header value is limited to 256 bytes and admits no whitespace.
  An invalid value selects the unfiltered window. A filtered read scans up to
  16,384 rows per direction (the plugin in batches of 256), preserving anchors,
  errors and active tools. The [row filter](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/filter.ts)
  keeps `idle` rows with an error. An `idle` marker without an error normally
  drops out unless the [scan](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/scan.ts)
  needs it as an anchor or window boundary.
  For completed assistant messages, it strips hidden reasoning and hidden
  inactive tool parts before projecting stored media.
  Kept parts after the first omission carry `partIndex` and, where applicable,
  `toolOrdinal`, `textRunOrdinal` or `reasoningRunOrdinal`. Rune uses the
  ordinals to preserve marker identity across filtered and unfiltered
  windows (`packages/rune-app/src/chat/anchors.rs`). Earlier parts keep their
  original array positions. Deferred tool-media references
  use `partIndex` when present and the array position otherwise
  (`packages/server-rs/src/sessions/media_stream/scan.rs`). Skipped technical
  steps can supply `priorTurnUsage`. On the plugin path, the broker falls back to
  `windowUserFilesV1` or `window` on a declared missing method.

### A filtered page ends after two messages

Compare the rows examined, the bodies fetched and the messages returned.
In the [filtered window tests](../packages/opencode-plugins/src/opencode/session-pruning/navigation-filtered-batch.test.ts),
`latest` starts with five 9 MiB answers. The plugin fetches `m5`, `m4`
and `m3`, returns `m4`, `m5` in that order and sets `older.messageID`
to `m4`. The next read can continue from there.

1. [Selection](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/scan.ts)
   scans in batches of 256 for rows that pass the filter. With 16,400
   hidden rows at the end, the [pagination test](../packages/opencode-plugins/src/opencode/session-pruning/message-storage.test.ts)
   hits the scan limit first. It receives one unpainted `idle` row and
   an older cursor. Check that the cursor advances and the boundary ID
   survives each hop across the 32,900 hidden rows between visible answers.
2. [Body reads](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/projection.ts)
   group up to 32 eligible IDs in traversal order. The smaller of 8 MiB
   and the remaining window budget limits **additional** rows in a batch.
   The first eligible row can exceed that target: 12 MiB of hidden tool
   output shrinks enough to fit beside a 13 MiB visible answer.
3. [Assembly](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/filtered-window.ts)
   reserves room for the response and cursors, counts projected bytes and
   can trim an outer row after attaching usage. On `before` or `after`,
   check the anchor and progress in the requested direction. If even the
   first available neighbor in that direction cannot fit with the anchor,
   the read returns `blocked: unsupported_storage`.

### A filtered window takes longer than the full-history replay

Start with the call to [`readNavigationWindow`](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store.ts).
The [replay server](../packages/rune-app/tests/fixtures/full-history-replay.ts)
passes `true` for file references and omits the filter. Its
[25,600-message fixture](../packages/rune-app/tests/fixtures/full-history-replay.sql)
stores the content inline. The [checkpoint counts](#a-restored-timeline-scans-every-message-again)
measure outline reuse.

For the same target, compare these window reads:

| File references | Active filter | Where to look |
|---|---|---|
| Off | No | The initial selection reads the bodies in one pass. |
| On | No | The [projector](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/projection.ts) fetches eligible non-user bodies together. User files have a separate projection. |
| Either | Yes | [Selection](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/scan.ts) evaluates the filter on stored messages, up to 16,384 rows per scan; `around`, `before` and `after` scan each side. The [assembly](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/filtered-window.ts) then requests bodies in traversal order within the [batch and page limits](#a-filtered-page-ends-after-two-messages) and can scan the skipped rows again for [usage](../packages/opencode-plugins/src/opencode/session-pruning/navigation-store/usage.ts). |

Use the [five-direction test](../packages/opencode-plugins/src/opencode/session-pruning/navigation-filtered-batch.test.ts),
which stores tools in `session_part`, to capture the statements. Its
`executions` list holds the bound IDs of `all` and `get` calls, including
body batches. Filter selection, usage and single-pass reads use `iterate`:
take their SQL from `prepared`. A long run of hidden messages can spend
its time in those scans with few bodies to fetch.

On a synthetic database, compare `EXPLAIN QUERY PLAN` for each statement
and the actual batch sizes. For a body batch, a search on `session_id`
alone can visit every row of the session for each batch; a search on `id`
can seek the requested messages directly. Record the SQLite version,
planner statistics and [storage layout](SESSION_HISTORY_QUERIES.md#stored-part-coverage).
Compare message order, content and both cursors under identical options
before comparing timings.

## UI navigation

Rune's `packages/rune-app/src/timeline/navigation.rs` resolves a resident
target locally or loads a bounded anchor window. A jump leaves the visible
page in place until the destination is admitted. A newer jump, a transcript
gesture or lost view authority cancels the old request. Missing targets offer
retry; hidden targets report the message-content filter. Search shares the
anchor path and centers its selected match.

`packages/rune-app/src/chat/reader/` owns historical and live windows.
Historical windows keep their reading anchor while live work continues.
Paging or jumping into older history preserves the composer's selected model
and agent (`packages/rune-app/src/chat/reader/pages.rs`).
First/Latest and [edge paging](#earlier-messages-are-missing-at-the-top) use
bounded reads. A jump can stay local when the current window contains the endpoint.
For a missed tap after reconnection, check [when the floating Latest button moves](RUNE_WEB.md#a-tap-on-latest-misses-after-scrolling-to-the-first-message).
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

The same decision controls [recent errors](DESKTOP_SPEECH.md#why-a-failed-command-can-be-missing-from-recent-errors).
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
  can still prefetch this window while skipping the fast tail.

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
preview; rows a filter hides stay hidden. Once the window says nothing will ever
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

| Observation | What to check |
|---|---|
| `show_saved` receives `None` for a supplied index. | Compare the server, project, root, session, directory and undo boundary. Changing just the undo boundary rejects the saved view. |
| The markers appear, then the first request omits `known`. | Check [`has_complete_metadata`](../crates/codenomad-client/src/timeline/saved.rs). One step with two tools and only `toolName` forces a full scan. In the [plugin test](../packages/opencode-plugins/src/opencode/session-pruning/outline-tools.test.ts), `read` followed by `edit` or `grep` gives the same `XX` layout. Only `toolNames` distinguishes the second tool. |
| The request includes `known`. | Count `changed: false` ranges in the response. `Scan::accept_with` copies those entries from the saved index. A change of [projection](#read-contract) changes the digests. The plugin also rebuilds the live tail on every scan. |

In the [full replay](../packages/rune-app/src/timeline/tests/full_history.rs),
`restored timeline seed` times the display callback. Run the
[synthetic case](../scripts/rune/QUALIFICATION.md) and check the
[loopback server](../packages/rune-app/tests/fixtures/full-history-replay.ts)
for `with checkpoints`, unchanged ranges and returned entries on **each**
page. With 513 unchanged rows in the plugin test, the second named scan
returns only sequence 512. The first 512 rows come from the saved range.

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
reading line selects from drawn blocks. Manual rail browsing suspends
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
`PageFailed` or the disconnect. A visible parked reader takes precedence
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

1. [`preview_text`](../packages/rune-app/src/timeline/preview.rs) prefers a
   resident block matching the marker's message, kind, ordinal and continuation
   flag. For a tool, it can append output from that block.
2. `candidates` gives the visible target priority, then works outward from
   the center of the visible rail. It skips reasoning markers, repeated
   message IDs, resident messages and fresh cache entries. In the fixture,
   `marker-39` puts `message-39` first in a batch of 12.
3. The [client](../crates/codenomad-client/src/timeline/previews.rs) rejects
   duplicate or unexpected response IDs. The [plugin](../packages/opencode-plugins/src/opencode/session-pruning/outline-preview.ts)
   reads the batch in one transaction. In the [concurrent write fixture](../packages/opencode-plugins/src/opencode/session-pruning/navigation-projections.test.ts),
   both excerpts still say `old` after a writer replaces both rows between reads.
4. The cache treats both excerpts and missing entries from a successful
   response as fresh for 30 seconds. An absence recorded at 10 seconds
   is fresh at 20 and eligible again on demand at 41.
   Tabs share a 512-entry budget within one window. A changed request list
   cancels the previous read; a failed read keeps earlier excerpts.

## Validation

The isolated pruning fixture calls `scripts/test-session-navigation-native.mjs`
for distant windows, overlap, missing anchors and checkpoint reuse. Rune's
`packages/rune-app/src/timeline/tests/` exercises rail landing, viewport
reflow, paging and wheel/touch handoff.

## Agent conventions

- Keep excerpt, structural and transcript reads independent. Preserve
  native sequence and part ordinals through projection and filtered jumps.
- Keep user gestures authoritative over pending reads and scroll correction.
  Use the shared reading and navigation paths for new entry points.
