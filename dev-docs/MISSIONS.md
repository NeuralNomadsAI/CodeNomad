# Missions

Missions are recursive, headless orchestration documents managed by the `codenomad.missions` OpenCode plugin (`packages/opencode-plugins/src/missions-v3/`) and exposed through thin workspace-fenced HTTP routes in `packages/server-rs/src/missions/`.

## Data model and storage
- One JSON document per Mission (`MissionDocV3`, version `3`) stored in OpenCode's plugin KV store at `missions-v3/<projectToken>/<missionID>`, where `projectToken` is `sha256(projectID + "\0" + projectCanonical)[..24]`.
- Optimistic concurrency uses monotonic `revision` checks (`expectedRevision`) under a per-project lock.
- A Mission holds:
  - hierarchy links: `parentID` (`null` for root Missions) and `rootID`
  - plan graph: `nodes[]` containing `kind: "task"` (subagent tasks with `role`, `brief`, `blockedBy`, `sessionID`, `summary`) and `kind: "mission"` (linked child sub-Missions with `childMissionID`, `sessionID`, `summary`)
  - attached `schedules[]` (`kind: "mission" | "prompt" | "shell"`), bounded `runs[]` (last 30), bounded `reports[]` (last 50), and the continuation driver (`autonomy` or native `goal`).

- First-load migration (`migrate.ts`) converts existing `codenomad-missions/` records and native calendar rules into `missions-v3/` once per project and records `missions-v3/<projectToken>/_migrated`. It reads each calendar's rules and pause state from its OpenCode Automations and resolves the Mission through the calendar's latest launch or prepared Mission ID. It keeps profiles, task retirements (`cancelled` nodes), dependency updates, report artifacts (the report's structured `artifact`, read by the Compare view) and an active launch as a running run. Projects converted before it kept these are repaired once from the same v2 records (`_repaired_v2`): missing profiles that fit the current playbook, report artifacts, and the retirement and dependencies of task nodes unchanged since `_migrated`.
- The store key derives from OpenCode's project ID and canonical path. A folder without a Git commit has the ID `global` on OpenCode 2.4 and its own ID on later versions; under a non-`global` ID, `recoverGlobalProjectMissions` brings that folder's `global` Missions (v3 documents when `global` was already migrated, else its v2 records) under the current ID once, never overwriting an existing document, and records `_recovered_global`.
- The panel lists Missions newest first (`createdAt`). The plugin projects summary rows and active calendars before transport, with a revision fingerprint across windows. `panel-page` responses re-slice rows by cursor under the client's 64 KiB limit. The panel automatically continues directory and selected-task windows, retaining displayed rows while refreshing. A changed directory cursor schedules a new pass.

## Continuation

The plugin creates managed coordinators with a persistent `autonomy` record. Documents without it, including adopted conversations, use the native Goal path. The lifecycle lock serializes idle decisions, child wakes and user controls. The coordinator finishes a pass with `mission.report`. The idle hook waits for owned background work and children with active work or a registered future launch, otherwise admitting a synthetic continuation. Quiet children synchronize their status only. Five consecutive turns without a new high-water mark in started or completed tasks pause a one-time Mission; on a scheduled pass, stalling, execution errors (including exhausted quota retries and undelivered continuations) and inactivity timeouts fail the pass and return to `idle` while schedules remain enabled (or `failed` once none remain). A user interruption requires explicit resume.

`tokenBudget` on creation is an optional token allowance for the pass. The context hook associates observed steps with the owning Mission and ancestors. Accounting uses OpenCode step totals; concurrent requests can finish after the threshold. Resuming an exhausted budget grants another allowance. Quota errors use persisted cooldown deadlines (1, 4 and 16 minutes), then pause a one-time Mission or fail a scheduled pass. Qualify against an isolated service with `scripts/test-mission-autonomy-native.mjs`.

## Playbooks
- `missions/one_time_view/` shares one form for creation and editing. A Mission detail header carries editable metadata at its revision; the controller reads full objective and notes through the bounded content reader. Changing the parent uses the same cycle-checked store operation as `tools.mission.manage`.
- `missions-v3/playbooks.json` is the single source of the five playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`): sequence, coordinator contract, roles (purpose, instructions, deliverable, and an `objective` override such as the Compare judge's neutral one), plus shared coordinator, sub-mission, bounded-work and safety rules. `playbooks.ts` renders from it the coordinator brief of each start and `mission` schedule launch (`buildOpeningPrompt`; a `prompt` schedule sends its own text) and each task's assignment, returned by `tools.mission.task` for the coordinator to pass to the task's subagent. The subagent returns its result and the coordinator records it with `tools.mission.report`, so a task subagent going idle changes nothing.
- `packages/server-rs/contracts/mission-playbooks-native.json`, served at `GET /api/missions/playbooks` to the Playbook view, is generated from it with the exact rendered instructions (`bun packages/opencode-plugins/scripts/export-mission-playbooks.ts`; `playbooks.test.ts` fails when it is stale). `GET /api/missions/v3/playbooks` derives its summaries from the same file.
- Every Mission coordinator conversation, sub-Missions included, is a root OpenCode session: a child session would count as a subagent and, at OpenCode's default depth, could not delegate. The tree lives in the documents (`parentID`).

## Agent tools and RPC
- Agent tools (`tools.ts`, registered in Code Mode under namespace `mission` to keep idle context overhead near zero):
  - `tools.mission.manage`: create, update, or control (`start | pause | resume | stop | delete`) a Mission or child sub-Mission (on `create`, defaults `parentID` to caller's Mission, `parentID: null` creates an independent root, and `sessionID` adopts an unowned project root conversation; on `update`, `parentID` attaches, reparents, or detaches (`null`) an existing Mission). Allowed for Mission coordinators and ordinary conversations; refused for assigned task workers and native Mission descendants.
  - `tools.mission.read`: inspect a Mission, its subtree, and computed `MissionTreeRollup` (defaults to the ancestor Mission when called from a native descendant without `missionID`).
  - `tools.mission.task`: create, update, or interrupt a task node; an open task's result carries its rendered `assignment`. Allowed for Mission coordinators only.
  - `tools.mission.report`: record a `progress | blocked | completed | failed` report with `summary`, `evidence`, `next` and an optional structured `artifact` (the role's deliverable); automatically updates the node and posts `[Sub-mission · <title>]` upward to the parent Mission session when `autoReport` is enabled. Allowed for Mission coordinators and assigned task workers only.
  - `tools.codenomad.mission_tick` (internal Code Mode tool): invoked by native OpenCode Automations inside the owning Mission session.
  - Context hook (`plugin.ts`): `session.hook("context")` injects bounded `<mission-context>` for coordinators, task workers, and native Mission descendants (with paused notice), and also strips disallowed `mission_*` entries from `event.tools` per role (failing closed on storage/session lookup errors, ancestry depth cap > 32, or plugin abort).
- RPC (`codenomad.missions`, `rpc.ts`): `inventory` (summary or calendar windows), `document` (one Mission), `list` (full documents with rollups), `get` (subtree), `create`, `update`, `control`, `delete`, `playbooks`, plus `changed` event.

## Server routes
`packages/server-rs/src/missions/` validates workspace ownership, physical host identity, and display fences (`v3_rpc.rs`) before proxying:
- `GET /api/missions/v3/playbooks`
- `GET|POST /api/workspaces/{id}/missions/v3`
- `GET|PATCH|DELETE /api/workspaces/{id}/missions/v3/{mission}`
- `POST /api/workspaces/{id}/missions/v3/{mission}/control`

## Agent conventions
- Keep all Mission runtime logic headless inside `packages/opencode-plugins/src/missions-v3/` using public `@opencode/plugin/effect` APIs and `effect/Schema` (no `zod`, no desktop presence dependency, no loopback bridge).
- Keep `missions-v3` source files narrowly scoped and run `scripts/test-missions-v3-native.mjs` against an isolated OpenCode daemon when changing plugin RPCs, migration, or lifecycle semantics.
