# Missions native contract boundaries

`packages/opencode-plugins/src/missions-v3/` consumes only public `@opencode/plugin/effect` and `@opencode/schema` contracts from OpenCode:

- **`ctx.storage`** (`get`, `set`, `remove`, `scan`): stores each Mission as a JSON document at `missions-v3/<projectToken>/<missionID>` and reads legacy `codenomad-missions/` keys once during first-load migration (`migrate.ts`). Read-only session and event lookups (`resolveSessionContext`, `findOwnerBySessionID`, `eventCoordinator({ sessionID })`) validate a shared in-process `MissionReadSnapshot` against a single point-read of the sentinel key `missions-v3/<projectToken>/_epoch` (ignored by document scans and migrations). Every Mission document write or deletion invalidates the local snapshot before mutating KV and writes a fresh random nonce to `_epoch` best-effort (falling back to removing `_epoch` if the write fails) after commit, on any multi-document rollback, or on any uncertain KV write/removal failure; cache misses initialize `_epoch` before scanning so concurrent writes across Locations or processes are never shadowed by a stale snapshot, and `storage.get(_epoch)` errors fail closed. Authoritative paths (`create`, `report`, `updateLocked`, `controlTree`, `assertCoordinator`, `withControlSessions`, `take`, `startupInventory`) always read KV directly.
- **`ctx.session`** (`get`, `create`, `prompt`, `command`, `interrupt`, `remove`, `hook("context")`, `hook("experimental.idle")`): inspects parent ancestry and project membership (caching `sessionID -> parentID | null` in a bounded 512-entry LRU per runtime for non-`global` sessions owned by the project, purged on `session.deleted` and `session.moved`, while rechecking every cached ancestor against the current `_epoch` snapshot), creates and manages root Mission sessions, sends opening prompts and upward `[Sub-mission · <title>]` reports with `delivery: "queue"`, arms/pauses/clears `/goal`, injects bounded `<mission-context>` and filters `mission_*` tools per role, and detects idle transitions.
- **`ctx.experimental.automation`** (`list`, `create`, `delete`): reads native calendar rules during migration and registers session-bound ticks returning `codenomad.mission_tick` results as Automation state. OpenCode's `/api/experimental/automation` protocol exposes `create`, `list`, `get`, `pause`, `resume`, `run`, and `delete`; schedule edits replace registrations by creating a generation-fenced Automation and withdrawing obsolete, consumed one-shot, `paused`, or `done` registrations.
- **`ctx.rpc(Goal.Definition)`**: reads `/goal` state and subscribes to `changed` events for live reconciliation.
- **`ctx.rpc.register(CODENOMAD_MISSIONS_V3_RPC, ...)`**: serves `inventory`, `document`, `list`, `get`, `create`, `update`, `control`, `delete`, `playbooks` and emits `changed` events.
- **`ctx.tool.transform`**: registers the `mission` Code Mode namespace (`tools.mission.manage`, `tools.mission.read`, `tools.mission.task`, `tools.mission.report`, enforcing per-role authorization at execution time) and the session-scoped Code Mode tick tool `tools.codenomad.mission_tick`.

## Event source readers
[`events.ts`](../packages/opencode-plugins/src/missions-v3/events.ts) evaluates optional schedule event conditions (`files-changed`, `branch-commits`, `remote-branch-commits`, `repository-activity`, GitHub activity) with bounded file reads (4 MiB cap, symlink/traversal refusal) and authenticated forge transports (`src/forge/`).

## Critical transition diagnostics

Mission documents hold passes, receipts and outcomes. Native OpenCode state confirms external effects. `runtime-hub.ts` shares locks, reservations, observations and receipts across reloaded Locations. Recheck both the document and native state before retrying an uncertain call. Paths below are relative to [`missions-v3`](../packages/opencode-plugins/src/missions-v3/).

- **Opening lost, duplicated, or stuck on unload**: Bind delivery to session, run, message ID, and owner ancestry; fence idle samples by dispatch order. Confirm that message through one live owner; never resend blindly after an uncertain attempt. Owner: `runtime-instruction.ts`. Test: `opening-unload-proof.test.ts`.
- **A cleared Goal reopens or closes the wrong pass**: Distinguish the coordinator pass from shell runs. A Goal-only document can lack `autonomy`. On a direct scheduled-root clear, reconfirm absence and wait for idle or a final report. Owner: `goal-observation.ts`. Test: `clear-idle-reconcile.test.ts`.
- **A manual start resumes a previous Goal**: Each new coordinator pass keeps the previous Goal ID only as an exclusion. Resume keeps the current pass and its Goal. Owner: `goal-observation.ts`. Test: `manual-start-goal-reset.test.ts`.
- **A failed pause affects another branch**: Hold openings until pause settles. Check the live Goal ID and status before trying to resume a Goal paused by this request. A previously paused Goal must stay paused. Owner: `runtime-pause.ts`. Test: `tree-pause.test.ts`.
- **Parent stays waiting or shows a closed child active**: Join calendar checks on the barrier, ignore late progress for links, project open direct children on read, and repair terminal drift at startup without fabricating results. Owner: `store-commit.ts`. Test: `parent-link-coherence.test.ts`.
- **Schedule edit or coordinator move drops a countdown or double-launches**: Verify one-shot deadlines before staging, pin withdrawn rules, roll back refused edits and failed coordinator moves (re-reading storage before cleaning unclaimed sessions or restoring withdrawn rules on the old coordinator), and retain deferred ticks under suspension so release claims one run. Owner: `schedule-sync.ts`, `coordinator-move.ts`. Test: `suspended-tick.test.ts`, `continuity-coordinator-move.test.ts`.
- **Usage double-charged, leaked, or lost on write failure**: Charge steps only in the owning Location, deduplicate event keys, write monotonic absolute totals, and allow post-close charging only for a bound final step matching the reported run. Owner: `budget-attribution.ts`. Test: `budget-attribution.test.ts`.

### Git trigger racing with a manual pass or rule edit

A `branch-commits` rule records baseline `a…` on `refs/heads/main`, then the
branch moves `a… → b…`. While [`readBranchCommits`](../packages/opencode-plugins/src/missions-v3/events.ts)
waits on Git, a manual pass starts or the rule changes. Should the next tick
still fire on `b…`?

Git reads run outside the Mission lifecycle lock in
[`runScheduleTick`](../packages/opencode-plugins/src/missions-v3/runtime-schedule.ts).
When the read returns, `admitTick` rechecks the Mission and rule under the lock.
It commits `checkpoints` with an admitted pass and leaves them untouched on
`"skipped"`.

- **Manual start during the read.** [`startMission`](../packages/opencode-plugins/src/missions-v3/runtime.ts)
  claims the pass first (`status: "running"`). `admitTick` returns `"skipped"`
  and keeps checkpoint `a…`. Once the manual pass finishes, the next tick sees
  `b…` against `a…` and fires. In the opposite order, an admitted shell pass
  keeps running: a concurrent `start` opens no second run, and `pause` holds
  only future ticks.
- **Rule replaced during the read.** [`updateMission`](../packages/opencode-plugins/src/missions-v3/runtime-crud.ts)
  drops old checkpoints when conditions change. Even when edits keep the same
  native Automation, `admitTick` rejects the definition mismatch
  (`schedule-changed`), runs zero commands and leaves `b…` out of the
  replacement's checkpoints. Trigger or registration edits also fail generation
  and cadence checks.
- **Rule edited after admission.** Replacing the rule while a shell pass runs
  leaves that pass intact. On exit, settlement records the shell's status and
  output on the run, returns the Mission to `"idle"`, and leaves the
  replacement rule untouched.
- **Abrupt stop after shell admission.** Because `admitTick` commits `b…` with
  the running shell pass before invoking the command, the next tick after a
  crash or lost write settles the orphaned pass as `"failed"` and sees `b…`
  already consumed (`"waiting"`). Only a later commit `c…` fires again.

See [`events-schedule.test.ts`](../packages/opencode-plugins/src/missions-v3/events-schedule.test.ts).
