# Missions

The CodeNomad server runs Missions: its [engine](MISSIONS_ENGINE.md) records and drives them, and `packages/server-rs/src/missions/` serves them to the application. Their calendars are described in [schedules](MISSIONS_RECURRING.md).

Never modify OpenCode for Missions autonomy: use and qualify existing native service/plugin mechanisms, and never infer an upstream-extension requirement from the absence of a named scheduling API.

## Playbooks
- `missions/one_time_view/` shares one form for creation and editing. A Mission detail header carries editable metadata at its revision; the controller reads full objective and notes through the bounded content reader. Changing the parent uses the same cycle-checked store operation as the `update` tool of agents.
- `crates/codenomad-missions/playbooks/playbooks.json` is the single source of the five playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`): sequence, coordinator contract, roles (purpose, instructions, deliverable, and an `objective` override such as the Compare judge's neutral one), plus shared rules. `crates/codenomad-missions/src/playbook.rs` writes what a coordinator and its subagents receive from the sequence, contract, roles and the `worker` and `safety` rules, and adds its own tool rules.
- `GET /api/missions/playbooks` gives the Playbook view what the same functions write (`playbook::playbooks`), with placeholders for what belongs to one Mission. `GET /api/missions/v3/playbooks` gives the summaries.
- Every Mission coordinator conversation, sub-Missions included, is a root OpenCode session: a child session would count as a subagent and, at OpenCode's default depth, could not delegate. The tree lives in the documents (`parentID`).

### Which profile does Save apply?

The [form](../packages/rune-app/src/missions/one_time/drafts.rs) resolves **Agent**, **Model** and **Thinking** separately. **Inherit** omits the field from `profileChoices`. The [resolver](../crates/codenomad-client/src/settings/missions/profiles.rs) checks the Mission, then the playbook, then **Global** (**Coordinator** or **Tasks**). In the Mission's **Thinking** picker, **Default** writes `null` and stops that lookup.

**Freeze choices** fills only inherited fields. It copies each resolved value, using `null` for an empty field or an inherited thinking level the cataloged model lacks.

In **Compare two models**, the model lookup for A and B stops at the playbook. Their agent and thinking level can come from **Tasks** (`specialist`). After the playbook, the judge takes its model and thinking level from the coordinator and its agent from **Tasks**. Keep the [engine's resolution](../crates/codenomad-missions/src/choices.rs) in step with the form.

Changing **Global** or playbook defaults leaves the [saved profiles](MISSIONS_ENGINE.md#for-the-application) in place. On edit, [Agents and models](../packages/rune-app/src/missions/one_time_view/profiles.rs) compares those profiles with the draft once the defaults load. For a dedicated coordinator it uses the live conversation selection once available.

An edit that sends `profileChoices` can get either of two coordinator conflicts. The [panel](../packages/rune-app/src/missions/one_time/poll.rs) reloads preferences for `profiles-stale` and the conversation for `session-selection-stale`. It keeps the draft and prepares a fresh request ID for the next Save. In the [conflict test](../packages/rune-app/src/missions/one_time/tests/profiles_inherit.rs), poll the panel after each 409 to start that read.

## Server routes
`packages/server-rs/src/missions/` validates workspace ownership, physical host identity, and display fences (`v3_rpc.rs`) before asking the engine (`engine/rpc.rs`):
- `GET /api/missions/v3/playbooks`
- `GET|POST /api/workspaces/{id}/missions/v3`
- `GET /api/workspaces/{id}/missions/v3/summaries`: every Mission of the project in one answer, the newest first, without steps or long texts. Includes `unattended` and `waitingInput` when true.
- `GET|PATCH|DELETE /api/workspaces/{id}/missions/v3/{mission}`
- `PATCH /api/workspaces/{id}/missions/v3/{mission}/steps/{step}`: edits an upcoming task step (`title`, `brief`, `role`) with optional `expectedRevision`, opening a new plan revision and noting the change for the coordinator's next turn when a pass is open. An unknown step answers `404`; a sub-Mission, or a step attempted since the last fresh pass or left open before it, answers `409`.
- `GET /api/workspaces/{id}/missions/v3/{mission}/map`: one Mission with its plan (including retired steps attempted since the last fresh pass or left open before it, marked `retired: true`, without counting them in `steps`), optional `planNote`, `open` (`openPass` on client `Header`), `unattended` and `waitingInput` when true, per-step/per-result attempt metadata (`attemptID`, `attemptNumber`, `attemptState`, `attemptPlan`, `verdict`, `effect`, `profile`, `profileFrozen`, `assignmentState`), and `texts` lengths in UTF-16 units without long texts. `launch.when` is the schedule as the form edits it, null when the form cannot show it. `control` is the last action while it is what gave this revision.
- `GET /api/workspaces/{id}/missions/v3/{mission}/text?field=`: one whole text, of the Mission, of a `step` (`brief` or `assignment`) or of a `result` (`summary`, `evidence`, `next`, `artifact`, historical `brief`, or frozen `assignment`). Evidence, next steps and artifacts keep their JSON form.
- `POST /api/workspaces/{id}/missions/v3/{mission}/control`: accepts an optional `message` (up to 8000 UTF-16 units) on `start` and `resume` to deliver an unblock or rerun instruction with the transition.

The panel lists Missions newest first. It reads the list whole from `v3/summaries`: each answer replaces the rows. It reads the open Mission, with every step, from `v3/{mission}/map`, keeping the shown one while it refreshes. `panel-page` serves older applications, re-slicing inventory windows of 50 rows by cursor under 64 KiB.

The compatibility routes for older applications and their retirement conditions are listed in [`v2_compat.rs`](../packages/server-rs/src/missions/v2_compat.rs).

The panel's compatibility routes bind creation and control receipts to the workspace occurrence. A calendar pause sends the captured `missionID` and `expectedRevision` on the first mutation; the resume step sends the revision acknowledged by Start. A `409` with `code: "revision-conflict"` confirms rejection. Recover an uncertain creation by its request ID; a replayed creation POST never triggers another automatic Start.

During a graceful pause, the panel derives the pause and its bounded running step conversations from the Mission's `map`. The panel checks native activity before offering or sending an immediate interruption. A task report can advance the revision and invalidate the exact control receipt while the pause remains in effect. Mission row marks (`mission_row_state`) read the workspace's live coordinator session activity cache (`Permission`, `Form`, and running states) for both selected and unselected rows. The selected row also shows a question from a child conversation that no visible step carries. This keeps worker sessions on the child disclosure badge.

Passive panel invalidation is scoped to relevant events:
- `session.created` and `session.forked` relay a `MissionActivityChanged` notice only when `parentID` is present (targeting the parent session); `session.deleted` targets `sessionID`, `session.moved` remains workspace-wide, and `SubscriberScope::Workspace` skips streaming deltas.
- `PreferencesWatch` coalesces `MissionChanged` notices per `(workspace_id, mission_id)` keeping the highest revision and collapses `MissionActivityChanged` bursts above 128 entries into a single workspace-wide `MissionActivityChanged` notice without triggering a reconnect refresh.
- The open Mission's actors are its coordinator and the conversations of its steps, both from its `map`; live state comes from the session activity cache and native session reads. A row probe reads `map` once, then the native reads of its live steps, and collects the row's known sessions (coordinator, step actors, native links and discovered direct children). A read row is probed again only for live tasks, and only for its known sessions. The reader takes each long text whole from `v3/{mission}/text`. A result is read again only if its creation time or length changes (one kept on its step keeps its ID); a brief or step history when the step's `updatedAt`, result count or length does; a Mission text when the Mission's `updatedAt` or length does, the shown text staying meanwhile. An edit form reads its texts when it opens and saves with `expectedRevision`.
- Targeted `MissionChanged { id, revision }` refreshes only `summaries` (plus `calendars`) and observes `id` without bumping `row_activity_epoch` or re-reading unchanged rows; when the panel is hidden with an open Reader, `MissionChanged` for another Mission schedules nothing. `Panel::session_activity` reports UI changes only while the panel or Reader is visible and a tracked Mission session changes.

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
