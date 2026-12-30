# Session history: ranked search, continuations and cleanup

Part of [SESSION_HISTORY_QUERIES.md](SESSION_HISTORY_QUERIES.md).

## Ranked agent search

The ranked scan, directory proof, prefilter and scorer live together in
`packages/server-rs/src/sessions/history/native/search/`.

`codenomad.session_search({ query, since?, until?, limit?, includeTechnical? })`
searches the calling session's Location directory tree, native workspace identity,
and current project plus `global` history. The calling session's exact Location
and project are checked before and after the read. Before collecting candidates,
the server checks each contributing directory's physical Git common directory
against that Location with a filesystem-only reader that follows administrative
files, linked worktrees and plain subfolders. Independent nested clones are
excluded, including `global` history. Missing, unreadable, ambiguous and
environment-overridden identities fail closed. A verified non-Git Location owns
its physical root and plain descendants whose bounded discovery reaches that root
without finding a checkout or bare/separate Git directory. This includes temporary
and directory-only projects. Physical path, device/inode and discovery identity
bind the root across final revalidation; unrelated folders and nested
repositories stay excluded.
Directory checks are bounded to 600 directories per request.
Fresh ownership passes bracket body judging, independently of its time budget.
An uncached root/common-directory fence follows the final directory pass
immediately before publication. Both physical directories' device/inode
identities are bound; any observed root replacement invalidates the request.
These checks filter returned titles, hits, provenance and counts. `exclusions`
reports `foreign_directory`/`unknown_directory` reasons without rejected directory
details.

Queries contain literal Unicode letter/number/underscore words of at least two
characters. The six longest distinct case-insensitive terms drive the search.
Tokens retain their original spelling and deduplicate by `/iu` equivalence, keeping
dotted-capital-I exact self-matches intact.
The judge compares complete Unicode words, including accented French text. Optional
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

The candidate filter receives bounded raw UTF-8 bytes, avoiding decoding and JSON
work for negative rows. Each term supplies a necessary ASCII anchor (at most two letters,
digits or underscores) with its ASCII case forms; Kelvin/long-s crossings and
escaped letters/surrogates conservatively enter exact decoding. Wholly non-ASCII
terms and technical numeric/null canonicalization also retain exact decoding.
Prose control escapes such as ANSI `\u001b` preserve raw word anchors. Exact decoded
masks exclusively supply presence bits, scores and document frequencies. Property checks compare
it against the exact mask/judge across Unicode case forms, escapes and surrogate
pairs.

Only possible matches pay for JSON decoding and the judge's shared readable-part
extraction. With technical content off, raw rows above 64 KiB enter the readable
SQL projection before the candidate filter. This bounds decoding by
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

`historyRanked` takes a required `version: 1`, the same query options, an optional
opaque continuation, a 1–40 result limit (default 10), and returns ranked hits
carrying the history hit fields plus `createdAt`, with bounded per-session
directory/workspace/count provenance and titles for every scanned session,
including rows that produce no match. Per-session candidate, judged and
matched-message counts let the ownership validation reconstruct totals.
Its discriminant is `status: "ranked"`; blocked reads use the shared pruning
blocked result. The 600-body judge budget and 320-character excerpts bound each
40-hit response. The agent tool validates its own 1–20 limit (default 10) and
query-only inputs. Workspace search requests 40 per location, authenticates its
own opaque envelope of per-location cursors against workspace, authorized
directory inventory, query/options and connection identity, and resumes only
locations with remaining history. The public `cursor` and `examinedBefore` retain
continuation state and owned examined ordinals. Per-request provenance
reconstruction and all ownership, deletion, cancellation and connection fences
apply to each window. Tokens contain binding digests and opaque per-location
cursors; native paths stay inside the server. The CodeNomad route uses the ranked
method for workspace search and the literal history contract for conversation
search; generic RPC proxy access stays closed.

## Workspace search publication and continuations

Changing the trimmed query calls `query_changed`. Switching scope or toggling
technical results uses `reset_for_new_search`. Both paths clear `cursor` in
[`Search::reset`](../packages/rune-app/src/timeline/search/mod.rs).
**Search further back** in [`view.rs`](../packages/rune-app/src/timeline/search/view.rs)
sends the window cursor through [`Backend::rank_history`](../crates/codenomad-client/src/search/mod.rs).

- **Placement change before publication.** A session moved to an unchecked
  subdirectory or another workspace during the read is dropped, and hits and
  counts are rebuilt from the surviving rows.
  In [`ranked.rs`](../packages/server-rs/src/sessions/history_search/ranked.rs)
  and [`history_search.rs`](../packages/server-rs/src/sessions/history_search.rs),
  `worktree.updated` excludes an unowned contributor (`foreign_directory`), while
  a deleted root or surviving contributor trips deletion fences (`blocked: unavailable`,
  `initial_contrib_fences_scope_each_session_to_its_own_directory`).
- **Setup budget exhausted on continuation.** A stall before the first chunk of
  an initial read emits a cursor at `through` (`scanned: 0`, `caps: ["scan_time"]`).
  The same stall on a continuation returns `restart_required`
  (**Start fresh search**). A repeated cursor reaching
  [`Backend::rank_history`](../crates/codenomad-client/src/search/mod.rs)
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
prefix or an older CodeNomad server rejecting the preview route (400/404), technical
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
incomplete scan discards the plan. Execution sends at most 512 candidates per
request. Selecting just one kind adds `only: "tool" | "reasoning"`, with a
kind-specific receipt. Never drop `only` for a single kind. Both kinds together
support 16-candidate chunks against an older CodeNomad server. Each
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
