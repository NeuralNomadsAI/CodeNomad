# CodeNomad Missions / Session Mesh

Missions coordinate OpenCode sessions through a durable project map of tasks,
dependencies, decisions and results. The bundled plugin owns the map and native
execution contracts. The Rust backend admits project-scoped reads and effects;
Rune presents the map, controls and readers. See [native contracts](MISSIONS_NATIVE_CONTRACTS.md),
[launch criteria and documents](MISSIONS_RECURRING.md) and [service autonomy](MISSIONS_AUTONOMY.md).

## Activation

Rune's [right-panel customization](../packages/rune-app/src/shell/right_panel_customize.rs)
couples enabling the Missions tab to Global plugin activation. Disabling it asks
for confirmation; sweeping across checkboxes skips it. The standalone or desktop
backend provisions the content-addressed plugin through
[`extensions/provision.rs`](../packages/server-rs/src/extensions/provision.rs).
Build it with `npm run build:missions --workspace @codenomad/opencode-plugins`.

## Backend routing

[`missions/mod.rs`](../packages/server-rs/src/missions/mod.rs) owns the authenticated
HTTP routes under `/api/workspaces/{id}/missions`. Agent tools use the
authenticated loopback bridge; [`run.rs`](../packages/server-rs/src/missions/run.rs)
admits fixed commands and [`bridge.rs`](../packages/server-rs/src/missions/bridge.rs)
resolves the caller's native session, project and exact Location. Native effects
use a fresh authoritative map and recheck connection, ownership and physical
checkout under the worktree-deletion fence. The bridge validates the full native
project snapshot within a 64 MiB response limit; its inbound body limit is 512 KiB.

The plugin's [`sendMissionInput`](../packages/opencode-plugins/src/opencode/automation-plugin.ts)
discovers ownership per send. A unique owner uses the Rust bridge for assignment
and report inputs, root creation and lifecycle effects. The bridge applies the
current profile environment before input and refreshes the optional named memory
instruction where supported. Environment sync fails closed, including for a WSL
session when the backend cannot supply its base environment. Native queues use
the session's environment and model at execution time.

When no backend claims ownership and none remains indeterminate, the plugin
can use its own session API for assignments, report notifications, Start and
managed-root creation. Multiple claims also use the native path for effects
on existing sessions; managed-root creation refuses that ambiguity. Native
effects use the session's environment and permissions. Strict preference
and preparation discovery requires definitive owner or non-owner evidence.
Preparation, project settings, recovery, task-session observation, interruption
and managed-session cleanup need an owning backend. See the
[activation and routing implementation](../packages/opencode-plugins/src/opencode/missions/desktop-plugin.ts).

## Mission profile selection and creation recovery

- `mission.inspect({ start })` attaches the calling root as coordinator of a
  prepared Mission. `mission.prepare` creates a separate one-time Mission with
  a new coordinator. Both accept objective, optional single-line title (1–60
  characters), verbatim notes, playbook, profiles, task mode and the one-time
  `coordinatorGoal` choice. `missionID` selects an
  existing Mission and is exclusive with `start`. For repeating or event-driven
  criteria, `mission.prepare` returns `use-mission-program` before creation;
  save those with [`mission.program`](#mission-calendar-tool).
- Rune's [creation form](../packages/rune-app/src/missions/one_time_view/) accepts
  saved configurations, requested profiles, delegation and launch criteria.
  One-time creation may freeze followed conversation IDs; first Play captures
  their bounded stable prefixes. A moved or unreadable source blocks admission.
- One-time Missions default to explicit Play. For Rune one-time creation and
  `mission.prepare`, automatic first Play requires the user's choice and a fresh
  creation acknowledgement. `mission.prepare` requires positive backend
  preparation and native document capabilities and reports `prepared`,
  `activated`, `refused` or `uncertain`. A recovered creation observes the
  original outcome. For a new Rune calendar, **Start automatically** saves the
  programming enabled when checked or paused when unchecked; the enabled calendar
  launches according to its criteria.
- On an uncertain creation, keep the original request, backend, project and
  Location. Rune checks `GET /api/workspaces/{id}/missions/creation/{request}`;
  the backend reconciles the native creation receipt under the original hold.
  For `mission.prepare` reuse the original tool `requestID` and inputs, including
  followed conversations and automatic-start choice. The plugin binds it to the
  author and any originating Mission. It retains up to 128 uncertain preference
  reservations per project for 24 hours; an existing creation or tombstone still
  governs replay after expiry. `inspect.start` uses its native invocation identity
  and the original creation metadata.

Owners: Rune [`one_time/`](../packages/rune-app/src/missions/one_time/), server
[`creation_admission.rs`](../packages/server-rs/src/missions/creation_admission.rs)
and [`prepare.rs`](../packages/server-rs/src/missions/prepare.rs), plugin
[`preparation-identity.ts`](../packages/opencode-plugins/src/missions/preparation-identity.ts),
[`creation-intent.ts`](../packages/opencode-plugins/src/missions/creation-intent.ts)
and [`mission-document-one-time.ts`](../packages/opencode-plugins/src/missions/mission-document-one-time.ts).

### Profiles and saved settings

[`profile-defaults.ts`](../packages/opencode-plugins/src/missions/profile-defaults.ts)
and Rune
[`settings/missions/`](../packages/rune-app/src/settings/missions/) resolve
omitted profile slots from playbook defaults, then the global scope (global
`specialist` supplies task roles), then OpenCode defaults. Each supplied slot
wins whole: `{}` chooses OpenCode defaults; an agent-only choice uses that
agent's default model. Task mode resolves independently and defaults to `native`.
Compare fills a missing judge model from the known coordinator model. Saved
selection records the requested profiles, task mode and origins (`explicit`,
`preference` or `opencode-default`). Actual execution is established by native
profile/admission evidence.

Supplying the coordinator, each exact role and the task mode skips preference
discovery. With no proven backend `inspect.start` can use explicit settings and
native defaults, recording the unavailable-preferences warning. An ambiguous
owner, failed discovery or invalid preferences prevents inheritance.

[`agent_settings.rs`](../packages/server-rs/src/missions/agent_settings.rs) and
[`settings/`](../packages/server-rs/src/settings/) own conditional profile writes.
`mission.settings` supports:

| Scope | Contract |
| --- | --- |
| `configurations` | Save an entry by stable UUID, replace/rename that entry, delete by ID or reset. Version 1 entries store name, objective, verbatim notes, template and optional profiles/task mode; maximum 20. `inspect.configurations` reads bounded records and a suggested title. Copy the chosen fields explicitly when creating a Mission. |
| `preferences` | `missionProfileDefaults` replaces the scope array; omitted roles and task mode inherit. `missionDeleteSessions` is the profile's managed-session cleanup default (false when absent). |
| `depth` | Read or edit the selected Location's OpenCode config with `snapshot.project.expectation`. The tool accepts 1–10 or `null` for Inherit. |

Profile writes compare the raw field and its presence, including for repair of
invalid data, and preserve sibling fields. Read afresh after conflict or
uncertainty. The library and profile defaults belong to the CodeNomad profile;
depth belongs to the project Location.

Rune's [one-time editor](../packages/rune-app/src/missions/one_time/) edits
objective and notes against the recorded revision, loading their exact bodies
before enabling the edit. The
[configuration saver](../packages/rune-app/src/missions/briefs/)
copies the recorded instructions and selectors into a configuration for a separate run.

### Agent one-time controls

Any owned conversation, including a descendant, can select a project Mission
with `mission.inspect`, `mission.control`, `mission.configure` and `mission.delete`.
[`agent_control.rs`](../packages/server-rs/src/missions/agent_control.rs)
verifies a signed, exact agent command and fresh caller scope before dispatch.
`control` offers Play/Resume, graceful Pause, immediate Interrupt, terminal Stop,
coordinator or report recovery, and a briefing request. `configure` edits objective
and notes. `delete` freezes the managed-session option into the request.

Every write retains its `requestID` and `expectedRevision`. Read an uncertain
request by its original ID, including cleanup after the map disappears. Only
explicit `retry: true` continues a positively read partial lifecycle/cleanup
receipt, retaining the action, revision and options (including graceful Pause).
Stop may supersede a saved partial lifecycle action; that action's receipt then
shows the supersession. Never resend from a passive read.

## Native execution and new-mission policy

The coordinator writes topology via `mission.delegate` and `mission.revise`.
Use stable task keys and put real business dependencies in `blockedBy`. Launch
independent ready work before waiting on another workstream. Preserve resource,
permission and evidence gates and serialize conflicting writes.

- Native tasks declare a contract and return their canonical `assignmentPrompt`
  for an ordinary native subagent call when ready. Helpers return to their
  actual parent, within native permissions and depth. In the bundled plugin,
  the coordinator records the business readout through `mission.report`;
  exact-contract reports by native actors require an optional authorizer outside
  the bundled setup. Business settlement and native termination have separate
  evidence.
- `reuseFromTaskKey` selects context independently of `blockedBy`. Reuse requires
  the exact live native source task with the same parent, an observed exact
  return and fresh idle admission. Debugging resolvers need dependency-connected
  implementer and review evidence; reviewers and validators use fresh actors.
- Independent roots require an explicit `location`, `lifetime`, `existing-root`
  or `playbook` exception with a reason; independent mode requires that
  declaration for every task. A stored task without an execution mode uses
  root admission. Root actors report directly; notifications use native inbox
  admission. Never turn a denied or depth-limited helper call into a root assignment.
- `mission.inspect({ catalog: true })` returns the caller's Location catalog.
  Role and execution profile are independent: native tasks accept `subagent`/`all`,
  root actors accept `primary`/`all`. Use real catalog agent, provider, model and
  optional variant IDs. Existing actors must match the requested selectors;
  a queued item uses the session's current native selection when it runs.

The plugin implements declaration and native evidence in
[`task-declaration.ts`](../packages/opencode-plugins/src/missions/task-declaration.ts),
[`native-call-reconciliation.ts`](../packages/opencode-plugins/src/missions/native-call-reconciliation.ts)
and [`native-report-provenance.ts`](../packages/opencode-plugins/src/missions/native-report-provenance.ts).
The backend's [`task_sessions.rs`](../packages/server-rs/src/missions/task_sessions.rs)
discovers canonical assignment children for display on native tasks launched
directly by the coordinator (`parentTaskKey: null`). In that same scope, the
coordinator can use `mission.interrupt` on a retired task after checking for
live tasks in its families. Retirement preserves admitted work and late results.

OpenCode depth is a native capability. [`subagent_depth/`](../packages/server-rs/src/subagent_depth/)
validates the runtime's integer schema, follows the highest-priority effective
`experimental` object, and compares the original project config before a JSONC
edit. An override adds a marked General nesting allowance where the winning
agent rules can carry it; Inherit removes marked, unchanged allowances and can
repair a redundant empty project block. A retained block without depth selects
the runtime default. The project limit and resolved native agent permissions
remain authoritative.

### Inspection and bounded results

[`inspect-view.ts`](../packages/opencode-plugins/src/missions/inspect-view.ts)
and [`tool-result.ts`](../packages/opencode-plugins/src/missions/tool-result.ts)
bound indented tool output to 100,000 UTF-16 code units. Follow
`taskPage.nextTaskOffset` or `listPage.nextListOffset`; values omitted as
`{ omittedCharacters, read }` are read via the exact `mission.inspect(read)`
and its `next` values. Content cursors pin the SHA-256 digest of UTF-16LE text;
map-scoped reads also pin revision. Join the entire assignment prompt before
passing it to a subagent. Oversized interrupt receipts are held under the
interrupting coordinator's identity and can expire on replacement, budget
eviction or plugin reload.

`inspect({ taskKey })` reads one contract, its prompt, reports and any observed
native conversations or verified decision candidates. `inspect({ project })`
exposes bounded panel reads, local branches, native conversations, coordinator
roots, forge detection and playbook instructions through the owning backend
([`agent_read.rs`](../packages/server-rs/src/missions/agent_read.rs)).

## Human questions and decisions

The [playbooks](../packages/opencode-plugins/src/missions/recipes.ts) direct helpers
to return open decisions to their parents. The coordinator resolves what it can,
starts unrelated ready work, then batches irreducible consent, credentials and
product choices into a native question. In native Wayfinder, the coordinator
either records its own reversible decision with `decidedBy: "coordinator"`,
defers it by retiring the task with `mission.revise` and keeping the question
in the notes, or asks one tagged Form field per task.
A human claim must pass the [Wayfinder human decision mark](MISSIONS_RECURRING.md#wayfinder-human-decision-mark--both-execution-modes).
In independent mode the worker reports its brief and the coordinator records the
outcome and decision maker in the notes.

The recipe boundary permits staging, committing, pushing, PR creation or issue
changes only when the objective or notes explicitly ask for that action. A
specialist also needs its assignment to authorize it. Native permissions apply.

## Included playbooks

- **Custom** uses a general coordinator and specialist assignment.
- **Debugging** requires a structured artifact for each completed role report.
  For plans with explicit task modes, the final evidence connects diagnosis,
  independent Standards and Spec reviews, resolution and fresh validation to
  the latest live implementation through task dependencies. A final report
  before any task can cite the checks and `{ kind: "no-change" }` or
  `{ kind: "verified-completion" }`.
- **Wayfinder Map** maps options, evidence and decisions before execution.
- **Product delivery** instructs the coordinator to classify complexity and
  track, obtain approval for the Spec Change Request where required, review
  readiness before implementation, and check QA, tech-lead evidence and
  documentation impact before reporting completion.
- **Compare two models** uses byte-identical input/criteria briefs and different
  provider/model pairs. Each model run uses its frozen role model and variant.
  Both runs and the judge require fresh conversations. The recipe instructs the
  coordinator to send anonymized outputs to the judge, whose default model is
  the coordinator's. The judge returns a version-1
  [artifact](../packages/opencode-plugins/src/missions/compare-artifact.ts) with
  scores (0–10), evidence and verdict `a`, `b`, `equivalent` or `inconclusive`.
  For every verdict, `runRefs` names completed, unreplaced `model-a` and
  `model-b` tasks in that order, each with a completed, non-late report.

The backend exports exact instructions at `GET /api/missions/playbooks?taskMode=`
from its mode-specific playbook data
([`run.rs`](../packages/server-rs/src/missions/run.rs)); the plugin builds
runtime instructions with [`recipes.ts`](../packages/opencode-plugins/src/missions/recipes.ts)
and uses [`contracts.ts`](../packages/opencode-plugins/src/missions/contracts.ts)
to validate role declarations and enforce Compare and Debugging completion
evidence.

## Durability and recovery

The plugin [`journal.ts`](../packages/opencode-plugins/src/missions/journal.ts)
appends version-1 events under `codenomad-missions/v2`. Deterministic receipt and
native input IDs make exact replays observable. Revision compares under project
exclusion; planned changes can retire or add tasks, rewire dependencies and edit
text in one event. Reports, previous contracts and lineage remain evidence.
One-time completion requires the coordinator's final completed report, completed
live tasks and applicable evidence checks, including Wayfinder's human-answer
verification. Every tracked native call requires an observed invocation end,
including calls on tasks with completed business readouts. Outstanding withdrawn
work needs its actor's terminal report or an observed native end. Terminal Stop
is a lifecycle operation.

An independent actor's saved report and its notification have separate
acknowledgements. [`notification-outbox.ts`](../packages/opencode-plugins/src/missions/notification-outbox.ts)
recovers pending notifications through the same deterministic input ID. Paused
Missions park notifications. A report saved after Stop is late evidence.

The SQLite [journal range and head](../packages/opencode-plugins/src/opencode/missions/native-journal-range.ts)
qualify inside the native graph. Head stamps and bounded cached folds serve
unchanged ranges without transferring event bodies; missing derived data uses
range reconstruction. Compact header and task display records are keyed to the
journal stamp and refer back to exact events for bodies. The activation-owned
[`journal-index.ts`](../packages/opencode-plugins/src/missions/journal-index.ts)
indexes summaries and candidate ranges, refreshing dirty ranges and rebuilding
for outside writes (60-second staleness threshold). Use hints for discovery;
admit writes and native effects from authoritative evidence. The ordinary
journal's durable finish sequence supplies the completion watermark.

### Explicit execution controls

[`run.rs`](../packages/server-rs/src/missions/run.rs) admits public
create/update/delete/control/recover operations. Play/Resume uses native Start.
Graceful Pause records paused state and directs actors and their descendants to
finish the current step. Immediate Pause interrupts the family, retaining
queued inputs; Stop also cancels Mission inputs and withdraws unfinished tasks.
Native resumption uses stored actor selection and exact receipts; it can tell the
coordinator which descendants the preceding Pause interrupted.

[`family.rs`](../packages/server-rs/src/missions/family.rs) walks up to 4,096
family sessions and interrupts deepest first, with bounded rechecks around root
interruption to catch deliveries or new descendants. A full interruption needs
a complete, quiet verification and successful applicable cancellations;
`descendants.complete` carries that evidence. The 32-descendant display reader
is a different bound. Partial controls keep the original receipt and pending
targets for explicit reconciliation.

Targeted recovery (`POST .../{mission}/recover`) nudges the coordinator or asks
one admitted actor for its missing report. It checks project scope, exact
revision, activity, family inboxes, Forms, permissions and Shells with fresh
reads ([`recovery.rs`](../packages/server-rs/src/missions/recovery.rs)). Native
admission acknowledges the nudge. A failed Mission can be reopened through
coordinator recovery, with membership checked again.

Deletion tombstones the map, retaining conversations by default.
[`cleanup.rs`](../packages/server-rs/src/missions/cleanup.rs) uses authoritative
targets; only eligible managed specialist roots with exact ownership/metadata
can be removed. Coordinators, reused/shared/moved roots and roots with children
are preserved. Document compaction and per-root removals have separate receipts.
[`journal-purge.ts`](../packages/opencode-plugins/src/missions/journal-purge.ts)
keeps pending cleanup and the newest 20 settled entries, and records the
original deletion before purging eligible ranges. Damage and shared cleanup
references keep the evidence in place.

### On-demand project briefing

Rune's [briefing controller](../packages/rune-app/src/missions/briefing.rs) first
reads the authoritative admission view and steers one fixed request on the
existing coordinator profile. It tracks admission separately from a published
briefing with the exact request ID. Use Open conversation and the ordinary
composer for other steering.

[`briefing.ts`](../packages/opencode-plugins/src/missions/briefing.ts) binds the
coordinator's narrative to an assessed revision and exact live task sources.
The playbook asks the coordinator to publish after initial planning, each
settlement, when beginning to wait on a human and before the final report.
Use `auto:<revision>` or `auto` for a milestone and the exact request ID for a
human request. If the latest automatic briefing is still the last journal event,
`auto` without `basedOnRevision` resolves to its existing ID: exact content
returns the saved result, and changed content is refused. A new briefing
advances the journal and records narrative only; task results, observed activity
and final outcomes have their own evidence. The snapshot retains the 16 latest
explicit responses.

Report and briefing summaries are short, outcome-first prose in the user's
language. Keep technical identities, commands and checks in the evidence.

## Rune panel reads

[`reads.rs`](../packages/server-rs/src/missions/reads.rs) brokers list, single map,
task and content reads. The admission route reads the full project snapshot and
returns the target's full map when present, its cleanup records and project-level
status fields. Rune uses `POST /api/workspaces/{id}/missions/panel-page` for
bounded directory, map, task and activity demand. The plugin's
[`mission-panel-page.ts`](../packages/opencode-plugins/src/missions/mission-panel-page.ts)
caps selectors at 16 KiB, serialized responses at 64 KiB and each transfer at
50 pieces. `next` pins digest, row and offset; hash and assemble a complete row
before adopting it. A changed cursor requires a fresh read. Directory windows use
hints; header, field and task selections read their named range. An initial
summary window can seed the persisted finish watermark from the durable counter.
`window.order` fences directory or field windows as a collection; the page digest
fences only the selected window. Keep failed middle selectors available for retry.

`activity` and `marks` read bounded persisted actor contexts, then the backend's
[`activity/`](../packages/server-rs/src/missions/activity/) observes live native
activity and requests outside the journal. Activity windows select up to 160
actor roots; mark windows select up to 16 Missions and 10 roots each. A window
can report a positive owned request even with partial coverage. Separately read
windows supply display evidence; whole-family idle and recovery readiness need
their own fresh authority. `task-marks` carries persisted, versioned task facts
without native activity reads.

### Compact maps and task pages

[`mission-panel-header.ts`](../packages/opencode-plugins/src/missions/mission-panel-header.ts)
keeps root identity, body descriptors, collection descriptors, coordinator
and task version metadata. A compact task page covers 50 rows in dependency
order; the map can add up to 20 pins for attention, reports and briefing sources.
Separate windows load ordinary, attention or named tasks. Use `taskPage` for
whole-map totals, and the attention sequence for attention coverage.

Rune's [detail controller](../packages/rune-app/src/missions/detail/) joins
matching header and task revisions before publication, retaining the last
coherent view during a reread. Off-page targets are looked up by identity.
[`task_rows.rs`](../packages/rune-app/src/missions/task_rows.rs) renders up to 60
loaded rows in direct flow and virtualizes larger lists. The task graph draws
declared dependencies. The toolbar follows Mission/task selection; the eye
opens its reader, and a correlated open request can navigate to its exact
asking conversation.

### Body display

[`mission-content.ts`](../packages/opencode-plugins/src/missions/mission-content.ts)
serves exact slices from the named map, task, report or plan-change field.
Continuations pin the first content digest. Use the complete original text
for Copy, and a descriptor-pinned read for editing or saving instructions.
Rune's [reader cache](../packages/rune-app/src/missions/reader/body_cache.rs)
loads to displayed demand, retains last-good content during refresh, and keeps
unused bodies within its 4 MiB/128-entry cache. A changed content response can
restart from offset zero within a bounded retry count. Use authoritative reads
for mutations and native admission.

## Mission calendar tool

A programmed Mission is a native OpenCode Automation or group of Automations
sharing one calendar identity. The Rust [calendar routes](../packages/server-rs/src/missions/calendars.rs)
and `mission.program` use the same Location-scoped save/list/pause/resume/delete
operation. The server validates configuration and manages one carrier
conversation per Location through
[`calendars_native.rs`](../packages/server-rs/src/missions/calendars_native.rs).
Save binds the same calendar ID to its rules and a prepared/current Mission.
Before first launch it may prepare a new map for changed instructions; edits
after first launch preserve the running Mission's inputs. A paused calendar
whose Mission disappeared can prepare another.
`mission.program` uses the caller's directory; `save` requires a concrete agent
and model for the coordinator and every role. `paused: true` starts a new
calendar paused; saving an existing calendar preserves its pause state.
Deleting programming leaves its current Mission available for normal one-time
deletion.

The Automation's fixed Code Mode program calls `codenomad.mission_calendar_run`
from its carrier. The [tool](../packages/opencode-plugins/src/opencode/missions/mission-calendar-tool.ts)
checks the carrier marker and Automation run message ID and reaches its own
OpenCode process through the current authenticated registration. The
[runner](../packages/opencode-plugins/src/missions/calendar-run.ts) saves
current Mission, coordinator, checkpoints and 20 past launch outcomes in the
shared calendar slot. On a new run, an active launch with no recorded outcome
returns `waiting` before event reads, including when paused or awaiting a final
report. If the runner has already recorded a terminal outcome, it reads events
first: no change returns `idle`; with news, a recovered active launch returns
`waiting` after saving the checkpoints. A source-read failure yields `unread`
and preserves the checkpoint.

The runner can finish a saved Start. Eligible first runs start the prepared
Mission. For replacements, the runner tries the configured coordinator, then
the previous launch's coordinator, then a new root. It retires the previous map
with conversations retained and keeps failed deletions for retry on a later
launch. Each Automation exposes its latest answer in `state.last`.

Rune's [calendar controller](../packages/rune-app/src/missions/calendars/)
presents the programming with its current Mission and follows that selection
when the launch changes. While a launch is underway, the
[lifecycle controller](../packages/rune-app/src/missions/lifecycle/programming.rs)
pauses the calendar before pausing the Mission and resumes the Mission before
resuming the calendar. For a prepared or terminal Mission, the
[toolbar](../packages/rune-app/src/missions/view/toolbar.rs) pauses or resumes
the calendar alone; Stop asks for confirmation to delete the programming while
retaining the Mission. See [launch criteria](MISSIONS_RECURRING.md#launch-criteria).

## Safety limits

- One native project per Mission. Coordinator and independent actors require
  owned roots; descendant reports use native ancestry and provenance separately.
  Each actor belongs to at most one active Mission.
- [`journal.ts`](../packages/opencode-plugins/src/missions/journal.ts) caps
  distinct actor IDs and terminal targets at 2,000. The generic scanner caps
  each Mission at 2,000 events and reserves space for Stop and deletion receipts.
  Qualified native range storage bounds reads in batches and applies the actor
  and terminal-target caps independently of history length.
- Dependents stay blocked until their required reports settle. Only a
  coordinator dispatches ready assignments; retirement requires explicit
  dependency rewrites where needed and retains prior contracts and reports.

## Validation

Use private fixtures:

- `cargo test --manifest-path packages/server-rs/Cargo.toml missions::` covers
  the Rust route, bridge, observation and calendar contracts.
- `node --import tsx --test packages/opencode-plugins/src/missions/native-wire-schema.test.ts`
  checks the native RPC wire schemas.
- `node scripts/test-mission-journal-head-native.mjs <absolute-isolated-opencode-cli>`
  exercises the journal head with synthetic rows in a private database.
- After building the plugin, `node --import tsx scripts/test-mission-calendar-run-e2e.mjs <absolute-isolated-opencode-cli>`
  exercises unattended calendar launches, replacement, independent reports,
  branch-event admission and OpenCode restart.

Never point a native fixture at the shared daemon.
