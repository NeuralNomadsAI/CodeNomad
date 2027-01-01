# Global timeline and bounded navigation

The authenticated Rust broker exposes three fixed read-only operations under
`POST /api/workspaces/:id/session-history/`: `outline`, `outlinePreview` and
`window`. It validates each request and response and rechecks placement and
staged revert after native I/O (`packages/server-rs/src/sessions/history/`).
Never expose generic RPC or SQL.

| Guide | Contents |
| --- | --- |
| [SESSION_HISTORY_UI.md](SESSION_HISTORY_UI.md) | UI navigation, fast tail selection, busy-session revert recovery, markers, search jumps, structural index restoration, and message forking |
| [SESSION_HISTORY_SCROLL.md](SESSION_HISTORY_SCROLL.md) | Transcript scroll ownership and excerpt previews |

## Native history reads

`outline`, `outlinePreview` and `window` (plain,
`X-CodeNomad-User-Files: reference-v1` and filtered) read the local daemon's
SQLite database through `packages/server-rs/src/sessions/history/native/`
(bundled `rusqlite`, single read-only transaction, `ROLLBACK` on exit), so
CodeNomad runs on the same system as OpenCode. Any binding doubt, unknown
schema, busy/I/O error, unresolved blobs directory for a disk media ref,
size-limit ambiguity near byte ceilings or unexpected row shape leaves the read
unanswered (one bounded cause line per action and daemon generation to
`history.native`, without file paths or conversation content). The answer is
then `blocked: unavailable`, with a `cause` when the database can never be read
(`unreadable.rs`): `other_system` or `unsupported_opencode`, which Rune shows
from the `history.unreadable.*` catalogue strings.
[Searches](SESSION_HISTORY_QUERIES.md#native-search), the `session-attachment`
download, a panel's `images`, `imageRead` and `imageReference`, the media
route's undo check (`media_visible`) and the lookup of the
[Images conversation](SESSION_PRUNING_RPC.md#images-conversation) read the same
database.
- **Attachments** (`user_files.rs`) answer the download and its confirmation,
  under the database proof. They share the two search slots: a read waits for one
  at most half of the time its request has left, and at most 5 s.
- **Image gallery** (`gallery/`, `gallery_image.rs`) answers `images`,
  `imageRead` and `imageReference`, split storage included, under the same
  database proof and slots. One message is parsed at a time and only what the
  proof reads of it is kept. A generation's first 64 references are proven and
  the rest count as `otherRefs`, so an entry always fits a page. File names follow
  the daemon's path style; a shape whose Node path rules `gallery/paths.rs` leaves
  out gets no answer.
- **Filtered windows** (`window_filter.rs`, `window_scan.rs`,
  `window_assemble.rs`, `window_usage.rs`): selection holds only the kept rows'
  headers; each returned row is projected once to measure it and once to write it,
  so one message is held at a time. An assistant or `idle` row whose stored data,
  or one of its parts, exceeds 16 MiB is shown without the filter parsing it.
- **Oversized messages**: the native reader never refuses a page for one row over
  16 MiB (a user row read by reference: over 44 MiB, or whose text alone is over
  16 MiB). The window returns its `id`, `type`, `time` and `tooLarge: true`,
  without content; the outline keeps its entry, its preview is empty, and Rune
  shows **Content too large to display.** in its place.
- **Candidate path**: resolved from the daemon's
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
     value through `POST /api/experimental/space/write`, and the value must be read back with its revision from the `space`
     table of the candidate file. Another database, or a copy made before the
     write, cannot hold it. The space `codenomad.database-proof` has one key,
     overwritten each time: one row, no deletion marker. One proof runs per
     daemon and file: it goes on when the request that started it stops waiting,
     ends with its daemon or after 30 s, and every read asking meanwhile waits
     for it within its own limit; a navigation read holds no slot meanwhile.
     A read waits until its request's deadline. A 404 or 405 is remembered for the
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
    server does not have, get no answer.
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
  directory open fails with `SQLITE_READONLY` and the read goes unanswered.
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
  unrecognized database goes unanswered rather than returning
  `blocked: unsupported_storage`. Blocking work runs on `spawn_blocking` under
  `OUTLINE_SLOTS` / `ResponsePool::HistoryOutline` (`outline`, `outlinePreview`)
  or `WINDOW_SLOTS` / `ResponsePool::HistoryWindow` (`window`), calling
  `rusqlite::InterruptHandle::interrupt()` when the request is dropped or times
  out. Native `window` payloads pass through the same streaming schema check,
  `reference-v1` validation, deferred media rewriting and session/revert
  conflict + `refs_valid` revalidation, with the post-read timestamp bracket.

- **Waiting**: a `window` waits for its native memory reservation within its
  deadline. The Images conversation waits for the proof as long as the proof runs
  and for a slot up to 5 s, within its deadline. A read that finds the session
  moved or its undo boundary changed answers `blocked: conflict`.

## Read contract

`packages/server-rs/src/sessions/history/native/` implements these operations:
- `project.rs` returns structural entries (ID, sequence, role, part
  counts and representative tool name), up to 16,384 entries per page.
  `outlineLayout` adds runs of thinking (`R`), text (`T`) and tool markers
  (`X`) in native part order. A layout describes at most 1,000 parts, with a
  gap marker and omitted-run counts for larger steps. The scan checks its
  1,048,576-character layout threshold between checkpoint ranges. The last
  range can cross the threshold while projecting up to 512 rows.
- A single `X-CodeNomad-Outline-Tools: 1` header selects
  `outlineLayoutToolsV1`; otherwise the read returns `outlineLayout`. The
  saved-server relay forwards this option only for
  `POST /api/workspaces/:id/session-history/outline`, using the same
  single-value check. In the named projection, assistant steps with multiple
  tools supply `toolNames` in visible `X` order, including empty names, each
  bounded to 256 UTF-16 units. The gap consumes native tool ordinals but no
  names: `X-X` with three tools names ordinals 0 and 2. Without `toolNames`,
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
- `preview.rs` reads up to 12 IDs in priority order, with up to 4,096
  UTF-16 units each of prose and tool excerpt per message. For a background
  subagent, it also reads the `synthetic` rows that hold its report.
  Missing rows are
  skipped; a requested body over 16 MiB blocks the request with
  `unsupported_storage`.
- `window.rs` reconstructs up to 200 native messages by `seq` for
  `around`, `before`, `after`, `oldest` or `latest`. Undo-boundary lookup,
  anchor selection and message reconstruction share one SQLite read
  transaction and snapshot. An around window aims for 80 predecessors and 120
  rows starting at the target, and neighbor windows aim for up to 16 rows of
  overlap, with fewer possible under the attachment reference budget. When one
  side reaches the edge of the session without hitting the scan cap, its unused
  rows from the 200-row budget are given to the other side. Staged undo excludes the boundary and everything
  after it in sequence. A missing boundary row leaves the full sequence
  visible. A target absent from the undo-visible sequence returns
  `anchor_missing`. The content-filter pass preserves an explicitly requested
  anchor row even when it would normally be filtered out.
  [Window admission](../packages/server-rs/src/sessions/history/native/window.rs)
  checks stored size before projection. Any selected ordinary row over
  16 MiB blocks the page, even an outer row whose hidden output would
  shrink. Boundary rows and user messages read by reference take separate
  paths. On an unfiltered read, more than 24 MiB of ordinary rows in
  storage also blocks the page before projection. The projected limits
  are 16 MiB per message and 24 MiB per window.
  A [filtered page can end early](#a-filtered-page-ends-early)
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
  unavailable (`user_files.rs`).
- `X-CodeNomad-Window-Filter` selects a filtered window with semicolon-separated
  selectors such as `tools=all;reasoning=1;system=1`. `tools` also accepts a
  comma-separated list of supported tool names. Each selector may appear once.
  The whole header value is limited to 256 bytes and admits no whitespace.
  An invalid value selects the unfiltered window. A filtered read scans up to
  16,384 rows per direction, preserving anchors,
  errors and active tools. The [row filter](../packages/server-rs/src/sessions/history/native/window_filter.rs)
  keeps `idle` rows with an error. An `idle` marker without an error normally
  drops out unless the [scan](../packages/server-rs/src/sessions/history/native/window_scan.rs)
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
  steps can supply `priorTurnUsage`.

### A filtered page ends early

Compare the rows examined, the bodies read and the messages returned.
[Selection](../packages/server-rs/src/sessions/history/native/window_scan.rs)
walks up to 16,384 rows per direction; a long hidden run returns one unpainted
`idle` row and a cursor that advances.
[Assembly](../packages/server-rs/src/sessions/history/native/window_assemble.rs)
reserves room for the response and cursors, counts projected bytes and can trim
an outer row after attaching usage. On `before` or `after`, check the anchor and
progress in the requested direction. If even the first available neighbor in
that direction cannot fit with the anchor, the read returns
`blocked: unsupported_storage`.

### Viewport backfill

When a settled window leaves the transcript viewport unscrollable
(`max <= 0.5`) while older history remains, Rune requests a silent
`Before` backfill (`Command::BackfillOlder`,
`crates/codenomad-client/src/recovery/reader/backfill.rs`). The client
joins older rows under the resident window with `history::join` so live
rows win and `newer` / detached state stay unchanged. Each cycle is
capped at 4 pages, runs at most one request in flight, fails silently
without auto-retry, rejects late replies once the viewport overflows,
cancels on user scroll, navigation, manual paging or send, and re-arms
after disclosure toggles, filter changes or viewport height growth.
`packages/rune-app/src/chat/reader/backfill.rs` anchors the visible
bookmark across prepends so reading position does not drift.

## Validation

The server's `sessions/history/native/` tests cover windows, outlines,
previews and media visibility under undo. Rune's
`packages/rune-app/src/timeline/tests/` exercises rail landing, viewport
reflow, paging and wheel/touch handoff.

## Agent conventions

- Keep excerpt, structural and transcript reads independent. Preserve
  native sequence and part ordinals through projection and filtered jumps.
- Keep user gestures authoritative over pending reads and scroll correction.
  Use the shared reading and navigation paths for new entry points.
