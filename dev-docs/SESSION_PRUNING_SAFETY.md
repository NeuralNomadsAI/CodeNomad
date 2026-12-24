# Pruning safety boundary

Pruning relies on OpenCode's internal storage contract. Across runtime
versions, admission for each write is based on live storage, session identity
and execution claim checks. Coordination assumes one native daemon owns
database writes.

## Native ownership

The [native execution service](https://github.com/anomalyco/opencode/blob/v2/packages/core/src/session/execution.ts)
commits the durable `session_v2.time_suspended` claim with the start event
before entering the runner. The claim spans the whole busy period, including
coalesced queued or steered drains. One terminal event settles that period:
success, failure or deliberate interruption releases the claim, and shutdown
preserves it for recovery.

`packages/opencode-plugins/src/opencode/session-pruning/claim-fence.ts` reads
the durable claim under the SQLite write lock, even after the process stops.
A non-null claim blocks pruning; a claim writer arriving after the lock waits
for the transaction. The plugin also rechecks `time_compacting`, staged
`revert`, directory, project and workspace under the same lock.

Pre-commit readers can finish with their captured snapshot. Read-only
auxiliary [`Session.generate`](https://github.com/anomalyco/opencode/blob/v2/packages/core/src/session/generate.ts)
previews history and sends a model request outside the execution claim. A
prune can commit while that request is still using its captured history.
Fresh native history observes the committed result. The isolated
`scripts/test-session-pruning-native.mjs` fixture exercises active-generation
refusal, the next primary request, fork isolation, pre-compaction content and
daemon restart.

## Identity, transaction and replay

1. Require an explicit pruning request and compatible storage, an absolute existing local
   DB path, native session ownership matching the plugin location, and a fresh random
   `ctx.storage` challenge, visible through the candidate connection in the same
   DB's `kv` table (so a same-session backup copy fails).
2. Use synchronous `node:sqlite`, `busy_timeout=0`, then `BEGIN IMMEDIATE`. Do not
   await anything while holding the write lock. This avoids blocking a native async
   transaction that needs the same JS event loop to complete.
3. Recheck identity and claim. Reject unknown schema/query failures, attached
   databases, remote event ownership, retained event rows for the aggregate, and
   trigger definitions outside the audit in
   `packages/opencode-plugins/src/opencode/session-pruning/derived-triggers.ts`
   (OpenCode's `session_search` layouts `compact` and `text`, and the Missions
   journal-head triggers). An installed search layout requires every trigger in
   its audited definition. Reject conflicting derived table or source view
   definitions, added indexes on the derived tables or FTS5 shadow tables, and
   every foreign key referencing a `session_search*` table,
   `codenomad_mission_head_v1` or `session_part`, regardless of its action.
    The foreign-key comparison is case-insensitive. Definitions must match
    the audited, comment-free SQL after collapsing SQLite's ASCII token
    separators outside quotes. Commit only when the receipt insert wrote one row.
   Never rewrite/replay events to repair them or mutate V1 tables.
4. For technical content, bound/read the row, check assistant completion, completed/error tool state,
   known content kinds, selected technical indices and canonical SHA-256 revision.
   Reconstruct ordinal split parts followed by the inline tail. Delete only selected
   split rows and selected inline entries; retained split ordinals and bytes stay intact.
   Update only envelope `$.content`, with CAS against its exact stored row data.
   The independent whole-exchange option uses `trim.ts`. Count the stored
   message and split-part payload bytes backwards in sequence order through
   64 MiB, retaining the user prompt that begins the crossing exchange.
   The first prompt after the preceding `idle` opens the turn, including
   later prompts steered into it. Sessions without markers use each prompt.
   Preserve the latest marker so a fork ending mid-turn retains its grouping.
   Extend the retained window through each retained compaction's `metadata.keepID`
   and its enclosing prompt. OpenCode reconstructs recent text from this range
   (`session/history.ts`, `withRecentText`). Keep older system notices with
   `metadata.notice: "instructions"` from `instruction_state.epoch_start` on:
   OpenCode renders that baseline plus these chronological changes. Without
   epoch information retain all instruction notices. Retain running shells
   and shells awaiting their terminal event so OpenCode can store the result.
   Under the write lock rederive the boundary and match the full transcript
   digest, retained ID and deletion count. Allow only the native split-part
   cascade from messages. Release media references of the removed messages
   and collect only their unreferenced blobs. Delete eligible rows in one
   transaction and leave the retained sequence numbers intact.
5. Insert a content-free receipt in the same transaction; commit or roll back both.
   An identical retry that passes authorization returns its stored receipt before
   interpreting part indexes again. Receipts are retained indefinitely.
6. Emit the custom event on a best-effort basis after commit.
   Rune refreshes through the native API according to the
   [cleanup result](SESSION_HISTORY_QUERIES.md#cleanup-semantics);
   reconnect reconciles authoritative data.

CodeNomad's write path lives in
`packages/server-rs/src/sessions/history/native/cleanup/` and holds the rules of
`packages/opencode-plugins/src/opencode/session-pruning/service.ts` and
`transaction.ts`; see [session content pruning](SESSION_PRUNING_RPC.md) for how
it proves the database.
Use the shared daemon for native writes; keep direct writers and concurrent
daemon instances away from its database.

## Message prune flow

Choose **Remove tools and reasoning from this response** on a completed
assistant reply. The [menu](../packages/rune-app/src/chat/message_actions/menu.rs)
checks for technical parts. The [action](../packages/rune-app/src/chat/message_actions/state.rs)
requires an idle session and settled history. The [native execution claim](#native-ownership)
protects the write if another turn starts after confirmation.

1. **Preview and confirmation**: Single-message Prune calls
   `POST /api/workspaces/:id/session-pruning/preview` and requires
   `liveMutation: true` and a valid `revision`. In the
   [single-message fixture](../packages/rune-app/src/chat/message_actions/tests/fork_and_streaming.rs),
   the preview for `answer` lists a tool at index 5 and reasoning at index 2.
   The [client](../crates/codenomad-client/src/message_actions/prune.rs) sorts
   these into `indexes: [2, 5]`. The dialog shows the counts. Multi-message
   turns confirm local counts first, then resolve each message through
   `prune_selected_parts` ([SESSION_PRUNING_RPC.md](SESSION_PRUNING_RPC.md)). Scope
   changes drop pending confirmations and stale outcomes.
2. **Indexes and revision**: Confirming sends `POST .../session-pruning/prune` only
   when connection, workspace, session and directory match the preview. Selected-part
   and turn deletes capture the preview `revision` before reading the native message
   and require exact index-kind parity. The submitted `revision` and sorted `indexes`
   bind directly to `planPrune` under the
   [transactional check](#identity-transaction-and-replay)
   ([planner.ts](../packages/opencode-plugins/src/opencode/session-pruning/planner.ts));
   the client requires a `pruned` reply matching `messageID`, `removedCount` and a
   valid `revision`.
3. **Rejection**: Ambiguous local parts fail before HTTP
   ([pruning.rs](../packages/rune-app/src/chat/message_actions/pruning.rs)). Drift
   between preview and message read aborts before `prune`; stale revisions, invalid
   indexes or active claims block the write. For a failed request in the
   current view, follow the error dialog in
   [dispatch.rs](../packages/rune-app/src/chat/message_actions/dispatch.rs).
4. **Reread**: Settled `Prune` and `PruneParts` attempts refresh revert-boundary
   metadata and resume the active reader on `Bookmark::Latest`
   ([lifecycle.rs](../packages/rune-app/src/chat/reader/lifecycle.rs)), reconciling
   the transcript with committed storage.

Compare the [pruning tests](../packages/rune-app/src/chat/message_actions/tests/pruning.rs)
with the [dialog tests](../packages/rune-app/src/chat/message_actions/tests/dialogs_and_speech.rs).

## Why is a media file still on disk after cleanup?

Start with the message's [result and receipt](#identity-transaction-and-replay).
In the [batch fixture](../packages/opencode-plugins/src/opencode/session-pruning/message-storage.test.ts),
two messages release private media in one transaction. The database accepts
the receipt for `m_ok` and ignores the insert for `m_fail`. Only `m_ok`
commits its edit. The second message keeps its media row, reference and file.

Distinguish three cases before interpreting the file:

- **The slice ended early.** The [service](../packages/opencode-plugins/src/opencode/session-pruning/service.ts)
  advances by the number of returned entries and rechecks authorization
  for the next slice. Look for the message there.
- **The write rolled back.** A [savepoint](../packages/opencode-plugins/src/opencode/session-pruning/transaction.ts)
  isolates a rejected message. If the outer transaction aborts, even earlier
  edits in that slice roll back. Compare [both outcomes](../packages/opencode-plugins/src/opencode/session-pruning/history.test.ts).
- **The edit committed.** [Disk cleanup](../packages/opencode-plugins/src/opencode/session-pruning/media-blob.ts)
  runs after commit. Under a new write lock it checks for any `blob_v2` row
  with the same hash. A [second session or standalone row](../packages/opencode-plugins/src/opencode/session-pruning/media-blob.test.ts)
  can keep the file. A busy database or failed unlink can also leave it in place.

For a lost response, follow [batch recovery](SESSION_HISTORY_QUERIES.md#cleanup-semantics).
Never delete a file manually based on one message's receipt.

## Meaning of deletion

- **UI**: A prune event invalidates the affected display and clears the
  live reader's resident rows, pending tool updates and overlap state before
  scheduling a fresh native history read for an active reader. Warm displays
  carry a history fence (`crates/codenomad-client/src/recovery/transport/`,
  `crates/codenomad-client/src/recovery/reader/`).
- **Model context**: future primary reads omit deleted technical blocks when that
  history is in the context window. Copied summaries, native checkpoints and forks
  keep their content. Provider-specific state continuation and budget estimates
  need their own validation.
- **Persistence**: the optional prefix deletion includes user prompts and replies.
  Technical cleanup edits selected V2 parts in split rows or inline arrays. Usage/cost record past
  execution and stay unchanged.
- **Physical storage**: freed SQLite pages become reusable. Physical compaction
  is separate maintenance.

SQLite integrity, application replay, UI cache state and provider payload correctness
are distinct checks. Never point a real daemon at an offline-pruned database copy.
