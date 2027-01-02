# Missions engine

`crates/codenomad-missions` is the Rust engine that runs [Missions](MISSIONS.md) from the CodeNomad server. They are recorded in `missions.sqlite`, in the server's data directory, which [takes over](#taking-over-from-the-plugin) those an installed `codenomad.missions` plugin left in OpenCode.

The crate knows neither HTTP nor OpenCode. The server reads sessions and sends messages; the crate records what must survive a crash and decides what is owed next.

## Record

One SQLite file (`src/schema.sql`), one transaction per change.

| Notion | Meaning |
|---|---|
| Plan revision | Every step change opens one. An earlier revision stays readable. |
| Step | Stable key, dependencies and a kind: a task for a subagent, or a sub-Mission. A retired key only comes back in a later fresh pass. |
| Stage and round | The part of the work a step belongs to, and which time around the loop it is. Each round adds its own steps, with their own brief and result; parallel steps share a round. |
| Pass | One execution. Its `cause` names the exact tick, or the attempt of the parent, which launches once. One pass per Mission can be open. |
| Attempt | One execution of one step, with the plan revision it followed. Once final, it never changes. |
| Turn | A message owed to a coordinator, saved before it is sent. |
| Rule | One line of the calendar: its dates, its conditions, its next launch and what the last one did. |

`revision` moves with every visible change of a Mission, whatever table it touches (triggers in `schema.sql`). The application sends the one it read, and a decision taken from an older state is refused.

A launch carries on from what the Mission already did. A launch by its calendar is `fresh`: the steps that earlier launches finished leave the plan, and the coordinator plans the new launch. What they left undone or open stays.

Steps can only wait for steps of the plan, never in a circle: work that loops adds steps for the next round. Several Missions can share a conversation. They take turns there: the one that gave the conversation its last turn keeps it, and its tool calls, until it ends, pauses or only waits for its sub-Missions. The next one starts once the agent is at rest, and takes nothing from how the work of the other ended. Pausing or stopping one never interrupts the work of another.

An attempt keeps three facts apart: its technical state, its business `verdict` and the identity of its external `effect`. When a response is lost, or the pass ends during a delivery, the attempt is `unconfirmed`. It stays open until someone checks it, and no pass of the Mission can start that step, or that effect under another step. An effect that succeeded is refused again until the next pass: a daily report has the same name every day. `failed` and `cancelled` state that the effect did not happen.

A Mission is its own workflow: steps and their dependencies are the nodes and links of a graph that changes while it runs. The coordinator rearranges it; a user can change what a node contains. An attempt keeps the plan revision it followed, so a later change never rewrites what was done.

## The agent's tools

`agent.rs` holds what a coordinator can do, and only for the Mission its own conversation coordinates.

| Tool | Effect |
|---|---|
| `read` | The Mission (including `paused`, the pause reason, while paused) and the state of each step: `waiting`, `ready`, or the state of its latest attempt. Reading the Mission clears pending user step-edit notices. With `step`, all its attempts in this pass. |
| `plan` | Adds steps, changes the given fields of others, retires steps, and records an optional short `reason` on the resulting plan revision (`plan_note`). One transaction: a refused change leaves nothing. |
| `start` | Opens an attempt, once every step it waits for has succeeded, freezes its resolved profile (`attempt_profile`) and assignment text (`attempt_assignment`), and returns them or launches its sub-Mission. Called again while it runs, it returns the same frozen attempt, profile, and assignment, and can name its conversation. On an older attempt without stored snapshots, it returns `assignment_state: "unrecorded"` and `profile_frozen: false` without rebuilding from current Mission state. |
| `report` | Settles the open attempt. A repeated report is refused, so a lost answer never records twice. |
| `finish` | Ends the pass. `completed` requires a final result for every step. |

Side tables (`workflow.rs`, keeping `PRAGMA user_version = 1`): `attempt_assignment` freezes the exact task prompt at the first `start` so later root objective or role changes never rewrite past or running attempts (`document` labels them `delivered`, `prepared`, or `unrecorded` when absent, and computes `upcoming` live); `plan_note` stores the optional short `reason` for a plan revision; `pending_step_edit` records upcoming task steps edited by the user via `Store::edit_step` while a pass is open so the next coordinator turn includes a one-time notice until the turn is saved, the opening is prepared, `read` refreshes the plan, or the pass closes; `mission_mode` persists the `unattended` flag per Mission; `waiting_input_pending` records a live permission or form auto-pause so a manual `PauseReason::User` or `PauseReason::Graceful` overrides it and auto-resume only fires once cleared. Retired steps attempted since the last fresh pass, or left open before it, stay in `document`'s `nodes` with `retired: true` without inflating active task counts.

The user can still talk to a paused agent: it reads, reports, corrects the plan or ends the Mission, but starts no step.

Any conversation of an open project also manages its Missions, because the user asks an agent for them (`engine/manage.rs`): `list`, `create`, `update` and `control` (start, pause, resume, stop, delete). `create` and `update` accept `unattended`; `control` accepts `message` on `start` and `resume` (max 8000 UTF-16 units) to deliver an unblock or rerun instruction with the transition. They call the operations of the application, with the project of the calling conversation; a new Mission starts in its directory, or with `here` in the conversation itself. An agent that pauses, stops or deletes the Mission it works for is not interrupted, so it can answer the user.

`playbook.rs` writes the assignment, and the opening text of a coordinator, from [`playbooks.json`](MISSIONS.md#playbooks). Its own rules name only the tools above.

## Sub-Missions

A step with a playbook instead of a role is a sub-Mission: a Mission of its own, with its coordinator, its plan and its views. `plan` creates it from the title and the brief, with the agents and models of the parent unless the step names others. A Mission the user creates under a parent, or attaches to one, gets a step there too.

`start` opens the attempt of the parent and the pass of the sub-Mission in one transaction. When that pass ends, its outcome and summary settle the attempt in the same transaction. In a fresh pass, the first attempt is fresh as well, all the way down.

The parent gets no turn while a sub-Mission runs and nothing else is left to do. It is continued when one ends, or pauses because its agent was interrupted, failed or stalled. It can give one up by reporting its step `cancelled`, which stops it. A sub-Mission with its own calendar launches by itself: its parent neither starts nor waits for it. Once every other step has a result, the parent gets one more turn, to end the Mission if it is done; then it stays `running` without turns or pause until its plan gets new work.

Pausing, stopping or ending a Mission does the same to the sub-Missions it launched, and resuming it resumes those that paused with it (`parent`), not those with a reason of their own. The conversations to interrupt are marked in that same change (`halt`), and the engine interrupts them at its next check, even after a restart.

## Launching a pass

`guide.rs` writes what holds for the whole pass in the instructions of the conversation (`PUT /api/experimental/session/:id/instructions/entries/missions`): the objective, the playbook and its roles, with the agent and model chosen for each. They survive a compaction. When the user changes the Mission, they are written again and OpenCode tells the agent. They leave the conversation when the pass ends.

The first turn of a pass is its opening, which says what this launch is about. It leaves before any other turn, whatever the state in which earlier work left the conversation.

A Mission without a conversation gets one on its first launch. Its OpenCode ID derives from the pass, so a creation whose answer was lost returns the same conversation. The opening is saved before it is sent, like any turn, and an opening that was not confirmed is sent again under the same ID even if the conversation moved on.

## The calendar

`calendar.rs` in the crate computes dates in the shape the application uses: `cron` with a time zone, `every`, or `at` for a single launch. Launches missed while the server was stopped count once. When clocks go back, a `cron` time that happens twice counts once.

`engine/calendar.rs` looks at the due rules every three seconds, apart from the turns of the agents. `store.tick` consumes a rule and opens the pass in one transaction, and its cause names the rule and its date, so a launch neither repeats nor disappears in a crash. A rule due while the Mission works, is paused or waits for its sub-Missions waits for the end of that pass, then launches once.

`git/signals.rs` reads the conditions of a rule: files, a local or remote branch, the activity of a repository. The first look only sets the starting point. For a forge, the starting point is the forge's own clock; when more happened than four pages show, the Mission launches rather than lose an event. A condition that cannot be read leaves its starting point unchanged for the next look.

Between two launches the Mission is `idle`. Suspending its calendar makes it `paused` without an open pass; resuming skips the dates missed since, except a single launch, which happens late. Once no launch remains, the Mission takes the result of its last pass.

## Continuing an agent

1. Read the latest `idle` message of the conversation, its background jobs, its inbox, its activity, then the latest `idle` message again. Work moves in that direction, so work that escapes one read shows in a later one. A shell command started before the opening of the pass, or marked `persistent`, does not count: a server left running would hold the Mission forever (pause and stop still cancel it). Any other command started since does, as its result continues the agent. Between the end of a job and its result, OpenCode shows neither: the turn can then arrive just before the result, and the agent receives both.
2. `next_move` answers wait, pause or continue. It pauses when the agent was interrupted, and after five turns in a row that neither started nor settled an attempt. After a failed turn it continues 1, 4, 16 then 64 minutes later, and pauses if that fails too; a started or settled attempt starts this count again. For an `unattended` Mission, a live permission or form on its coordinator or open task sessions pauses with `PauseReason::WaitingInput` without interrupting and auto-resumes when cleared (unless overridden by a manual pause); when all remaining work is blocked-only at rest, it also pauses with `WaitingInput` and resumes via `control` with an optional `message`. The pass keeps the reason until `resume`, called by the user or by any conversation of the project through `control`, its own coordinator included. The engine never resumes it by itself except when a live `waiting_input_pending` permission or form clears. If holding background jobs sit quiet for 15 minutes (`STUCK_JOB_WAIT`) after both the latest coordinator stop and the newest holding job start, with none of their conversations active in OpenCode, `next_move` stops waiting and continues the coordinator with a prompt naming those jobs (without cancelling them automatically). If the coordinator still makes no step progress across five such wakes, the normal stall pause (`stalled`) stops the loop.
3. To continue, `prepare_turn` saves the message under an ID derived from the pass and the observed stop. Send it with that ID, then call `confirm_turn`.
4. After a restart, observe again. If the agent is still at the same stop, the saved turn is sent with the same ID, which OpenCode delivers once. If it moved on, the saved turn is obsolete and the new stop decides.
5. Pass the stop that calls for a pause to `pause`. `resume` saves the turn for that stop in the same change, so neither a crash nor a late observation pauses the Mission again.

`GET /api/experimental/session/:id/log` returns no past events because OpenCode does not retain them by default; the `idle` messages are durable.

## In the server

`packages/server-rs/src/missions/engine/` checks each running Mission every three seconds. `observe.rs` makes the reads above; an answer that is missing or has an unknown shape is an error, never an idle agent. Most checks stop after the first read, because the turn owed for the latest stop was already sent.

`link.rs` gives the agent its tools, over the server's tool links (`tool_link.rs`). For the directory of each open project, each directory of them where a conversation worked since the server started, and the current directory of each conversation that coordinates an open pass, paused or not, the server opens a WebSocket to `GET /api/experimental/client-mcp` and answers MCP requests over it, under the name `missions`; OpenCode names the calling conversation in `_meta["ai.opencode/sessionID"]`. The calls of one directory run one at a time, in the order received; 64 wait, and one more is refused. The tools appear for every conversation of the directory; the coordinator's answer only the coordinator. They disappear while the link is down: a turn waits until OpenCode has listed them, and the server links again before anything else after a restart or a move, for an agent in the middle of a turn. A directory whose worktree is being deleted is not linked.

`open.rs` creates the conversation of a coordinator in the Mission's directory, or for a sub-Mission where the conversation of its parent is now, with the coordinator's agent and model, and allows Code Mode and the Mission tools in it. A conversation the plugin created is allowed them at its next opening, next to the rule the plugin had put there; a conversation of the user keeps its own rules (`sessions/permission_mode/missions.rs`).

`direct::delivery::send_guarded` sends the turn to `POST /api/session/:id/synthetic` (`delivery: queue`) behind the same gates as a Direct reply: the conversation's folder exists within the server's authorized root, no cleanup, move or worktree deletion is under way, and its environment and permissions are current. When no window has the project of a Mission open, the server first opens it for itself (`workspaces::open`), so calendars and Missions go on once every window is closed. After a refusal or a lost answer, the saved turn waits 30 seconds, then the conversation is read again.

When the coordinator conversation was deleted, the pass fails and the next launch gets a new conversation.

## Taking over from the plugin

An older CodeNomad installs the `codenomad.missions` plugin in OpenCode. A server without `missions.sqlite` moves its Missions once (`engine/switch.rs`), and creates the file even when there are none. It waits while an older CodeNomad runs, one whose `automation-bridges/` registration does not say `plugins: false` and names a live process with a port that answers, or cannot be read: nothing moves and the plugin stays. It reads only the database [OpenCode has proven it writes](SESSION_HISTORY_QUERIES.md), so that another file never passes for one without Missions.

1. It reads the configuration of their projects and converts the documents once, so that what can fail does before anything is paused. It lists in `missions-live.json` the Missions at work or waiting for their calendar, then asks the plugin to pause them. Changes asked by the application wait until the end, and one server at a time does this for an OpenCode. The plugin's copies stay in OpenCode's database, paused.
2. It removes the plugin's entry from OpenCode, waits until OpenCode has unloaded it in their projects and those of the open windows, and deletes the automations that carried its calendars, with the one of CodeNomad 1.2 and 1.3 that looked after `/goal` Missions every minute.
3. `Store::take_over` reads those copies in one transaction, in a file that takes its name once complete. A Mission without a playbook becomes `custom` and loses the roles `custom` lacks; one with an unknown playbook keeps it and its roles until an edit changes its roles or profile choices. The listed Missions go on, as does one an agent launched meanwhile, and a coordinator learns in its opening that its tools changed. Those the user had paused stay paused, and so do those of a project where the plugin is switched off.

One old document never holds the others. Of two with the same ID, the one outside the `global` project counts. A Mission the plugin does not find, saved under an earlier ID of its project, arrives paused. One that cannot be read stays where it is, and the log names it. It also makes the plugin refuse to pause any Mission of its project, as does a folder that moved: when it still refuses at the third try, the takeover goes on, and the server interrupts those coordinators and their tasks itself once the plugin has left. Only the copies of these stay as they were in OpenCode's database, and one the plugin would not have found goes on with them.

The plugin converted the Missions of CodeNomad 1.x only when OpenCode opened their project. The server takes those it never converted itself, straight from OpenCode's database (`codenomad_missions::Old`, `engine/old.rs`), whether their folder is open, closed or gone. They go on only when no version after 1.x ran here for more than a day and their folder is there; otherwise they arrive paused. The log names each folder that is gone and each Mission that cannot be read, which stays in that database. A record made without them gets them at the next start, paused. `missions-1x.done`, next to the record, says that this was done, so that a Mission removed since does not come back.

The engine has no launch limit, end date or token budget. A Mission that had one arrives paused, with its parts, and its notes tell the user which limits no longer apply. The conditions of a calendar take a new starting point at their first look.

This starts once something connected the server to OpenCode; until then, and until the file has its name, Mission requests answer 503. `opencode.codenomad-missions`, next to OpenCode's database, names the data folder that took the Missions: a CodeNomad server with another data folder on the same OpenCode waits while that one is halfway, then starts with an empty record and `missions.off`, which holds the name of that folder for the 503 answers.

A server that stops halfway starts the steps again. When one fails before the first pause, the plugin goes on with its Missions; after it, they stay paused. Either way, requests answer 503 with the reason and the server tries again every 30 seconds. Once the file exists, a plugin found in OpenCode, which an older CodeNomad installs again when it starts, is removed once no older one runs (`packages/server-rs/src/older_install.rs`).

`serve` and a service of `install/` create the record. Native fixtures and debug builds create none unless they set `CODENOMAD_MISSIONS_ENGINE=server`, so trying one leaves the installed application's Missions where they are.

`scripts/test-missions-switch-native.mjs` (`test:native:missions-switch`) moves plugin Missions while killing the server; with `broken` after the CLI, the plugin refuses every pause. It builds that plugin from the `v2.0.7` tag. `scripts/test-missions-old-native.mjs` (`test:native:missions-old`) moves those of CodeNomad 1.x, in projects open or not.

## For the application

`engine/rpc.rs` answers the routes of the application. `document.rs` in the crate writes the Mission they read.

Project ownership follows the open workspace's canonical directory and its linked Git checkouts (including unpruned or `.codenomad/worktrees/` deleted entries), not the OpenCode project ID alone (`engine/project_scope.rs`). Each request reattaches matching Missions and their descendant trees to the current OpenCode project ID in one SQLite transaction (`Store::reattach_project`) without bumping `revision` or `updated`, so open forms, running passes, and calendars continue undisturbed when project IDs change or roll back. Separate clones sharing the same remote project ID, nested Git repositories, and nested non-Git folders remain isolated, and moved folders are not silently claimed.

Execution profiles keep two separate records: `profiles` holds the applied `{ coordinator, roles }` snapshot used at launch and in coordinator instructions, while `profileChoices` (in `mission_profile_choices`) holds the field-by-field `Inherit` / `Default` (`null`) / explicit choices (`agent`, `model`, `variant`). Server creation (`tools.missions.create` and requests without explicit `profiles` or with `profileChoices`) resolves `Mission -> Scenario -> Global` from `ui.settings.missionProfileDefaults` (`choices.rs`). Missions without a `mission_profile_choices` row keep their applied `profiles` unchanged. `tools.missions.plan` merges new sub-Missions field by field over scenario defaults and the parent's profiles (coordinator, plus roles on the same playbook), and merges edits to existing sub-Missions over their own stored `profiles`; `tools.missions.update` merges partial patches without wiping omitted roles or fields. `tools.missions.start` records each task attempt's resolved profile in `attempt_profile` (including `{}` when empty) and returns that frozen `profile` on repeated `start` calls that attach the subagent's session.

Saving `profileChoices` recalculates `profiles` and checks `expectedResolvedCoordinator` (`409 profiles-stale`) and, for a dedicated exclusive session, `expectedCoordinator` against the live OpenCode session (`409 session-selection-stale`). Coordinator updates are pushed to OpenCode only when the conversation was created for that Mission and is referenced by no other Mission (`coordinatorDedicated`); `engine/sync_profile.rs` queues them in `coordinator_sync`, waits until the session is at rest, re-reads the session, checks `/api/agent` and (when updating the agent or changing the model) `/api/model`, strips any variant missing from the catalog (falling back to OpenCode's default instead of failing with `Variant unavailable`), never sends `null` or empty `agent`/`model`, and clears the row only after both `/agent` and `/model` succeed (so a partial failure retries only the missing POST on the next tick or after a restart). Clearing `coordinator_sync` does not bump `mission.revision` (same background rule as `pass.halt`). `open_conversation` also strips an incompatible variant when creating a new coordinator session. `document` exposes `profileChoices`, `coordinatorDedicated`, and `coordinatorSyncPending` beside `profiles`.

Older Mission and calendar forms can send the applied `profiles` back on a rename. When `profileChoices` and `expectedCoordinator` are absent, [the engine](../packages/server-rs/src/missions/engine/rpc.rs) compares those profiles and the playbook at the requested revision. A match keeps the choices and pending sync; omitted and empty `roles` compare equal. Changed profiles, a changed playbook with profiles, or explicit `profileChoices: null` with profiles still request replacement. A full `profiles` update via `v3` always replaces the snapshot, even on a match.

A pause is recorded before the conversation is interrupted and its background jobs are cancelled, so the engine sends nothing in between. An immediate pause or a stop marks `halt` in that same change when the Mission has a conversation and is at work in it (unless the calling conversation acts on its own Mission), and clears it once the interruption succeeds, so a failed or interrupted request finishes on the next check or after a restart; resuming clears a pending `halt`. A graceful pause only stops the next turns. Resume saves the turn owed for the interruption it caused. Deletion removes the record first; with `deleteManagedSessions`, only conversations created for the Mission are deleted.

Unchecking **Missions** in the application (`PATCH /plugin-controls` for `codenomad.missions`) creates `missions.off` next to the record: nothing is sent or launched, agents lose the tools and requests answer 503. Checking it again removes the file, and every Mission goes on from where it was. When OpenCode's global configuration switches the plugin off at the takeover, the engine starts switched off.

`changes.rs` publishes `rpc.codenomad.missions.changed` to every open window after each request and each check of the engine.

`scripts/test-missions-engine-native.mjs` (`test:native:missions-engine`) exercises the server loop against a private OpenCode daemon while killing and restarting `codenomad-rs`. `scripts/test-missions-calendar-native.mjs` (`test:native:missions-calendar`) does it for calendars: repeated, missed and single launches, and one that waits for a file.
