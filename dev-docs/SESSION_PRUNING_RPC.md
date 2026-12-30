# Session content pruning

## Status and safety boundary

The Rust server answers CodeNomad's cleanup routes itself, in the daemon's
SQLite database. Writes require explicit selection and the
[audited storage and execution checks](SESSION_PRUNING_SAFETY.md). A database the
server cannot resolve or prove on this machine yields a localized refusal.

## Integration

Pruning edits stored messages through fixed routes; no SQL or generic RPC access
is exposed.
## Modules and request flow

`packages/server-rs/src/sessions/history/native/cleanup/`:

- `serve.rs`: what the cleanup routes ask — previews read under a proof, writes
  made through the gate.
- `mod.rs`: the preview of one answer and the plan of a prune, read only, with the
  native read form of rows stored with OpenCode's optional media storage
  (`experimental.media_blob`: `media:<sha256>` refs into `blob_v2` with disk files
  under `<data>/blobs/<hash>` owned through `blob_ref_v2`, or legacy SQLite
  `blob`/`blob_ref`). Byte budgets are measured on that form. Ref-backed rows with
  unknown blob storage fail closed as `unsupported_storage`.
- `list.rs`: the compact candidates of a whole conversation's prune, page after
  page, behind `session-history/query` with `purpose: "prune"`.
- `gate.rs`: the server's only write path. It proves the database with a value
  written for that write and holds it and the execution-claim checks under
  `BEGIN IMMEDIATE`.
- `audit.rs` and `audited_*.sql`: the triggers and derived objects a write accepts.
- `prune.rs`: technical parts removed with `json_remove`, so kept parts keep their
  stored spelling, and content-free receipts.
- `trim.rs`: whole-exchange cutoff. It walks the history before the lock and uses
  that walk only while `PRAGMA data_version` says nothing was committed since.

Two servers on one database can write at once: the one that finds the lock taken
or a later value stored proves again and reruns its request after a short random
pause, for up to 10 seconds, then answers `maintenance_required`; receipts make
the rerun safe. No attempt starts once the caller has left or been told it
failed, and nothing that follows hides what an attempt committed.
A write still in its job after a second under the lock is rolled back. After a
slice that held the lock that long, a batch pauses, tries it once more if time
is why it failed, and refuses the rest after two in a row. A trim's write has 4 s
under the lock, under the 5 s OpenCode's writes wait. Removing 5,145 messages
held it 0.09 to 0.42 s on a calm disk and 0.15 to 0.63 s on a busy one.
A write lists the blob files it frees in `kv` (`codenomad/freed-blob/`) inside
its transaction. After the commit it deletes every listed file that no
`blob_v2` row names; one that stays is listed until a later write.
After a commit, `packages/server-rs/src/sessions/pruned.rs` sends one
`rpc.codenomad.session-pruning.pruned` event per request to this server's event
pipeline, and writes it to the OpenCode space `codenomad.session-pruning` (one
key, `pruned`), without waiting. Each server subscribes its `/api/event` stream
to that space from its current cursor and relays what another server wrote; it
ignores its own.
History reads authorize the session's directory and revalidate connection,
placement, deletion and cancellation before publication
(`packages/server-rs/src/sessions/history/`). Cleanup routes authorize the
directory the same way, require the session to be in the project OpenCode gives
that directory, and revalidate before reading or writing
(`packages/server-rs/src/sessions/pruning.rs`).
History searches capture the published workspace record, native root Location,
connection object and monotone deletion/display fences. History pages authorize
their selected inventory directory, ranked history does so for each queried
directory on every continuation, and both revalidate session and directory
ownership before publishing (`packages/server-rs/src/sessions/history_search.rs`,
`packages/server-rs/src/sessions/history_search/ranked.rs`).

History navigation has separate 15-second budgets for reading the request
body and preparing the response. The materialized response stream has its
own 120-second limit. Single-message pruning has a 15-second processing
budget. Prefix preview, prefix deletion and batch pruning have 30 seconds.
A started write keeps its deletion permit until it ends, after the caller leaves
or its budget runs out.
The [panel script broker](PANEL_EXTENSIONS.md) checks the enabled package's
exact digest and method grant, then rechecks the enabled digest before
publication (`packages/server-rs/src/extensions/scripts.rs`).

Rune offers part, message, group and session cleanup. For selected parts,
`crates/codenomad-client/src/message_actions.rs` captures the authoritative
SHA-256 revision from the pruning preview before fetching the native message.
It requires the two reads to agree on every technical part's index and kind,
then resolves each selection uniquely: tools by ID, reasoning by text (or
retained prefix and total UTF-16 length) and creation/completion timestamps.
It submits the resolved indexes with the original preview revision, so the
transaction refuses changed content. Whole-session
cleanup uses compact planning and batch pruning through the
[history routes](SESSION_HISTORY_QUERIES.md).
The server compares that revision with the reconstructed native read form,
deletes selected split rows and removes selected entries from the inline tail under the same write lock.
Retained split rows keep their original ordinals and JSON bytes; native readers order ordinals without requiring contiguous values.
The envelope's exact-data CAS, part deletion and receipt commit together. In the same transaction it releases the
`blob_ref_v2`/`blob_ref` rows of refs the removed parts alone named, deleting unreferenced `blob_v2`/`blob` rows
(and reclaiming unreferenced `<data>/blobs/<hash>` files after commit under a brief write lock),
as native content updates do. Prefix trims also delete trimmed `session_asset` rows before deleting messages.
Selections allow up to 100,001 unique indices (0-100,000), within a 1 MiB broker
body. Each message must fit the 16 MiB stored and serialized native-read budgets,
with or without media refs; larger messages fail closed.

`POST /api/workspaces/:id/session-pruning/{preview,prune}` takes the explicit
`scope: "older"` bodies for a prefix trim. The write requires the preview's first
retained turn row ID, removed message count and SHA-256 digest. The transaction
checks deleted idle markers separately from the reported message count. Both
routes validate workspace ownership from the native session location and
participate in the worktree deletion fence. Server authentication middleware
protects them, and the instance proxy blocks arbitrary RPC.
Single-message, prefix and batch pruning call the server's `is_ordinary_session` check
before dispatch. It screens session ID, carrier metadata, model provider and
title. The server supports preview and history reads for technical carrier
sessions (`packages/server-rs/src/sessions/pruning.rs`).

Confirmed prunes trigger native history reads; see
[batch cleanup semantics](SESSION_HISTORY_RANKED_SEARCH.md#cleanup-semantics).
`rpc.codenomad.session-pruning.pruned` contains the session ID, one cleaned
message ID and its content revision. Rune invalidates affected history displays and fences
stale window completions (`packages/rune-app/src/chat/message_actions.rs`,
`packages/rune-app/src/chat/events/`).

The receipt and content change commit together. An identical retry returns the
stored receipt and re-emits the event after it passes the current storage,
ownership and claim checks. Execution, compaction or a staged revert can
block receipt lookup. Receipts store hashes, counts and IDs. Event delivery
is best-effort. After a timeout, re-read or retry the **same** request.

## Image gallery

`packages/server-rs/src/sessions/history/native/gallery/` and `gallery_image.rs`
recompute every answer from one owned session's stored transcript within a read
transaction, under the [database proof](SESSION_HISTORY_NAVIGATION.md#native-history-reads).
They read stored tool payloads and blob metadata before the staged revert
message's `seq`; a missing boundary row leaves the full sequence visible. Panel
scripts reach them through `sessions/pruning_panel.rs`.

- `images({ sessionID, cursor?, prompts? })` lists, newest first, one `image` entry
  per image file (`image/png|jpeg|gif|webp|avif`) of a `read` tool part and one
  `generation` entry per image tool call — both Code Mode `generate_image` calls
  recorded in `part.state.metadata.toolCalls` on an `execute` part and
  stored direct `generate_image` / `experimental_image_generate` tool parts
  — in part, call and file order. A page holds
  at most 32 assistant messages, 32 MiB of stored JSON (each row size-checked
  before it loads; a row over 16 MiB gives `blocked: limit`), 64 entries and 1 MiB
  serialized. Every admitted row is emitted before the cursor advances: a row the
  byte budget refuses becomes the cursor at offset 0; a full page points at the next
  entry. Cursors bind the scope and boundary (`blocked: conflict` otherwise) and
  carry `through`, the highest assistant or synthetic `seq` of the first page.
  Media refs list from blob sizes only, and missing blobs are omitted.
- `imageRead({ sessionID, target })` reads the bytes behind a membership check in
  the same bounded read. A valid tool file outside the gallery
  returns `blocked: not-gallery`; an absent row returns `blocked: missing`;
  a mismatched digest or invalid slot returns `blocked: unavailable`. A row
  over 16 MiB returns `blocked: limit`. Decode bounds belong to the caller's
  channel.
- `imageReference({ sessionID, target })` takes an image target or a generation
  target `{ messageID, part, call?, digest }` (`call` indexes
  `part.state.metadata.toolCalls` on an `execute` part). The generation
  digest is SHA-256 of
  `partID + NUL + callIndex + NUL + jobID` for Code Mode or
  `partID + NUL + jobID` for direct calls, using an empty string if no job ID
  resolves. The method returns
  `{ status: "path", path }` with a location-relative path for the exact target,
  `{ status: "refused", reason }` with `unverifiable`, `outside`, `changed`,
  `not-gallery` or `missing`, or `{ status: "blocked", reason }` for failures
  such as mismatched location or unsupported storage.
Generation annotations (`generationKey`, `parentKeys`, `otherRefs`) appear only on
proven images; other image entries are `origin: "unverifiable"`. The gallery can
list an image whose URI cannot be embedded; `imageRead` returns
`blocked: unavailable` for it.
The proof covers the window rows, up to 32 older assistant rows within 32 MiB, and
one scan of at most 4,096 synthetic rows from the lowest covered `seq` to `through`,
decoded by SQLite only for rows of at most 64 KiB. A read of file `F` over
`[time.ran, time.completed]` requires a complete notice scan and coverage of
the item's whole range (its message and the 31 before it, within 32 MiB,
unless the session starts sooner; an oversized row or scan cap can cut
coverage). An undecoded row at or above the item's coverage floor blocks
proof if it may be dated at or before the read's end. Writer candidates are
calls from that floor through the read message's sequence that may write
`F` and started by the read's end or at an unknown time. The
proof requires one possible writer after excluding failed candidates whose
unique decoded error notice predates the remaining writer's start. OpenCode
delivers an error notice after the failed run settles. Cancelled calls remain
possible writers because cancellation notices can precede the end of a write.
The writer must have a completed tool state and a `jobID`. Its single completed
notice must name `F` between the writer's start and the read's start; a notice
from another job naming `F` in the interval from that notice through the read's
end blocks proof. Parents of a proven call follow the same rule over the
generation's own interval. Completed direct calls take their stem from
`metadata.path`. Completed Code Mode calls derive it from a resolvable
`input.path`, excluding home-relative paths. `gallery/proof.rs`
matches the Code Mode notice by stem in the exclusive interval between the
call's start and the next eligible Code Mode writer's start, requiring
each earlier interval to have one matching notice. Errored Code Mode calls
are excluded from notice pairing.

An eligible Code Mode writer can precede its notice by up to 32 intervening assistant
rows within 32 MiB. Pairing checks back from the notice through the possible
writer. On continuation, SQLite checks up to 32 newer assistant rows within
32 MiB for intervening calls, separately from the older rows. Each intervening
row's pairing metadata must fit 64 KiB, including rows on the current page.
`imageReference` reuses its recent-write scan for this check. Incomplete
coverage or duplicate notices for a job leave its identity unknown.

Calls whose stem is
unknown remain possible writers of any file. Relative read names and parent
references resolve lexically against the session directory in the daemon's
path style (Windows without case); one outside the location has no label and no
reference. Generation entries carry a tool state and a job outcome. A
non-completed tool has outcome `none`; a direct completed call lacking a
job ID has tool state `unknown` and outcome `none`. Other completed calls
use the outcome of their verified unique notice (`completed`, `error`,
`cancelled`) or `unknown` if unresolved.
`prompts: true` adds `prompt` (8 KiB of UTF-8, then `promptTruncated`)
and `model` to generations and proven images only in a root session marked
`codenomad.companion: design`; the host grants it. The strict gallery schema
allows `kind`, a digest-bound message target with part and file or call
ordinals, a series key and time. Image entries add label, MIME, origin and
optional `generationKey`, `parentKeys` and `otherRefs`; generation entries
add their key, tool state and outcome.

`imageReference` checks later writes recorded in the bounded transcript. The
newest 32 assistant rows within 32 MiB must reach the item, with a complete
notice scan. An undecoded row dated from the read's start (or the generation's
notice time), or a call from then that may write any file, is `unverifiable`.
A call to the same stem from then or another notice naming the file later
returns `changed`. A generation target is `unverifiable` if the scan cuts
its range or two jobs report the same file at the same instant. Other calls
in the item's range or later that may write its file and started before its
notice (or at an unknown time) each require a completion time and a verified
completion or error notice.
The result is a lexical Location-relative path for composer prefill. The method
checks recorded calls and notices only. Opening the file requires normal
file access checks.

Consumed contracts: `read` tool `state.content` files, image tool parts under either name
(`state.status`, `state.input.prompt|images`, `state.metadata.path` as the stem, `jobID`, `model`,
`time.ran|completed`) and its synthetic notices (`metadata.source|jobID|state|path`,
text `Saved image: <file> (`). A change leaves generations `unknown` and images
unverifiable.

## Images conversation

A location's Images conversation is its newest unarchived root session whose
`metadata."codenomad.companion"` is `design`. The server finds and creates it
for the panel methods `conversation.status`, `conversation.open` and
`conversation.startNew`
(`packages/server-rs/src/sessions/images_conversation.rs`), at the displayed
session's owned directory, or the workspace's native directory for an empty
selection.

- The lookup reads `session_v2` in the
  [proven database](SESSION_HISTORY_NAVIGATION.md#native-history-reads): the
  location's directory and project, no workspace, root, unarchived, newest by
  `time_created DESC, id DESC`, over at most 20,000 roots: `found`, `absent` only
  after a complete scan, else `unknown`. Any doubt about the database also answers
  `unknown`, and then no mode creates.- `open` creates only when the lookup is `absent`; `new` creates once the
  database has been read. One lock in the server serializes both, from the
  lookup until the creation is answered and confirmed, even when the caller is
  gone. The project and the OpenCode connection are checked again right before
  the creation.
  Two servers sharing one OpenCode can each create one, and the lookup then
  picks the newest.
- Creation is `POST /api/session` with the title `Design`, the location and the
  marker. When the Supervised preference supplies a rule block, it is sent with
  it and confirmed with `permission_mode::confirm_root`.
- A successful `open` or `new` adds the location's `.codenomad/design/` to the
  repository's `info/exclude` (`packages/server-rs/src/worktrees/exclude.rs`)
  without holding the reply. `status` of the displayed Design conversation does
  the same and reports `gitExclusion`: `excluded`, `not-repository` or
  `unavailable`.

## Coordination and checks

Locking and claim checks: [the audited boundary](SESSION_PRUNING_SAFETY.md).

```powershell
cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml -- sessions::pruning cleanup::
```

## Agent conventions

- Keep pruning explicit and capability-checked. The server writes only inside a
  transaction under a verified storage identity and native execution claim fence.
  Keep generic RPC access closed and native fixtures isolated from shared services
  and user databases.