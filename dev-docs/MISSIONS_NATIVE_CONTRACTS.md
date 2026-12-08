# Missions native contract boundaries

## Invocation graph availability

The [bundled entry point](../packages/opencode-plugins/src/opencode/missions/managed-owner-plugin.ts)
keeps the typed Mission RPC registered and forwards business calls through the
active plugin registration. [Backend presence](../packages/opencode-plugins/src/opencode/missions/desktop-plugin.ts)
can install those handlers before any Mission exists. The entry point captures
the current Effect graph for forwarded business RPCs, tools and session hooks.
Business journal, document and human-decision checks use
`nativeInvocation.check` within that invocation. Background journal reads use
the activation's qualified range reader when available.

The human-answer `binding`, `reply` and `verify` RPCs and `documentCapabilities`
acquire services directly in their receiving Effect graph. These handlers are
independent of the presence-owned business registration. Resolve private
services by their consumed shape in the graph; never manufacture a service or
use an unrelated root graph. Calendar steps reach a fresh receiving
invocation via the service's own authenticated registration. Keep its discovery
and process identity inside the trusted adapter; never accept endpoints or
registration paths from model input. Human lifecycle and marked Form replies
have their own authenticated admission.

[`native-invocation.ts`](../packages/opencode-plugins/src/opencode/missions/native-invocation.ts)
gives each `nativeInvocation.check` a 10-second budget and joins tracked Effect
runtimes and their finalizers before graph release. A non-interruptible finalizer must finish
before release. A raw Promise inside `use(run)` can outlive cancellation;
the cancelled runner refuses subsequent graph access. Keep reads interruptible
and cleanup finite.

Rust's HTTP Create checks `documentCapabilities` before dispatch, as do
Rust-handled agent preparation and calendar Save when preparing a Mission.
`mission.inspect({ start })` enters plugin creation directly, and the calendar
runner calls the native `create` RPC directly. Optional native selectors enter
persisted inputs only when supplied; an omitted `expectedCoordinatorLocation` uses the normalized
project Location. First Play persists its exact validated admission in the
same document CAS as admission time and launch count. That proof can reconstruct
a missing journal acknowledgement even after native messages have been pruned.
Public first-Play metadata exposes IDs, times and an optional frozen-input
digest; the full acknowledgement remains internal.
Document desired state and journal state both gate new work. Journal-only maps
retain their immediate controls and journal representation. See
[`mission-document-one-time.ts`](../packages/opencode-plugins/src/missions/mission-document-one-time.ts).

## Private service inventory

Paths in the table are relative to `packages/opencode-plugins/src/opencode/missions/`.

| Service or projection | Reader and contract |
| --- | --- |
| `@opencode/storage/Database`, SQLite `kv` | `native-mission-document-storage.ts` accesses the current graph's SQL client and immediate transactions; CAS checks exact project key, bytes and revision and reads back the result. Preserve the transaction Context for synchronous source guards. Native keys encode the plugin ID as padded UTF-16 hex. |
| SQLite journal ranges and stamps | `native-journal-range.ts`, `native-journal-head.ts`: ordered bounded row batches, a derived head and triggers qualified against the actual schema, and exact-byte fallback. Display records are derived; journal events remain the durable authority. |
| `@opencode/Session`, `@opencode/Location` | `native-service-adapter.ts` validates structural Location, lazy Effects and public native result codecs. For a pinned mutation, `Effect.suspend` checks session ID, parent, project, Location, execution profile and metadata synchronously immediately before returning the native mutation Effect. Native inbox reads fail above 1,024 entries. Followed source reads use bounded `messages` and point `message` calls, checking anchor and exact bytes. |
| Form and question proof | `native-human-answer.ts` validates local tool parts, exact Form and field identity, and confirmed marks using the invocation's Form and Database. `native-message-data.ts` uses the native assistant projection shared with pruning: ordinal `session_part` rows and the inline tail, or inline data when there are no part rows. |
| Followed conversation fence | `native-mission-document-access.ts` retains source leases to publication and readback. `native-source-fence.ts` pins native SQL placement and message projections and checks them synchronously in the target transaction. |
| `@opencode/Automation` and native Goal RPC | `native-coordinator-goal.ts` qualifies the automation it owns, uses native Goal state for lifecycle reconciliation and uses the project watchdog for restart recovery. Calendar creation/control uses the Rust server's native HTTP Automation client; the in-service calendar runner uses its own authenticated registration for Mission RPC calls. |

## Event source readers

[`calendar-run.ts`](../packages/opencode-plugins/src/missions/calendar-run.ts)
selects one reader per calendar event and checks each proof's lifetime with
`current()` after the reads finish. Slot replay matches its current launch by
Automation ID and run number. If native creation succeeded before the slot was
saved, a retry that reaches creation again uses the same occurrence-derived
request ID and can recover the existing Mission if the request matches.
Before event reads, an active launch with no recorded outcome returns
`waiting`. A superseded occurrence can therefore return `waiting` for
the newer launch even if its own Mission still exists. The first observation
establishes a baseline. Event reads compare exact source keys with their
checkpoints; a changed source can launch a Mission.

- [`mission-local-sources.ts`](../packages/opencode-plugins/src/missions/mission-local-sources.ts)
  pins the physical directory. Branch events verify Git checkout identity
  (worktree top-level matching the root, Git common directory and worktree Git
  directory) and use a full local ref, commit OIDs and ancestry. File events
  read explicit relative paths under the pinned physical directory and compare
  absence or SHA-256 of bytes, at most 128 paths, 1 MiB per file and
  16 MiB per snapshot. Unsafe paths and unreadable or concurrently changed data
  leave coverage unknown. The local reader compares two snapshots during
  observation. The calendar run calls only the I/O-free `current()` guard
  after observation. The [document fixture](../scripts/fixtures/mission-event-readers-plugin.ts)
  passes `revalidate()` into the write for a fresh reread. The initial reads
  and revalidation share one ten-second deadline; cancellation or expiry
  rejects the caller even while I/O is pending. External writers can still
  race the final reread. Local Git commands are killed on abort, cap output at
  1 MiB and disable lazy fetch, optional locks and prompts. Filesystem reads
  release an opened handle when the operation finally returns, even if its
  caller already timed out.
- [`mission-repository-source.ts`](../packages/opencode-plugins/src/missions/mission-repository-source.ts)
  pins the detected forge repository and account for remote ref changes and
  pull-request/issue activity. It uses bounded pages and restartable checkpoints
  keyed by source. Reopening must prove the same repository and account.
- [`mission-github-source.ts`](../packages/opencode-plugins/src/missions/mission-github-source.ts)
  uses a fixed `github.com` CLI transport with a 4 MiB output cap per invocation,
  up to four 50-item pages and a shared 15-second deadline. Server time and
  timestamp-tie IDs establish a baseline. Account,
  repository and optional author selectors remain pinned. Checkpoints store
  credential-free observation data. Notifications use `all=true` and
  preserve read status. Dependabot pagination uses a bounded opaque `after`
  token with the original endpoint and filters reconstructed by the reader.

One-time first Play uses
[`native-scheduled-passage-sources.ts`](../packages/opencode-plugins/src/opencode/missions/native-scheduled-passage-sources.ts)
to freeze followed conversations. An owned, cycle-bounded ancestry read excludes
the Mission's own coordinator family and sessions with the `ses_cn_schedule_`
prefix or `codenomad.schedule-carrier` marker. Stable prefixes are bounded at
32 messages per source and 256 KiB per native message. When first Play includes
followed conversations, its objective, source references and followed text share
a [16,384 UTF-16 code unit budget](../packages/opencode-plugins/src/missions/recurrence-read-budget.ts).
Before reading any followed messages, the reader reserves worst-case space
for each source's references. It rejects first Play if the objective and
reservations leave too little room, even within the
[64-ID preparation limit](MISSIONS.md#mission-profile-selection-and-creation-recovery).
Admission also blocks if the combined input cannot fit. The reader stops at a
streaming or changed message and point-reads the anchor and each accepted
message; restart notices and technical
inputs supply no launch prose. A full 32-message prefix of technical records
blocks first Play, as do changed placement and reverted or changed anchors.
The publication fence
rechecks pinned message and placement projections in the document transaction.

The separate [event-reader fixture](../scripts/test-mission-event-readers-native.mjs)
exercises the document reader adapters, including Mission completion/success
and conversation event proofs, in an isolated daemon:

```text
node --import tsx scripts/test-mission-event-readers-native.mjs <absolute-isolated-cli> <absolute-fresh-approved-scratch-child>
```

Pass a scratch path that does not exist, under `logic/` or `fix-logic/` within
`%LOCALAPPDATA%/codenomad-agent-scratch/issue-926/impl`. The adapter checks use
durable admission and later terminal input correlation, live family quiescence
and source revalidation. The document adapter retains a cursor when the same
source is removed and re-added. Successful settlement consumes the frozen
checkpoint; failed settlement retains the prior checkpoint. The
[calendar criteria](MISSIONS_RECURRING.md#launch-criteria) define the product's
supported launch sources.

The fixture's [`native-mission-condition-reader.ts`](../packages/opencode-plugins/src/opencode/missions/native-mission-condition-reader.ts)
checks a bounded graph of up to 64 Mission dependencies before evaluating the
source. It rejects cycles, tombstones and documents pending deletion. For
scheduled success, it checks the checkpoint against the durable success count
and last successful passage ID. The document retains up to 30 passage receipts;
the reader refuses coverage if unseen successes exceed the retained successful
receipts. Each unseen success needs its receipt and completed journal. One-time
completion uses the original native admission. Active families can defer
consumption; missing coverage blocks.

For a journal-only completion source, the reader takes placement from the
recorded coordinator. It verifies the exact native root against that placement,
the project and an allowed directory. The checkpoint's placement digest binds
the source Mission, project identity, directory and workspace ID.

For this reader, cross-Location family reads
[borrow the selected source's Location](../packages/opencode-plugins/src/opencode/missions/native-source-observation.ts)
for the receiving RPC's lifetime using the private
`@opencode/example/LocationServiceMap.contextEffect(ref)` contract. The reader
matches directory, workspace ID, project ID and canonical project identity.
It finds the entry by directory and workspace ID in an open `rcMap.state`
and checks that the same entry stays loaded. An unavailable source graph
service, mismatched placement, or missing or replaced entry blocks the proof.
`Session` and `Database` stay in the receiving graph.

[`native-passage-observation.ts`](../packages/opencode-plugins/src/opencode/missions/native-passage-observation.ts)
qualifies `Session.active`, family ancestry and native requests alongside
`session_v2`, `session_inbox`, `session_message`, `event_sequence`, and durable
`job.background/` records in `kv`. For an input-correlated terminal proof the
latest durable message must be an `idle` with a sequence after the exact input
and any inherited baseline. The failure count covers only the interval ending
at that idle, starting after the inherited baseline when present or the input
otherwise.
An inherited descendant with no expected passage input can qualify through an
unchanged proof: the saved latest message ID and sequence and the exact durable
`event_sequence` watermark must match. This still requires family quiescence.

The publication fence pins the exact input and terminal message projections,
including ID, sequence, type, data and absent rows. It rereads and compares their
digests before publication, catching rewrites that preserve IDs and sequences.

The family inventory has a 4,096-session ceiling. A child read probes one
entry beyond that ceiling to detect overflow. Separately, the live read fails
when `Session.active` exceeds 4,096 entries or any Form, permission or Shell
inventory exceeds 1,024 entries. The
[durable background job read](../packages/opencode-plugins/src/opencode/missions/native-source-fence.ts)
also makes coverage unavailable if it finds more than 1,024 records or any
malformed recovery record.
Sessionless Forms and permission requests, and running Shells without a
correlated owner, block a quiescence finding.
An unresolved restart claim or a completed child's undelivered background
result keeps settlement uncertain.
