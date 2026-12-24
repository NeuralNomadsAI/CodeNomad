# Full-history queries and technical cleanup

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
serve these methods of the bundled `codenomad` plugin, searches
[natively](#native-search) when they can:

- `POST /api/workspaces/:id/session-history/query` → `history`
- `POST /api/workspaces/:id/session-history/ranked` → version-1 `historyRanked`

`POST /api/workspaces/:id/session-history/prune` (batch cleanup) is answered by the
server itself; see [session content pruning](SESSION_PRUNING_RPC.md).

Never expose generic RPC, caller-supplied SQL, a database filename, replacement
content or a caller-selected directory. The normal daemon and plugin provisioning
lifecycle governs the plugin. The plugin performs a fresh `ctx.storage` challenge
to bind a read-only SQLite connection to this daemon; that challenge writes only
temporary plugin KV state.

Agents use the same bundle's `codenomad.session_search` Code Mode tool to find
past discussions. Native tool permissions govern execution. Backend presence
owns both the tool and RPC registrations.

## Native search

The broker answers `history` with `purpose: "search"` and `historyRanked` from
the local database (`sessions/history/native/search/`) with the plugin's output.
The plugin answers `stats`, its `session_search` tool and every search
the server has a doubt about. The server alone answers `history` with
`purpose: "prune"` ([cleanup](#cleanup-semantics)).

- A search reads a database
  [proven](SESSION_HISTORY_NAVIGATION.md#native-history-reads) to be the
  daemon's. Two run at a time, each holding one message, at most 32 MiB parsed;
  a third waits at most half of the time its request has left, and at most 5 s,
  then goes to the plugin.
- The project is the searched conversation's, or the one `GET /api/location`
  reports for the directory.
- Literal cursors are interchangeable with the plugin's. A ranked cursor belongs
  to the server that sealed it: the plugin answers `restart_required` to a page
  the server cannot continue.
- Doubts: a busy or unknown database, JSON that SQLite accepts and `serde_json`
  refuses, a repeated key, an unpaired surrogate in a returned text, an oversized
  parsed message, a directory Git discovery cannot settle, or Git discovery
  variables set on the server.

## The tool without the plugin

The server gives `tools.codenomad.session_search` itself over `client-mcp`
([agent tools](AGENT_MEMORY.md#native-tool)), with the plugin's definition
([`session-search-tool.json`](../packages/opencode-plugins/src/opencode/session-pruning/session-search-tool.json)).
[`history_search/tool.rs`](../packages/server-rs/src/sessions/history_search/tool.rs)
repeats the plugin's input checks, caller location check and text over the native
ranked search. While the plugin serves a folder, OpenCode keeps its registration.
The tool searches one request at a time. With no plugin behind it, it waits for the
proof until its 15 seconds end and at most 5 s for a reader, and after such a wait
asks to try again. The caller's location is the folder of
the link the call came to (`_meta["codenomad/folder"]`). A doubt answers
`Session search unavailable: unsupported_storage.`; that includes OpenCode without
`POST /api/experimental/space/write`. A conversation in a native workspace is
refused.

## Stored-part coverage

With `experimental.part_rows`, native assistant parts can reside in `session_part`
beside an inline tail. History, search, navigation windows, gallery and pruning
use the [shared storage relation](../packages/opencode-plugins/src/opencode/session-pruning/message-storage.ts).
Split rows in ordinal order precede the inline tail. Stored-byte bounds cover
both forms before reconstruction. Existing split rows retain this read behavior
after `part_rows` is disabled.

The [timeline index](../packages/opencode-plugins/src/opencode/session-pruning/outline-index.ts)
uses the same schema check and projects markers directly. `headersSQL`
and `readSessionOutline` combine the message and split-part sizes and update times for
[checkpoint reuse](SESSION_HISTORY_NAVIGATION.md#a-restored-timeline-scans-every-message-again).
For changed ranges, `projectOutlineSQL` checks part ownership, ordinal,
type and tool call ID. In the [mixed storage test](../packages/opencode-plugins/src/opencode/session-pruning/outline-tools.test.ts),
the split `read` precedes the inline `edit` and `grep`. A [foreign part
or mismatched call ID](../packages/opencode-plugins/src/opencode/session-pruning/message-storage.test.ts)
blocks the outline.

## Scope and resource limits

For session-scoped queries, the plugin binds the SQL read to the session's
actual project (`history-database.ts`, `history-content.ts`). The broker
rechecks the session's `location.directory` and `location.workspaceID` around
the native call (`packages/server-rs/src/sessions/history_search.rs`).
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
The plugin binds an absent workspace ID to SQL `NULL` (`history-content.ts`).
Workspace scans include the current native project and migrated `global`
history in that directory tree, excluding other projects/independent clones.
Each native page carries broker-only per-session location/count provenance. Before
publishing counts or excerpts the broker excludes contributors with a
`workspaceID` and validates the remaining locations
against the local repository/worktree ownership rules, including independent
clones that share a native project ID. This provenance is stripped from HTTP output.

Content counts and pruning pages examine at most 32 rows. Search and message-only
counts examine up to 1,024 rows; search stops at 32 matching messages. Once 32
sessions contribute, the page still counts their rows until the next row
would add a 33rd session or another page limit is reached. All scans yield to
the native event loop between rows and end the page after roughly 40 ms of
processing; a running SQLite statement or JSON parse
finishes first. JSON is materialized one message at a time, limited to 16 MiB.
Oversized or unsupported content is counted as skipped and reported to the UI.
Never add an index, trigger, FTS table or persistent transcript copy.

Cursors bind scope and query; the broker also binds the authorized directory
inventory. Conversation search cursors also bind the newest-first order and
resume below the last scanned native sequence. Each literal scan keeps a
numeric rowid ceiling from its first page. SQLite can reuse a deleted maximum
rowid in `session_message`, so a new message can appear on a later page if it
meets both the rowid ceiling and the continuation bounds.
Rune publishes incremental literal results and scanned counts for the current
page, resetting on pagination or a new query. The technical switch changes the
query; the UI admits search reads only for a valid query.
Explicit counts use `history` with `purpose: "stats"`. With
`includeTechnical: false`, the query counts from message metadata without
decoding JSON. A traversal spans many reads: concurrent
edits/deletes/moves can affect later pages, and different locations start at
different times.

Conversation search is literal and case-insensitive, with one matching excerpt per message
(up to 320 characters), in descending native sequence order. It searches text, reasoning, tool
names/arguments/text output/errors and readable native user/system/synthetic/
skill/shell/compaction text, skipping attachments and opaque continuation state.
With the technical-content switch off, SQLite reads/parses the stored JSON
but projects only readable text into JavaScript, retaining original part positions.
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
An expired native continuation, a changed native horizon or a missing native
ranked method during continuation can produce `status: "restart_required"`.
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

On an initial ranked request, the broker continues checking selected
directories after a successful ranked response. A declared
`rpc.method_not_found` from any selected directory yields
`status: "unsupported"` for that connection, even after earlier directories
succeeded. A replacement connection checks again. The window explains this
state and leaves conversation scope available
(`packages/server-rs/src/sessions/history_search/ranked.rs`).
Other failures use the shared blocked/error handling. Never fall back from ranked
workspace search to literal traversal or expose a generic RPC proxy.

## Ranked agent search

The ranked store, directory proof, prefilter and scorer live together in
`packages/opencode-plugins/src/opencode/session-pruning/`.

`codenomad.session_search({ query, since?, until?, limit?, includeTechnical? })`
searches the calling session's Location directory tree, native workspace identity,
and current project plus `global` history. The calling session's exact Location
and project are checked before and after the read. Scope comes from the plugin's
native Location. The read-only connection uses the fresh storage binding above.
Before collecting candidates, the plugin checks each contributing directory's
physical Git common directory against that Location. The shared filesystem-only
`checkout-identity.ts` reader follows administrative files, linked worktrees and
plain subfolders. Independent nested clones are excluded, including `global`
history. Missing, unreadable, ambiguous and environment-overridden identities fail
closed. A verified non-Git Location owns its physical root and plain descendants
whose bounded discovery reaches that root without finding a checkout or bare/separate
Git directory. This includes temporary and directory-only projects. Physical path,
device/inode and discovery identity bind the root across final revalidation;
unrelated folders and nested repositories stay excluded.
Request-local directory checks are bounded to 600 directories and 128
ancestor levels, with yielding and cancellation. The 128-level bound belongs to
plugin discovery; workspace filesystem discovery keeps its full ancestor walk.
Fresh ownership passes bracket body judging, independently of its time budget.
An uncached root/common-directory fence follows the final directory pass immediately
before publication. Both physical directories' device/inode identities are bound;
any observed root replacement invalidates the request. These checks filter returned
titles, hits, provenance and counts. `exclusions` reports
`foreign_directory`/`unknown_directory` reasons without rejected directory details.

Queries contain literal Unicode letter/number/underscore words of at least two
characters. The six longest distinct case-insensitive terms drive the search.
Tokens retain their original spelling and deduplicate by `/iu` equivalence, keeping
dotted-capital-I exact self-matches intact.
JavaScript judges complete Unicode words, including accented French text. Optional
`since`/`until` are real `YYYY-MM-DD` UTC dates with inclusive day bounds. `limit`
defaults to 10 and accepts 1–20. Readable text is the default;
`includeTechnical: true` also examines the shared history tool/reasoning projection.

The scan starts at a captured global rowid horizon and walks stored messages
newest first. Appends after the horizon are excluded. At most 16,384 owned messages
form its deterministic recent window; unusually expensive work can still end it
early under the time budget. Repeated idle searches therefore normally cover the
same newest window. Recency remains the score tie-break.

Ranked continuations authenticate the original horizon, next descending rowid and
examined count, bound to directory/project/workspace/session, query, dates,
technical option and result limit. HMAC-authenticated tokens use process-local
secrets; restarting their issuer requires a fresh search. The horizon also carries
the SHA-256 identity of its message ID. Point reads verify that identity at the
start of each continuation and immediately before publication; a deleted/replaced
horizon row requires a fresh search so SQLite rowid reuse cannot admit new messages
into an older window. A metadata-only bounded
lookahead checks for older owned rows. A lookahead deadline retains a conservative
continuation, allowing the next bounded read to resolve a sparse foreign tail.
Ownership revalidation and the final physical root fence guard cursor publication.

Candidate statements pin the message table as the outer loop with `CROSS JOIN`,
seek descending integer rowids and cover at most 128 raw rowid positions. A cheap
predecessor seek skips deletion holes; wholly foreign ranges still yield and
continue to older owned messages. The plan returns each classified row
incrementally in integer-rowid order.
The loop yields between ranges and after roughly 40 ms, observing cancellation.

The scalar receives bounded raw UTF-8 bytes, avoiding JS strings and JSON work for
negative rows. Each term supplies a necessary ASCII anchor (at most two letters,
digits or underscores) with its ASCII case forms; Kelvin/long-s crossings and
escaped letters/surrogates conservatively enter exact decoding. Wholly non-ASCII
terms and technical numeric/null canonicalization also retain exact decoding.
Prose control escapes such as ANSI `\u001b` preserve raw word anchors. Exact decoded
masks exclusively supply presence bits, scores and document frequencies. Property checks compare
it against the exact mask/judge across Unicode case forms, escapes and surrogate
pairs, including the host's complete ASCII Unicode case crossings.

Only possible matches pay for JSON decoding and the judge's shared readable-part
extraction. With technical content off, raw rows above 64 KiB enter the readable
SQL projection before the candidate scalar. This bounds JavaScript decoding by
readable prose even when ignored tool metadata fills a large stored row. Smaller
rows retain raw byte classification. Technical searches decode the bounded raw
row, retaining the complete shared readable technical extraction. Body reads use
the bounded SQL text projection for prose-only queries. Raw-negative metadata keeps its lightweight
classification; obvious unsupported shapes and attempted decode failures are
reported as skipped. Native JSON decoding preserves Unicode
escapes, surrogate pairs, control characters and literal backslashes exactly.
An escaped `/giu` alternation scans decoded strings for overlapping substrings;
complete-word boundaries belong to the body judge.

The substring mask covers at most 64 KiB of projected readable text per message.
Larger projections have unknown term presence. Known masks supply IDF corpus
counts, document frequencies and candidate scores. Unknown projections enter
the judge queue after known candidates, within the same judge and time budgets.
Returned hits take each session's best hit first, known-source before
unknown-source, then fill by the same order; an unknown-source hit from another
session can therefore precede a second known-source hit of one session. `prefilterBypassed`
reports unknown rows globally and per session, and the tool prints their count.
Each weight is `log(1 + N / max(df, 1))` over known collected candidates and
their term-presence bits. Known candidate rank uses the sum of present-term weights
and recency, across the scanned scope before choosing bodies.

The judge reads at most 600 candidate bodies, one materialized message at a time,
under the shared 16 MiB message bound. The shared readable-part extraction retains
native part indexes and excludes attachments and opaque state. Final scores sum
the weights of complete terms found across the message's prose, with an exact
case-insensitive query-phrase bonus equal to the sum of query-term weights.
Technical matches fill messages with no prose match when requested. Prose ranks
first within each known/unknown group, then score, then message recency. Results first take one hit per session,
then fill by rank without duplicating messages. Excerpts, at most 320 characters,
center on the rarest matched term in the selected readable part.

Collection stops at the 16,384-message recent window, 30,000 candidates,
600 contributing sessions or approximately
1.5 seconds; the complete
collection/body-judging operation has a 2-second processing budget; the bounded
ownership validation completes independently so verified partial results survive
judge-budget exhaustion. A running SQLite statement, JSON parse
or single-message judge finishes first. The response identifies collection,
judgement and time caps, so match counts and ranking explicitly describe the
examined subset. The capped note reports how many recent messages were examined,
newest first per project location; the agent tool also names the cap reasons.
`message_limit` identifies the fixed recent-window boundary. Oversized and
unsupported decoded rows contribute to `skipped`.
The verified session count covers all matched judged messages, including matches
beyond the returned hit limit. The compact tool output gives that count and cap
notice, followed by date, folder name, session ID, title, role and excerpt per hit.
It treats excerpts as untrusted data and gives the native full-session read command.

The plugin also exposes `historyRanked` with required `version: 1`, the same query
options, an optional opaque continuation, a 1–40 result limit (default 10), ranked
hits carrying the history hit fields plus `createdAt`, and bounded
per-session directory/workspace/count provenance with titles for every scanned
session, including rows that produce no match. Per-session candidate, judged and
matched-message counts let an ownership-validating broker reconstruct totals.
Its discriminant is `status: "ranked"`; blocked reads use the
shared pruning blocked result. This RPC is available to native callers. The
600-body judge budget and 320-character excerpts bound each 40-hit response.
The agent tool validates its own 1–20 limit (default 10) and query-only inputs.
The broker requests 40 per location, authenticates its own opaque envelope of
native per-location cursors against workspace, authorized directory inventory,
query/options and connection identity, and resumes only locations with remaining
history. The public `cursor` and `examinedBefore` retain continuation state and
owned examined ordinals. Per-request provenance reconstruction and all ownership,
deletion, cancellation and connection fences apply to each window. Tokens contain
binding digests and opaque native cursors; native paths remain broker-only.
The
CodeNomad HTTP broker uses the ranked method for workspace search and the literal
history contract for conversation search; generic RPC proxy access stays closed.

## Workspace search publication and continuations

Changing the trimmed query calls `query_changed`. Switching scope or toggling
technical results uses `reset_for_new_search`. Both paths clear `cursor` in
[`Search::reset`](../packages/rune-app/src/timeline/search/mod.rs).
**Search further back** in [`view.rs`](../packages/rune-app/src/timeline/search/view.rs)
sends the window cursor through [`Backend::rank_history`](../crates/codenomad-client/src/search/mod.rs).

- **Placement change before publication.** In
  [`history-ranked.test.ts`](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked.test.ts),
  `ranked publication drops a move to an unchecked subdirectory during the root check`
  moves winning session `s` from `/repo` to `/repo/moved` during the uncached
  `fresh === "root"` fence in [`queryRankedHistory`](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked-store.ts).
  The post-fence SQL `session_v2` snapshot rejects the changed directory and
  rebuilds hits and counts from surviving rows, publishing `peer` (`stable`,
  `scanned: 1`). Moving `s` to `workspace_id = 'other'` during the post-judge
  pass (`ranked publication excludes a contributor moved to another workspace after judging`)
  matches a fresh empty search. Opposite order: when `s` starts in `/repo/moved`,
  both [`rankedDirectoryOwnership`](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked-ownership.ts)
  passes verify it and `s` publishes. In [`ranked.rs`](../packages/server-rs/src/sessions/history_search/ranked.rs)
  and [`history_search.rs`](../packages/server-rs/src/sessions/history_search.rs),
  `worktree.updated` excludes an unowned contributor (`foreign_directory`), while
  a deleted root or surviving contributor trips deletion fences (`blocked: unavailable`,
  `initial_contrib_fences_scope_each_session_to_its_own_directory`).
- **Setup budget exhausted on continuation.** In
  `ranked continuation never returns its input cursor when setup consumes the scan budget`
  ([`history-ranked.test.ts`](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked.test.ts)),
  spending `RANKED_LIMITS.scanMs` before chunk 1 on an initial read emits a
  cursor at `through` (`scanned: 0`, `caps: ["scan_time"]`). The same stall on a
  continuation leaves `before === continuation.before`, throwing
  [`RankedHistoryRestartError`](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked-cursor.ts)
  so [`queryBoundRankedHistory`](../packages/opencode-plugins/src/opencode/session-pruning/history-ranked-service.ts)
  returns `restart_required` (**Start fresh search**). Opposite order: submitting
  that cursor within budget advances `before`, returns `"m"` and ends with
  `cursor: null`. A repeated cursor reaching [`Backend::rank_history`](../crates/codenomad-client/src/search/mod.rs)
  fails with `Blocked::Conflict` (**Retry**).

## Cleanup semantics

Reasoning and tools default on, and deleting whole older exchanges defaults
off. `previewTrim` streams messages and split parts one row at a time (512 MiB
maximum per row). When there is a prefix older than the most recent 64 MiB,
the dialog opens before technical planning. It displays the number of messages
to remove when prefix deletion is selected. `trimHistory` commits that selection
first. Its synchronous verification scan has a 15-second budget. If the broker
detaches, the client retries the exact confirmed request once to recover the
transaction receipt. An uncertain result stops further cleanup. If authentication
expires during a write, an in-app error records the uncertainty before reconnection.
Technical planning then scans the retained history, checking its digest
against the receipt, or the full history against the original preview when keeping
the prefix. A changed snapshot requires a new confirmation. With no removable
prefix or an older broker rejecting the preview route (400/404), technical
planning runs before confirmation. If a prefix snapshot times out or cannot
handle the storage, only independently verified technical candidates can be offered.
Other blocked previews report the refusal.
Forks without an idle marker keep their first group of prompts together.
Idle markers delimit turns and contribute to the digest only. The client tracks
submitted cleanups across conversation switches until each result arrives.

Technical planning reads compact candidates from assistant rows containing message IDs,
content hashes and technical-part counts, undone messages included. The server
answers it in the proven database (`sessions/history/native/cleanup/list.rs`),
reusing the verified binding across pages: rows by `seq`, in index order, up to
the first page's horizon, at most 1,024 candidates, 192 KiB of them and 500 ms a page. An
unreadable or oversized answer counts as skipped; a database that cannot be
resolved or has an unknown layout answers `unsupported_storage`. The client follows unique cursors until an explicit null, with
256 KiB per response and 24 MiB across all planning responses, counting each
continuation token by its retained 32-byte SHA-256 digest. A failed or
incomplete scan discards the plan. Execution sends at most 512 candidates per RPC.
Selecting just one kind uses `pruneKindBatch` with `only: "tool" | "reasoning"`
and a kind-specific receipt. Never fall back to `pruneBatch` for a single kind.
Both kinds together support 16-candidate chunks against an older broker or plugin. Each
batch opens one database connection with one fresh DB challenge and runs
bounded synchronous `BEGIN IMMEDIATE` slices (yielding between slices and
rechecking the durable native claim/ownership fence on each slice), isolating
every candidate behind a `SAVEPOINT` with its own content revision comparison
and atomic per-message receipt, and emitting at most one `pruned` event after
commit. Part indexes are computed from the authorized stored content inside that
transaction.

Technical pruning retains text and message/session metadata. A changed message is refused
rather than silently expanding what the user confirmed. Pre-compaction messages
are included; active/incomplete content is skipped. For a partial result,
[distinguish a slice boundary, rollback and post-commit media cleanup](SESSION_PRUNING_SAFETY.md#why-is-a-media-file-still-on-disk-after-cleanup).
Rune confirms the plan before sending it and keeps the confirmation busy
during submission. Any successful item triggers a history refresh in the
current view. The scan reports skipped messages across both categories once,
in the confirmation or after deferred planning. The result distinguishes this
scan coverage from failed writes
and carries the confirmed prefix deletion count through a later failure
(`packages/rune-app/src/shell/command_palette/actions.rs`).

A broker timeout after dispatch can return HTTP 200 with every candidate in
that request marked `blocked: unavailable`, leaving the write outcome
uncertain. The client counts these as blocked items. If the batch completes
with zero successes, Rune reports the failures and skips its direct history
refresh. A batch request that returns an error to the client refreshes the
current view, except on authentication failure. Identical retries use the
same durable receipts; the best-effort pruning event can independently
invalidate history in connected Rune views (`packages/server-rs/src/sessions/pruning.rs`,
`crates/codenomad-client/src/message_actions.rs`).

## Validation

Plugin regression cases live beside the readers in
`packages/opencode-plugins/src/opencode/session-pruning/`. Rune exercises
scoped preview and anchor behavior in `packages/rune-app/src/timeline/search/tests.rs`
and command-palette confirmation in
`packages/rune-app/src/shell/command_palette/p0_tests.rs`.

`scripts/test-session-history-native.mjs` runs only inside the isolated pruning
fixture, checking counts, search, cleanup, exact batch replays and multi-session
ranked provenance against a real daemon. Pure ranking tests cover Unicode terms, frequency weights, phrase
bonuses, diversity, dates and cap formatting. Synthetic SQLite/filesystem tests cover
physical clone/worktree ownership, unknown identities and adversarial large-row
yield progress, tool-heavy rarity ranking, exact control/Unicode
escape decoding and IDF isolation from unknown projections. The native fixture also checks dotted-capital-I and
mixed-accent/Kelvin/long-s scalar matching, plus large-row bypass reporting.
Synthetic SQLite tests cover scope,
prefilter supersets and selectivity, multiline rarity ranking, bounded materialization, cancellation, yielding and time/candidate
caps; registration tests exercise the tool, RPC, storage challenge and caller fences.

The ignored-tool-metadata regression uses real SQLite rows, event-loop turns and a
controlled slice clock. It checks yielding at the 40 ms slice, within-chunk streaming
and prose-only JavaScript decoding below 64 KiB on 12.7 MB stored rows.
Single-row SQLite projection and technical JSON decoding finish before yielding;
measure their machine/load-dependent cost separately.

The parent fixture also checks active-generation refusal and
pre-compaction discovery. Never point it at a user's DB or shared daemon; report
native Windows, browser rendering and other platforms as separate validation claims.

`node scripts/benchmark-session-history.mjs [baseline-ref]` compares direct
SQLite scan cost on a synthetic in-memory database. Both benchmarks load only the
baseline entry module from the Git revision (`HEAD` by default) and resolve
its imports from the working tree. Shared dependency changes affect both runs.

`node scripts/benchmark-ranked-history.mjs [baseline-ref]` measures three searches
per implementation on 40,000 synthetic multiline assistant/tool messages with
accents, ANSI output and native-style project/session indexes. It reports
coverage, rows/second, first-row latency, the longest synchronous scan step,
the query plan and first hit. `projectedParses` counts JavaScript `JSON.parse`
calls during SQLite candidate-scan steps only; body-judge decodes happen
later. The fixture uses its own in-memory database and synthetic inputs.

## Agent conventions

- Change a search rule of the plugin and its copy in `sessions/history/native/search/` together.
- Ranked search belongs in `history-ranked-store.ts`, with pure ranking in `history-ranking.ts` and the necessary byte predicate in `history-ranked-prefilter.ts`; share scope SQL, readable extraction, text projection and message bounds through `history-content.ts`. Preserve newest-first bounded streaming, deterministic recent-window coverage and the raw-predicate superset property; use native-style indexes in latency regressions. Compute masks only from decoded shared readable sources; unknown projections stay outside IDF and behind known candidates. Preserve the literal `history` RPC contract. Keep Unicode/control-escape selectivity, dotted-I self-matches, tool-heavy rarity/unknown ordering, large-projection responsiveness/reporting, partial results at the judge deadline and verified-match provenance tests whenever ranking changes. `history-ranked-ownership.ts` owns request-local physical ownership and the uncached publication fence; bind both root and common-directory device/inode identities. It uses the plugin's `checkout-identity.ts` with explicit depth limits. Rust implements its own workspace discovery in `packages/server-rs/src/worktrees/`. Never add Git process spawns to ranked ownership, caller scope selectors, caller-supplied regular-expression execution, transcript indexes or generic RPC routes. Tool registration and disposal follow the pruning bundle's backend presence.
- Run search outside the transcript store. Keep ranked capability scoped to the
  connection, preserve broker order, and report each ranked window's examined
  range. Never compare scores across independently weighted windows or replay
  earlier windows to reach a continuation.
