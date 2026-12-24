# Missions

The CodeNomad server runs Missions: its [engine](MISSIONS_ENGINE.md) takes them over from the plugin described here, which only runs them until then or with `CODENOMAD_MISSIONS_ENGINE=plugin`. Both answer the application with the same shapes.

For the plugin, Missions are recursive, headless orchestration documents managed by the `codenomad.missions` OpenCode plugin (`packages/opencode-plugins/src/missions-v3/`) and exposed through thin workspace-fenced HTTP routes in `packages/server-rs/src/missions/`.

## Data model and storage
- One JSON document per Mission (`MissionDocV3`, version `3`) stored in OpenCode's plugin KV store at `missions-v3/<projectToken>/<missionID>`, where `projectToken` is `sha256(projectID + "\0" + projectCanonical)[..24]`.
- Optimistic concurrency uses monotonic `revision` checks (`expectedRevision`) under a per-project lock. Plugin copies in the same process share lifecycle and tick queues by project and Mission, and interruption reservations by project and session. A native command may await an idle hook or a child report through another copy.
- A Mission holds:
  - hierarchy links: `parentID` (`null` for root Missions) and `rootID`
  - plan graph: `nodes[]` containing `kind: "task"` (subagent tasks with `role`, `brief`, `blockedBy`, `sessionID`, `summary`) and `kind: "mission"` (linked child sub-Missions with `childMissionID`, `sessionID`, `summary`)
  - attached `schedules[]` (`kind: "mission" | "prompt" | "shell"`), cumulative `launches`, bounded `runs[]` (last 30), bounded `reports[]` (last 50), and the continuation driver (`autonomy` or native `goal`).
- `launches` counts admitted passes before history eviction, including manual starts. A skipped tick contributes zero. Both inventory views preserve an explicit zero; when the field is absent, count the retained non-skipped runs. The calendar exposes the total as `last.launches`, up to 20 outcomes as `last.history`, and native invocation counts per rule as `runCount`. A positive total identifies the completed pass (`finishSequence`) for unread tracking.
- First-load migration (`migrate.ts`) converts `codenomad-missions/` records and native calendar rules once per project and records `missions-v3/<projectToken>/_migrated`. It resolves calendars through their latest launch or prepared Mission ID and reads the rules and pause state from OpenCode Automations. It keeps compatible profiles, task retirements, dependencies, structured report artifacts, the latest settled launch and any admitted pass, including one suspended by a pause.
- `_repaired_v2` tracks repair of existing documents from the same project records. `migrate-launches.ts` matches retained receipts to recover launch totals and checks rule identity before restoring missing limits. Restoring calendar state or rules requires an intact conversion. Keep intervening V3 edits and skip ambiguous matches.
- The store key derives from OpenCode's project ID and canonical path. A folder without a Git commit has the ID `global` on OpenCode 2.4 and its own ID on later versions; under a non-`global` ID, `recoverGlobalProjectMissions` brings that folder's `global` Missions (v3 documents when `global` was already migrated, else its v2 records) under the current ID once, never overwriting an existing document, and records `_recovered_global`.
- The panel lists Missions newest first (`createdAt`). The plugin projects summary rows and active calendars before transport, with a revision fingerprint across windows. The `calendars` inventory view retains normalized `summary` text bounded to 241 Unicode code points on `failed` runs (projected into `last.history[].detail` at 240 characters with ellipsis) and omits `summary` on other run statuses, blank values, and all `summaries` rows. `panel-page` responses re-slice rows by cursor under the client's 64 KiB limit. The panel reads its Mission list whole from `v3/summaries`: each answer replaces the rows, and a `409` keeps them and schedules a new read. It reads the open Mission, with every step, from `v3/{mission}/map`, keeping the shown one while it refreshes.
- The panel uses task brief descriptors (UTF-16 length and SHA-256 digest) only when they reduce the transfer and requests the selected brief with `briefKey`. Compatibility controls request a compact acknowledgement. Each RPC fits within the 4 MiB transport budget or fails closed.

## Continuation

The plugin creates managed coordinators with a persistent `autonomy` record. Documents without it, including adopted conversations, use the native Goal path. The lifecycle lock serializes idle decisions, child wakes and user controls. The coordinator finishes a pass with `mission.report`. The idle hook waits for owned background work and children with active work or a registered future launch, otherwise admitting a synthetic continuation. Quiet children synchronize their status only. Five consecutive turns without a new high-water mark in started or completed tasks pause a one-time Mission; on a scheduled pass, stalling, execution errors (including exhausted quota retries and undelivered continuations) and inactivity timeouts fail the pass and return to `idle` while schedules remain enabled (or `failed` once none remain). A user interruption requires explicit resume.

Once an autonomous pause commits, the runtime publishes the transition, attempts to [pause descendants](#why-is-a-descendant-still-running-after-a-blocked-report) and rechecks the parent's wait independently of worker cleanup. Interrupting a worker requires both a complete ownership snapshot and a verified native session. Resume continues the admitted pass.

Ready or running tasks take priority over an autonomous child wait, including tasks added during verification. A progress report returns the current plan in `working` without starting another turn. An idle coordinator uses its normal continuation path.

`tokenBudget` on creation is an optional token allowance for the pass. The context hook associates observed steps with the owning Mission and ancestors. Accounting uses OpenCode step totals; concurrent requests can finish after the threshold. Resuming an exhausted budget grants another allowance. Quota errors use persisted cooldown deadlines (1, 4 and 16 minutes), then pause a one-time Mission or fail a scheduled pass. Qualify against an isolated service with `scripts/test-mission-autonomy-native.mjs`.

### When two children finish

Start with a parent and two running sub-Missions, A and B. In the
[two-child fixture](../packages/opencode-plugins/src/missions-v3/child-wait-matrix.test.ts)
both completion orders produce the same result. To trace the wake, first
check which driver owns the parent.

**Autonomous parent.** At idle,
[`waitForChildren`](../packages/opencode-plugins/src/missions-v3/autonomy.ts)
records `[A, B]` in `autonomy.waiting` and sets `phase` to `children`.
When A reports completion, `checkChildren` finds that A can no longer
advance. It rechecks the parent session and pass, then starts one turn.
The parent returns to `working` and clears `waiting`. If B finishes while
that turn is running, its report updates the plan without another wake.

**Native Goal parent.** On a progress report with `waitForChildren: true`,
[`runtime-crud.ts`](../packages/opencode-plugins/src/missions-v3/runtime-crud.ts)
reserves `goal.childWait` in the report write. If A reports completion
after the pause, [`wakeForChildren`](../packages/opencode-plugins/src/missions-v3/child-wait.ts)
resumes the matching Goal once. The fixture records A in `goal.childResult`
and the prompt count stays constant. Waiting again clears A's result.
B's report can now trigger a second resume. If A had simply stopped while
B could still report, the original wait would have continued.

For either driver, end the turn when the [report receipt](../packages/opencode-plugins/src/missions-v3/tools.ts)
returns `waitingForChildren: true`. Read the updated plan on continuation.
In the [three-level fixture](../packages/opencode-plugins/src/missions-v3/autonomy-child-wait.test.ts),
60 idle callbacks leave the three opening prompts unchanged. The leaf's
report wakes the middle coordinator, whose report then wakes the root.
The same file checks a quiet child: with `autoReport: false`, its completion
releases an autonomous parent while the summary stays private. A native
Goal wait requires a reporting child.

### Why is a descendant still running after a blocked report?

In the [three-level pause fixture](../packages/opencode-plugins/src/missions-v3/inventory-resolve.test.ts),
a parent waits for an autonomous child. The child's coordinator reports
`blocked` while its own child is running. Check each Mission separately:

| Where to look | What the fixture confirms |
|---|---|
| Reporting child | The [report write](../packages/opencode-plugins/src/missions-v3/runtime-crud.ts) records `status: paused` and `autonomy.phase: blocked`. |
| Waiting parent | The link shows `blocked` and `notifiedParent` is true. An autonomous parent starts one turn; a native Goal parent receives one `resume` command. |
| Leaf | A successful interruption leaves the leaf paused. If interruption fails, the leaf stays `running` with the same report and parent notification above. |

If the leaf is running, distinguish an interruption failure from a newer
**Resume**. In the next fixture case, Resume wins just after the pause
commits. Both Missions run and the leaf receives zero interrupts.
[`pauseAutonomousTree`](../packages/opencode-plugins/src/missions-v3/runtime-pause.ts)
rereads the paused Mission and retries a revision conflict only while the
same coordinator, pass, pause state and report still match. Check those
identities before treating an outstanding pause as current.

## Playbooks
- `missions/one_time_view/` shares one form for creation and editing. A Mission detail header carries editable metadata at its revision; the controller reads full objective and notes through the bounded content reader. Changing the parent uses the same cycle-checked store operation as `tools.mission.manage`.
- `missions-v3/playbooks.json` is the single source of the five playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`): sequence, coordinator contract, roles (purpose, instructions, deliverable, and an `objective` override such as the Compare judge's neutral one), plus shared coordinator, sub-mission, bounded-work and safety rules. The human prepares the Mission and validates its final report: the coordinator settles open questions itself and records its choices, with one optional batch of questions before the first task of a one-time root Mission, or later questions only when the objective or notes explicitly request them. When no path remains, it finishes as failed instead of reporting the Mission blocked, which would pause it. `playbooks.ts` renders from it the coordinator brief of each start and `mission` schedule launch (`buildOpeningPrompt`; a `prompt` schedule sends its own text) and each task's assignment, returned by `tools.mission.task` for the coordinator to pass to the task's subagent. The subagent returns its result and the coordinator records it with `tools.mission.report`, so a task subagent going idle changes nothing.
- `packages/server-rs/contracts/mission-playbooks-native.json`, served at `GET /api/missions/playbooks` to the Playbook view, is generated from it with the exact rendered instructions (`bun packages/opencode-plugins/scripts/export-mission-playbooks.ts`; `playbooks.test.ts` fails when it is stale). `GET /api/missions/v3/playbooks` derives its summaries from the same file.
- Every Mission coordinator conversation, sub-Missions included, is a root OpenCode session: a child session would count as a subagent and, at OpenCode's default depth, could not delegate. The tree lives in the documents (`parentID`).

## Agent tools and RPC
- Agent tools (`tools.ts`, registered in Code Mode under namespace `mission` to keep idle context overhead near zero):
  - `tools.mission.manage`: create, update, or control (`start | pause | resume | stop | delete`) a Mission or child sub-Mission (on `create`, defaults `parentID` to caller's Mission, `parentID: null` creates an independent root, and `sessionID` adopts an unowned project root conversation; on `update`, `parentID` attaches, reparents, or detaches (`null`) an existing Mission). Allowed for Mission coordinators and ordinary conversations; refused for assigned task workers and native Mission descendants.
  - `tools.mission.read`: inspect a Mission, its subtree, and computed `MissionTreeRollup` (defaults to the ancestor Mission when called from a native descendant without `missionID`).
  - `tools.mission.task`: create, update, or interrupt a task node; an open task's result carries its rendered `assignment`. Allowed for Mission coordinators only.
   - `tools.mission.report`: record a `progress | blocked | completed | failed` report with `summary`, `evidence`, `next` and an optional structured `artifact` (the role's deliverable). Coordinators and assigned task workers report against the current assignment. A cancelled task retains late evidence and stays cancelled. The parent link tracks the child independently of `autoReport`, which controls upward notification. The latest coordinator report ID protects its parent link across replay and history eviction. `notifiedParent` records successful queuing or a confirmed wake.
   - When only reporting sub-Missions can advance, the coordinator calls `tools.mission.report({outcome:"progress",summary:"…",waitForChildren:true})` and ends its turn on `waitingForChildren:true`. The autonomous driver records the children it is waiting for and rechecks them on link changes. The receipt includes the plan and revision after child verification, even when the check repairs a link and finds no eligible child. An inline repair belongs to the current decision; a deferred repair rechecks the wait after publication. Native Goal waiting requires an active non-shell child with `autoReport`, remaining goal rounds and no ready or running tasks. The plugin pauses its own goal during the tool call and binds the receipt to session, pass, goal and native pause time. If confirmation reads fail, an acknowledged pause must fall inside the command interval. A user interruption revokes the wake.
   - A child report or scheduled pass settlement marks the result in the parent link write. Pausing, stopping, deleting or moving the last eligible child also wakes the same pass, even without another tick. Resume requires exclusive coordinator ownership and supplies the wake, with any result in coordinator context and details in `tools.mission.read`. A queued resume retains the pause receipt and identifies the daemon queue until activation. On restart, a new queue can retry against the exact saved pause. On a refused resume that activated the goal, check native context before sending a missing notice. If the readback fails, retain the command interval and the last verified pause. Child reports and tool completions recheck pending delivery, including receipts created during restart recovery. A final coordinator report accepted during verification cancels the pending resume or repair notice for that pass.
   - An unavailable wake read gets up to two delayed retries against the same goal, wait receipt and child result. Each retry reacquires the lifecycle lock. A verified tick on the same running pass can retry a pending wake with or without a child result.
   - `tools.codenomad.mission_tick` (internal Code Mode tool): invoked by native OpenCode Automations inside the owning Mission session.
  - Context hook (`plugin.ts`): `session.hook("context")` injects bounded `<mission-context>` for coordinators, task workers, and native Mission descendants (with paused notice), and also strips disallowed `mission_*` entries from `event.tools` per role (failing closed on storage/session lookup errors, ancestry depth cap > 32, or plugin abort).
- RPC (`codenomad.missions`, `rpc.ts`): `inventory` (summary or calendar windows), `document` (one Mission), `list` (full documents with rollups), `get` (subtree), `create`, `update`, `control`, `delete`, `playbooks`, plus `changed` event.
- `control` and `delete` check a supplied `expectedRevision` before acting. Deletion reserves the subtree and rechecks the root after pending child transitions settle. A `graceful` pause pauses the goal and leaves current work to finish; immediate pause interrupts it.
- A paused or stopped ancestor blocks admission of running work and calendars, including through draft links. Creation, attachment and launch check the ancestry under the project lock. Resume proceeds parent first.
- The panel sends `deleteSessions: false` to retain coordinators. Its separate `deleteManagedSessions` option permits best-effort cleanup of exclusively managed one-time task conversations after deletion. `managed-sessions.ts` checks the dispatch journal, derived identity, native marker, project, location and current use. Preserve shared conversations and any candidate with incomplete evidence.

## Server routes
`packages/server-rs/src/missions/` validates workspace ownership, physical host identity, and display fences (`v3_rpc.rs`) before proxying:
- `GET /api/missions/v3/playbooks`
- `GET|POST /api/workspaces/{id}/missions/v3`
- `GET /api/workspaces/{id}/missions/v3/summaries`: every Mission of the project in one answer, the newest first, without steps or long texts.
- `GET|PATCH|DELETE /api/workspaces/{id}/missions/v3/{mission}`
- `GET /api/workspaces/{id}/missions/v3/{mission}/map`: one Mission with its plan and the results of its steps, without long texts. `texts` names those that exist, with their length in UTF-16 units. `launch.when` is the schedule as the form edits it, null when the form cannot show it. `control` is the last action while it is what gave this revision.
- `GET /api/workspaces/{id}/missions/v3/{mission}/text?field=`: one whole text, of the Mission, of a `step` (its key) or of a `result` (its ID).
- `POST /api/workspaces/{id}/missions/v3/{mission}/control`

The panel's compatibility routes bind creation and control receipts to the workspace occurrence. A calendar pause sends the captured `missionID` and `expectedRevision` on the first mutation; the resume step sends the revision acknowledged by Start. A `409` with `code: "revision-conflict"` confirms rejection. Recover an uncertain creation by its request ID; a replayed creation POST never triggers another automatic Start.

During a graceful pause, the panel derives the pause and its bounded running step conversations from the Mission's `map`. The panel checks native activity before offering or sending an immediate interruption. A task report can advance the revision and invalidate the exact control receipt while the pause remains in effect. Mission row marks (`mission_row_state`) read the workspace's live coordinator session activity cache (`Permission`, `Form`, and running states) for both selected and unselected rows. The selected row also shows a question from a child conversation that no visible step carries. This keeps worker sessions on the child disclosure badge.

Passive panel invalidation is scoped to relevant events:
- `session.created` and `session.forked` relay a `MissionActivityChanged` notice only when `parentID` is present (targeting the parent session); `session.deleted` targets `sessionID`, `session.moved` remains workspace-wide, and `SubscriberScope::Workspace` skips streaming deltas.
- `PreferencesWatch` coalesces `MissionChanged` notices per `(workspace_id, mission_id)` keeping the highest revision and collapses `MissionActivityChanged` bursts above 128 entries into a single workspace-wide `MissionActivityChanged` notice without triggering a reconnect refresh.
- The open Mission's actors are its coordinator and the conversations of its steps, both from its `map`; live state comes from the session activity cache and native session reads. A row probe reads `map` once, then the native reads of its live steps, and collects the row's known sessions (coordinator, step actors, native links and discovered direct children). A read row is probed again only for live tasks, and only for its known sessions. The reader takes each long text whole from `v3/{mission}/text`. A result is read again only if its creation time or length changes (one kept on its step keeps its ID); a brief or step history when the step's `updatedAt`, result count or length does; a Mission text when the Mission's `updatedAt` or length does, the shown text staying meanwhile. An edit form reads its texts when it opens and saves with `expectedRevision`.
- Targeted `MissionChanged { id, revision }` refreshes only `summaries` (plus `calendars`) and observes `id` without bumping `row_activity_epoch` or re-reading unchanged rows; when the panel is hidden with an open Reader, `MissionChanged` for another Mission schedules nothing. `Panel::session_activity` reports UI changes only while the panel or Reader is visible and a tracked Mission session changes.

Stop keeps the Mission paused until interrupts are confirmed throughout its subtree. `pendingStopSessionIDs` records remaining sessions in storage; an empty list waits for descendants. The inventory, detail header and agent tools expose this state as `stopPending`. Accepted reports during Stop and late reports bound to a task remain evidence only. After Stop, the native Goal driver records late coordinator reports as evidence; the autonomous driver rejects coordinator reports outside a running pass. Resume checks the reserved subtree for incomplete stops before waking any coordinator. Retry Stop with a fresh confirmation at the current revision.

### A calendar write succeeds but the page order expires

When a pause seems to run twice, count HTTP methods before counting requests.
In the [client fixture](../crates/codenomad-client/src/missions/calendars/pagination_tests.rs),
`cal_50` is the 51st calendar. The response to one pause POST contains only
the first 50 rows. The client still needs the second page to display the
paused calendar.

1. [`control_mission_calendar`](../crates/codenomad-client/src/missions/calendars.rs)
   passes the POST response to [`calendar_pages`](../crates/codenomad-client/src/missions/calendars/pages.rs).
   Each continuation is a GET with `offset` set to the previous `window.end`
   and `order` copied from that window.
2. If the continuation returns HTTP 503 with `code: "calendar-unavailable"`,
   the client discards the accumulated rows and starts one new GET without
   `offset` or `order`. Only a continuation can trigger this restart. It
   shares the original budget of 256 responses and 64 MiB, at most 4 MiB
   per response.
3. The next page must advance the offset and preserve the order and total
   within that read. The client publishes the complete inventory. In the
   fixture the restarted read finds `cal_50` paused. The next case saves
   `cal_0` with one PUT. The inventory shrinks to 50 during pagination, so
   the restarted GET can finish with a single response without `window`.

Compare the [direct and saved-server routes](../packages/server-rs/src/previews/backend/limits_tests.rs)
at 50 and 51 rows. At exactly 50 the first response is complete. An extra
request at `offset=50` can itself produce `calendar-unavailable`.

For lifecycle actions, trace `mission_calendar_for` and
`control_mission_calendar_at_revision` separately. Discovery sends the
base64url-encoded Mission ID in `x-codenomad-calendar-mission`. The
[server](../packages/server-rs/src/missions/v2_compat/calendars.rs) rejects
a positive offset with this header. Calendar deletion checks the inventory
revision before removing rules, then the returned revision before stopping
a paused Mission between passes.

## Agent conventions
- Keep all Mission runtime logic headless inside `packages/opencode-plugins/src/missions-v3/` using public `@opencode/plugin/effect` APIs and `effect/Schema` (no `zod`, no desktop presence dependency, no loopback bridge).
- Keep `missions-v3` source files narrowly scoped and run `scripts/test-missions-v3-native.mjs` against an isolated OpenCode daemon when changing plugin RPCs, migration, or lifecycle semantics.
