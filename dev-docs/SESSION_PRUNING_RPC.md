# Session content pruning

## Status and safety boundary

The Rust server answers CodeNomad's cleanup routes itself, in the daemon's
SQLite database, whether or not the CodeNomad plugin is installed. Writes require
explicit selection and the
[audited storage and execution checks](SESSION_PRUNING_SAFETY.md). A database the
server cannot resolve or prove on this machine yields a localized refusal. The
plugin registers `preview`, `prune`, `previewTrim`, `trimHistory`, `pruneBatch`
and `pruneKindBatch` with the same rules.

## Integration

Pruning edits stored messages through fixed routes; no SQL or generic RPC access
is exposed.
## Modules and request flow

`packages/opencode-plugins/src/opencode/session-pruning/`:

- `contract.ts`: bounded, strict RPC schemas, no SQL/path/replacement-content inputs.
- `revision.ts`: browser-safe canonical content hashing.
- `planner.ts`: completed-assistant checks and technical-part-only selection.
- `preview-store.ts`: explicit read-only database access, including history before compaction.
- `media-blob.ts`: the native read form of rows stored with OpenCode's optional
  media storage (`experimental.media_blob`: `media:<sha256>` refs into `blob_v2`
  with disk files under `<data>/blobs/<hash>` owned through `blob_ref_v2`, or
  legacy SQLite `blob`/`blob_ref`). Pruning preview, revision checks and history
  windows inline available blobs or use the native unavailable placeholder, with
  byte budgets measured on that form. Ref-backed rows with unknown blob storage
  fail closed as `unsupported_storage`.
- `history-store.ts`: whole-session prune planning projects stored media before
  hashing each candidate, so the confirmation carries the native-form revision
  checked by `transaction.ts`. A failed projection counts as skipped.
- `database-path.ts`: daemon-side OpenCode data-directory/environment conventions, with an optional path override.
- `transaction.ts`: synchronous content-only CAS and atomic idempotency receipt.
- `trim.ts`: whole-exchange cutoff, snapshot comparison, prefix deletion and receipt.
- `message-storage.ts`: bounded native message relation for inline content and ordinal `session_part` rows followed by any inline tail; schema inspection selects the stored representation. Headers account for both stores before JSON materialization. Invalid part ownership, type or call identity is refused. Metadata-only rowid/sequence seeks retain their native tables.
- `claim-fence.ts`: native execution-claim and database-identity checks.
- `service.ts`: database connection and a fresh `ctx.storage` challenge.
- `plugin.ts`: native RPC registration and post-commit notifications.
- `assets-store.ts`, `assets-gallery*.ts`, `assets-conversation.ts`: tool-file
  assets, the [image gallery](#image-gallery) and the [Images conversation](#images-conversation).
  `assets` lists references from blob sizes and omits missing blobs. `assetRead`
  inlines available bytes within its data URI limit. An absent row or one over
  the 16 MiB stored-message limit returns `blocked: missing`. An invalid slot,
  digest mismatch or file that fails embedding returns `blocked: unavailable`.
- `history-ranked-service.ts`: the presence-owned Code Mode `codenomad.session_search` tool and versioned ranked-history RPC; ranking, scope and bounds are specified in [full-history queries](SESSION_HISTORY_QUERIES.md).
- `../codenomad/plugin.ts` / `../desktop-plugin-presence.ts`: register RPC while a CodeNomad backend is present; dispose on final close or lease expiry. The entry also registers backend-requested agents and skills at load (`packages/opencode-plugins/src/opencode/extension-agents.ts`).
  The initial effect awaits registration reconciliation before native activation completes. Each successful presence registration acquires a fresh scope incarnation for the Location's `ctx.location.directory`. Targeted preparation observes that incarnation through a nonce-correlated ACK, a live owned backend lease and the scope's presence record. The wire format, quantitative bounds and cleanup ownership are specified in the compatibility contract; `packages/opencode-plugins/src/opencode/desktop-plugin-readiness.test.ts` exercises that protocol.
  Closing the native plugin scope stops its follower and joins that follower's admitted readiness writes before releasing its observations. Other live followers retain their registrations and writes; backend shutdown removes its own lease while OpenCode continues independently.
  Readiness cleanup uses the creator's file identity. Backends own requests;
  followers own ACKs, scope records and reservations. The Location namespace
  under `presence/readiness/` bounds each admission scan to 256 entries,
  including crash residues. Presence leases and other Locations retain their
  own capacity.

`packages/server-rs/src/sessions/history/native/cleanup/` answers the cleanup
routes (`serve.rs`). The plugin's files above hold the same rules: change both
sides together; the tests' expected values are the plugin's answers and written
rows on `cleanup/fixture.sql`. `cleanup/list.rs` also answers
`session-history/query` with `purpose: "prune"`, plugin installed or not; no
request for that list reaches the plugin. `cleanup/gate.rs` is the server's only write path:
it proves the database with a value written for that write and holds it and the
`claim-fence.ts` checks under `BEGIN IMMEDIATE`. Two servers on one database can
write at once: the one that finds the lock taken or a later value stored proves
again and reruns its request after a short random pause, for up to 10 seconds,
then answers `maintenance_required`; receipts make the rerun safe. No attempt
starts once the caller has left or been told it failed, and nothing that follows
hides what an attempt committed.
A write still in its job after a second under the lock is rolled back. After a
slice that held the lock that long, a batch pauses, tries it once more if time
is why it failed, and refuses the rest after two in a row.
`cleanup/audited_*.sql` are the triggers and derived objects it accepts,
generated from the plugin's `search-index.fixture.ts`. `cleanup/prune.rs` removes
parts with `json_remove`, so kept parts keep their stored spelling, and writes
the plugin's receipts. `cleanup/trim.rs` walks the history before the lock and
uses that walk only while `PRAGMA data_version` says nothing was committed
since; its write has 4 s under the lock, under the 5 s OpenCode's writes wait. Removing 5,145
messages held it 0.09 to 0.42 s on a calm disk and 0.15 to 0.63 s on a busy one.
A write lists the blob files it frees in `kv` (`codenomad/freed-blob/`) inside
its transaction. After the commit it deletes every listed file that no
`blob_v2` row names; one that stays is listed until a later write.

After a commit, `packages/server-rs/src/sessions/pruned.rs` sends one
`rpc.codenomad.session-pruning.pruned` event per request to this server's event
pipeline, and writes it to the OpenCode space `codenomad.session-pruning` (one
key, `pruned`), without waiting. Each server subscribes its `/api/event` stream
to that space from its current cursor and relays what another server wrote; it
ignores its own.
`packages/opencode-plugins/scripts/build-codenomad-plugin.mjs` builds the unified
bundle into `dist/plugins/codenomad/plugin.mjs` within the plugin workspace.
`packages/server-rs/src/extensions/` provisions `codenomad.ts`, owns
backend leases and obtains per-Location readiness proofs. See
[OpenCode compatibility](OPENCODE_COMPATIBILITY.md).

History brokers authorize the exact native directory before preparing it, cap
that preparation at five seconds inside the route budget, and revalidate
connection, placement, deletion and cancellation before RPC dispatch and
publication (`packages/server-rs/src/sessions/history/`). Cleanup routes
authorize the directory the same way, require the session to be in the project
OpenCode gives that directory, and revalidate before reading or writing
(`packages/server-rs/src/sessions/pruning.rs`).
The fixed brokers capture the published workspace record, native root Location,
connection object and monotone deletion/display fences before preparation. Session
descriptors supply session-scoped directories; history pages authorize their selected
inventory directory, and ranked history prepares each queried directory on every
continuation. Session and directory ownership are revalidated after preparation
and before publishing history data. Ranked pages require a post-RPC check of
the queried directory. A valid non-ranked response such as `restart_required`
or `blocked` skips that
directory check and is returned after rechecking root ownership and the
captured connection and deletion fences
(`packages/server-rs/src/sessions/history_search.rs`,
`packages/server-rs/src/sessions/history_search/ranked.rs`).
The navigation outline retains its `outlineLayout` to `outline` adaptation
exclusively for `rpc.method_not_found`.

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
The server compares that revision with the reconstructed native read form (as `message-storage.ts` and `media-blob.ts` build it),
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
Single-message, prefix and batch pruning call the broker's `is_ordinary_session` check
before dispatch. It screens session ID, carrier metadata, model provider and
title. The broker supports preview and history reads for technical carrier
sessions (`packages/server-rs/src/sessions/pruning.rs`).

Confirmed prunes trigger native history reads; see
[batch cleanup semantics](SESSION_HISTORY_QUERIES.md#cleanup-semantics).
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

Fixed methods recompute every answer from one owned session's stored transcript
within a read transaction, through `withHistoryDatabase` and `ownedSession`.
They read stored tool payloads and blob metadata before the staged revert
message's `seq`. `navigation-scope.ts` resolves the boundary ID to its sequence;
a missing boundary row leaves the full sequence visible.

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
  Media refs list from blob sizes only, as `assets` does.
- `imageRead({ sessionID, target })` is `assetRead`'s byte read behind a membership
  check in the same bounded read. A valid tool file outside the gallery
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
`input.path`, excluding home-relative paths. `assets-gallery-proof.ts`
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
add their key, tool state and outcome (`assets-gallery-contract.ts`).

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
The result is a lexical Location-relative path for composer prefill. The RPC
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
  [proven database](SESSION_HISTORY_NAVIGATION.md#native-history-reads), with
  the plugin's predicate: the location's directory and project, no workspace,
  root, unarchived, newest by `time_created DESC, id DESC`, over at most 20,000
  roots: `found`, `absent` only after a complete scan, else `unknown`. Any doubt
  about the database also answers `unknown`, and then no mode creates.
- `open` creates only when the lookup is `absent`; `new` creates once the
  database has been read. One lock in the server serializes both, from the
  lookup until the creation is answered and confirmed, even when the caller is
  gone. The project and the OpenCode connection are checked again right before
  the creation.
  Two servers sharing one OpenCode can each create one, and the lookup then
  picks the newest.
- Creation is `POST /api/session` with the title `Design`, the location and the
  marker. When the Supervised preference supplies a rule block, it is sent with
  it and confirmed with `permission_mode::confirm_root`.

The plugin's `imagesConversation` RPC uses the same marker and pick.

## Version and loading notes

`history` and `pruneBatch` extend this plugin; see
[full-history queries](SESSION_HISTORY_QUERIES.md).

- The Rust history broker posts to fixed native RPC paths. The plugin build bundles
  application dependencies and lets OpenCode supply Effect and the native plugin
  SDK (`packages/opencode-plugins/scripts/native-plugin-build.mjs`).
- SQLite unit tests use Node's `node:sqlite`; the native test also exercises that
  driver **inside the official compiled runtime**.
- The module has a packable manifest with `index.ts` and `./rpc` entrypoints.
  Local configuration must target the **directory**, never `plugin.ts`.
- An automatically provisioned entry in the global OpenCode `plugins` directory is
  discovered for all projects. Its small lifecycle module stays loaded; its
  RPCs exist only while CodeNomad is present.

## Coordination and validation coverage

Locking and claim checks: [the audited boundary](SESSION_PRUNING_SAFETY.md).

The native fixture covers real preview/prune RPC, active-generation refusal, both
prompt/transaction orderings, retry receipts, two event subscribers, next primary
request payload, fork isolation, pre-compaction deletion without summary changes,
server restart, and a tool file result read through navigation, assets and pruning
in whichever form the runtime stores it (with `experimental.media_blob`, a blob ref
whose ref and blob the prune releases), the Images conversation (one creation for
concurrent opens from two clients, a newer marked child, deletion, another location,
restart) and gallery membership on that stored tool file. Unit tests cover rollback
and client projection/read races; the gallery tests replay proof mutations on
Images transcripts with and without media blobs
(`assets-gallery-fixture.json`).
`scripts/test-design-companion-native.mjs` uses scripted chat and image
providers to exercise gallery lineage and reference reads through the shipped
plugin.

## Checks

Run from the repository root with the npm workspace dependencies installed.
The native fixture consumes the built pruning bundle and an isolated CLI.
On Windows and macOS, build `codenomad-fixture-job` or set
`CODENOMAD_FIXTURE_JOB_EXE` to its absolute path before running the native
check (see [native fixture setup](NATIVE_FIXTURES.md#rust-server-fixtures)).

```powershell
bun test ./packages/opencode-plugins/src/opencode/session-pruning/
cargo +1.99.1 test --manifest-path packages/server-rs/Cargo.toml -- sessions::pruning cleanup::
bun run --cwd packages/opencode-plugins build
bun scripts/run-session-pruning-native.mjs C:/isolated-install/opencode2.exe
```

The separate native test creates its own DB/config/home and supplies a local
provider. The [fixture launcher](NATIVE_FIXTURES.md) starts `serve --port 0`
and owns its shutdown. The test retains its synthetic fixture/logs for inspection.
The optional second script argument, immediately after the CLI path, selects
an independently installed plugin package by absolute directory.
The pruning driver awaits the exact `codenomad` active catalogue
entry in each captured Location, with that client's location options and a 60-second
abort deadline, before its first useful RPC and after daemon restart. The shared
`scripts/native-pruning-ready.mjs` keeps missing/failed activation diagnostics and
the driver's bounded polling checks. Presence withdrawal/reopening has its own
explicit lifecycle assertions in the bundled run.

## Agent conventions

- Keep pruning explicit and capability-checked. The server and the plugin write
  only inside a transaction under a verified storage identity and native
  execution claim fence. Keep generic RPC access closed and native fixtures
  isolated from shared services and user databases.
