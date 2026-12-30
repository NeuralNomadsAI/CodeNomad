# Full-history queries and technical cleanup

| Sub-guide | Topics |
|---|---|
| [SESSION_HISTORY_RANKED_SEARCH.md](SESSION_HISTORY_RANKED_SEARCH.md) | Ranked agent search, workspace search publication and continuations, and cleanup semantics |

## Entry points

Rune's non-modal transcript search opens from the header or the `session-search`
shortcut. It debounces text edits by 250 ms and requires at least three UTF-16
units. Conversation scope uses literal search with newest-first pages.
Workspace scope uses ranked windows and carries its term highlights into the
destination.
The command palette plans technical cleanup against the same stored history.
See [bounded navigation](SESSION_HISTORY_NAVIGATION.md).

Rune's `packages/rune-app/src/timeline/search/` uses `crates/codenomad-client/src/search/`.
The fixed authenticated CodeNomad routes in `packages/server-rs/src/sessions/`
answer searches [from the database](#native-search):

- `POST /api/workspaces/:id/session-history/query` → `history`
- `POST /api/workspaces/:id/session-history/ranked` → version-1 `historyRanked`
- `POST /api/workspaces/:id/session-history/prune` → batch cleanup, see
  [session content pruning](SESSION_PRUNING_RPC.md).

Never expose generic RPC, caller-supplied SQL, a database filename, replacement
content or a caller-selected directory.

## Native search

The server answers `history` with `purpose: "search"` and `historyRanked` from
the local database (`sessions/history/native/search/`), and `history` with
`purpose: "prune"` ([cleanup](SESSION_HISTORY_RANKED_SEARCH.md#cleanup-semantics)).

- A search reads a database
  [proven](SESSION_HISTORY_NAVIGATION.md#native-history-reads) to be the
  daemon's. Two run at a time, each holding one message, at most 32 MiB parsed;
  a third waits at most half of the time its request has left, and at most 5 s.
- The project is the searched conversation's, or the one `GET /api/location`
  reports for the directory.
- A ranked cursor belongs to the server that sealed it; a page that server
  cannot continue answers `restart_required`.
- A search gets no answer on: a busy or unknown database, JSON that SQLite
  accepts and `serde_json` refuses, a repeated key, an unpaired surrogate in a
  returned text, an oversized parsed message, a directory Git discovery cannot
  settle, or Git discovery overrides on the server. In an [isolated Rust
  fixture](NATIVE_FIXTURES.md#rust-server-fixtures), ranked search uses the
  `GIT_CEILING_DIRECTORIES` boundary verified at startup.

## Agent search tool

The server gives `tools.codenomad.session_search` over `client-mcp`
([agent tools](AGENT_MEMORY.md#native-tool)) to find past discussions, with the
definition in
[`history_search/tool.json`](../packages/server-rs/src/sessions/history_search/tool.json).
[`history_search/tool.rs`](../packages/server-rs/src/sessions/history_search/tool.rs)
checks the input and the caller location and writes the text over the native
ranked search. Native tool permissions govern execution. The tool searches one
request at a time: it waits for the proof until its 15 seconds end and at most
5 s for a reader, and after such a wait asks to try again. The caller's location
is the folder of the link the call came to (`_meta["codenomad/folder"]`). A doubt
answers `Session search unavailable: unsupported_storage.`; that includes
OpenCode without `POST /api/experimental/space/write`. A conversation in a native
workspace is refused.

## Stored-part coverage

With `experimental.part_rows`, native assistant parts can reside in `session_part`
beside an inline tail. History, search, navigation windows, gallery and pruning
read both. Split rows in ordinal order precede the inline tail. Stored-byte bounds
cover both forms before reconstruction. Existing split rows retain this read
behavior after `part_rows` is disabled.

The [timeline index](../packages/server-rs/src/sessions/history/native/project.rs)
projects markers directly, combining message and split-part sizes and update
times for
[checkpoint reuse](SESSION_HISTORY_UI.md#a-restored-timeline-scans-every-message-again).
For changed ranges it checks part ownership, ordinal, type and tool call ID; a
foreign part or mismatched call ID blocks the outline.

## Scope and resource limits

For session-scoped queries, the SQL read is bound to the session's actual
project. The server rechecks the session's `location.directory` and
`location.workspaceID` around the read
(`packages/server-rs/src/sessions/history_search.rs`).
Workspace queries start from the opened folder and enumerate the validated
worktree inventory for Git projects, preserving execution-host paths and
deduplicating nested roots. A verified non-Git folder or a missing Git
executable bypasses worktree enumeration. The non-Git proof admits
descendants of the opened folder; the Git-missing path admits only the
opened folder
(`packages/server-rs/src/worktrees/ownership/mod.rs`,
`packages/server-rs/src/sessions/history_search.rs`).
Queries use directory-only Locations: for a non-root target,
the native Location must echo the exact directory with `workspaceID` absent.
Workspace scans include the current native project and migrated `global`
history in that directory tree, excluding other projects/independent clones.
Each native page carries internal per-session location/count provenance. Before
publishing counts or excerpts the server excludes contributors with a
`workspaceID` and validates the remaining locations
against the local repository/worktree ownership rules, including independent
clones that share a native project ID. This provenance is stripped from HTTP output.

A literal search page examines up to 1,024 rows and stops at 32 matching
messages. Once 32 sessions contribute, the page still counts their rows until the
next row would add a 33rd session or another page limit is reached. A page ends
after roughly 40 ms of processing; a running SQLite statement or JSON parse
finishes first. JSON is materialized one message at a time, limited to 32 MiB.
Oversized or unsupported content is counted as skipped and reported to the UI.
Never add an index, trigger, FTS table or persistent transcript copy.

Cursors bind scope and query; the server also binds the authorized directory
inventory. Conversation search cursors also bind the newest-first order and
resume below the last scanned native sequence. Each literal scan keeps a
numeric rowid ceiling from its first page. SQLite can reuse a deleted maximum
rowid in `session_message`, so a new message can appear on a later page if it
meets both the rowid ceiling and the continuation bounds.
Rune publishes incremental literal results and scanned counts for the current
page, resetting on pagination or a new query. The technical switch changes the
query; the UI admits search reads only for a valid query.
A traversal spans many reads: concurrent
edits/deletes/moves can affect later pages, and different locations start at
different times.

Conversation search is literal and case-insensitive, with one matching excerpt per message
(up to 320 characters), in descending native sequence order. It searches text, reasoning, tool
names/arguments/text output/errors and readable native user/system/synthetic/
skill/shell/compaction text, skipping attachments and opaque continuation state.
With the technical-content switch off, SQLite reads/parses the stored JSON
and projects only readable text, retaining original part positions.
For conversation scope the client combines scan batches until it gets 32 results,
reaches the end, or uses its 4,096-batch limit. It displays partial results as
they arrive and keeps the final batch whole (at most 63 hits per display page).
The next-results action advances by result page, independently of scanned rows.
Ownership checks are shared by identical locations only within each broker request
and revalidated on subsequent requests. Closing the window,
changing query/scope or leaving the session cancels obsolete UI work. Resident matches scroll to their existing row without a network read.

Ranked rows keep broker order. Consecutive hits share a session header, with
title and worktree from the catalogue or an owned placement read. Labels keep
at most four reads in flight and follow the current result IDs.

### Opening a match in another conversation

Select `old` in the current conversation, then `other` in `elsewhere`
before the first jump finishes. The [selection fixture](../packages/rune-app/src/timeline/search/tests.rs)
checks that the first anchor request is cancelled and its highlight cleared.
To diagnose a visible preview that fails to open, separate the two reads:

1. **Select the hit.** [`preview::start`](../packages/rune-app/src/timeline/search/preview.rs)
   resolves the destination session and [reads one message](../crates/codenomad-client/src/search/mod.rs).
   The preview puts the search hit's excerpt first. It adds up to 32 blocks
   from the message within 4,096 bytes, skipping blocks identical to the
   excerpt when rendering. The current conversation stays selected.
2. **Open in session.** [`open_result`](../packages/rune-app/src/timeline/search/mod.rs)
   checks visibility and cleanup, resolves placement again and requests
   a bounded [window around the message](../crates/codenomad-client/src/timeline/anchor.rs).
   `settle_destination_with` checks that switching is still allowed and
   the hit can land under the current filters. A visible hit goes to
   [`bind_search`](../packages/rune-app/src/launcher/sessions/bind.rs)
   with its message ID and the search highlight is queued for restoration.

In the [failure fixture](../packages/rune-app/src/timeline/search/tests/navigation.rs),
dropping the preview sender sets `preview.failed`. Dropping the destination
sender sets `open_error`. Check which operation ended before retrying.

### Workspace ranked broker and UI

The ranked route uses the authenticated shared connection and its current-client
fence. It shares directory selection and per-contributor ownership checks
with literal history, including the non-Git and Git-missing paths. Deletion
snapshots include service paths and resolved worktree identities, including
WSL identities; root, connection, deletion and request-cancellation checks
fence asynchronous reads.
Before publication every contributing location is revalidated and all displayed
counts are reconstructed from owned provenance. Native titles, locations, session
provenance and technical cap sources stay inside the broker.

Each disjoint authorized root supplies up to 40 native ranked hits. The broker
interleaves local rank ordinals in stable directory order, takes each session's
first hit, then fills repeats by that order. A request covers at most 32 disjoint
roots under one 15-second deadline; omitted roots set the capped notice. The UI
shows one bounded list with best-result progress and compact cap/exclusion notes.
**Search further back** replaces it with the next older window's best 40 results.
Each location examines at most 16,384 more owned messages, retaining the first
request's newest rowid horizon. Windows have independent IDF weights and rank;
the UI displays only the current window.
The note names the most recent examined count on the first window and examined
message ordinals on later windows. Across locations these ordinals count the sum
of owned messages examined so far, with newest-first traversal within each location.
Query, scope and technical-toggle changes, close and session deactivation reset
continuations and cancel obsolete reads. Conversation scope retains its literal pages.
The broker returns HTTP 400 when its own continuation cursor fails validation.
An expired native continuation or a changed native horizon can produce
`status: "restart_required"`.
On continuation, the client maps HTTP 400, `unsupported` and
`blocked: unsupported_storage` to `restart_required`. Rune offers
**Start fresh search** for that status, discarding the cursor and keeping
the query and options. Other blocked reasons and transport/read failures
remain errors with **Retry** and the current cursor
(`crates/codenomad-client/src/search/mod.rs`).
Rune's result excerpts, preview and destination use shared literal or ranked
highlighting (`crates/rune-theme-codenomad/src/timeline/search.rs`). Closing or
invalidating search clears the transcript search highlight and cancels pending
search navigation (`packages/rune-app/src/timeline/search/mod.rs`). Keep
preview and navigation reads scoped to the selected result.

Failures use the shared blocked/error handling
(`packages/server-rs/src/sessions/history_search/ranked.rs`). Never fall back from
ranked workspace search to literal traversal or expose a generic RPC proxy.

## Validation

Server regression cases live beside the readers in
`packages/server-rs/src/sessions/`. Rune exercises scoped preview and anchor
behavior in `packages/rune-app/src/timeline/search/tests.rs` and command-palette
confirmation in `packages/rune-app/src/shell/command_palette/p0_tests.rs`.
Never point a test at a user's DB or shared daemon; report native Windows,
browser rendering and other platforms as separate validation claims.

## Agent conventions

- Ranked search belongs in `native/search/ranked.rs`, with pure ranking and the
  byte predicate in `ranking.rs`; share readable extraction, text projection and
  message bounds through `content.rs`. Preserve newest-first bounded streaming,
  deterministic recent-window coverage and the raw-predicate superset property;
  use native-style indexes in latency regressions. Compute masks only from decoded
  shared readable sources; unknown projections stay outside IDF and behind known
  candidates. Preserve the literal `history` contract. Keep Unicode/control-escape
  selectivity, dotted-I self-matches, tool-heavy rarity/unknown ordering,
  large-projection responsiveness/reporting, partial results at the judge deadline
  and verified-match provenance tests whenever ranking changes. `ownership.rs`
  owns request-local physical ownership and the uncached publication fence; bind
  both root and common-directory device/inode identities. Never add Git process
  spawns to ranked ownership, caller scope selectors, caller-supplied
  regular-expression execution, transcript indexes or generic RPC routes.
- Run search outside the transcript store. Keep ranked capability scoped to the
  connection, preserve broker order, and report each ranked window's examined
  range. Never compare scores across independently weighted windows or replay
  earlier windows to reach a continuation.
