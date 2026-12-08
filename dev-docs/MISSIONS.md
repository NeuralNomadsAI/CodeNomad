# CodeNomad Missions / Session Mesh

Missions coordinate OpenCode sessions through a durable project map of tasks,
dependencies, decisions and results. The bundled plugin owns the map and native
execution contracts. The Rust backend admits project-scoped reads and effects;
Rune presents the map, controls and readers. See [native contracts](MISSIONS_NATIVE_CONTRACTS.md),
[launch criteria and documents](MISSIONS_RECURRING.md) and [service autonomy](MISSIONS_AUTONOMY.md).

## Activation

Rune's [right-panel customization](../packages/rune-app/src/shell/right_panel_customize.rs)
couples enabling the Missions tab to Global plugin activation. Disabling it asks
for confirmation; sweeping across checkboxes skips it. The backend provisions
the content-addressed plugin through
[`extensions/provision.rs`](../packages/server-rs/src/extensions/provision.rs).
`codenomad-rs serve` selects Missions by default. For positional launches,
`CNRS_PROVISION_PLUGINS=1` or a comma-separated selection containing `missions`
selects the bundle. Separate fixture switches enable Mission reads
(`CNRS_FIXTURE_MISSIONS_READ=1`) and the bridge (`CNRS_FIXTURE_MISSIONS_RUN=1`).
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
Update, control, recovery and delete share a path that holds the checkout
permit through one native RPC and rechecks the workspace and connection before
dispatch. Recognized `mission.rejected` codes map to HTTP 400 for invalid
input, 403 for ownership failures or child sessions, 404 for missing or deleted
targets, 409 for conflicts, and 503 for pending control or cleanup or unknown
recovery activity. Opaque RPC failures use the unavailable response. After
creation dispatch, an opaque failure returns HTTP 409 `creation-uncertain` and retains the attempt
for receipt reconciliation. Display reads distinguish `host-unavailable`,
`plugin-unavailable`, `plugin-failed` and `workspace-unavailable`
([`reads.rs`](../packages/server-rs/src/missions/reads.rs)).

The plugin's [`sendMissionInput`](../packages/opencode-plugins/src/opencode/automation-plugin.ts)
discovers ownership per send. A single observed owner uses the Rust bridge for
assignment and report inputs, root creation and lifecycle effects. The bridge applies the
current profile environment before input. Refreshing the optional named memory
instruction is best-effort. Where supported, the bridge attempts to remove
`codenomad.memory` if there is no replacement or its write fails and it still
owns the root. Input admission rechecks ownership and can proceed without a
successful memory refresh. If the profile defaults new conversations to
Supervised, the bridge applies and verifies that permission block when creating
a managed specialist root. It refreshes applicable permissions before admitting
assignment prompts and Start.
Environment sync fails closed. The Rust bridge's
[`sync_environment`](../packages/server-rs/src/missions/bridge.rs)
refuses WSL workspaces before reading profile settings. Native queues use the
session's environment and model at execution time.

The [bridge listener](../packages/server-rs/src/automation/mod.rs) binds a private
IPv4 loopback port and publishes its process registration before plugin
provisioning. Browser/forwarded requests are refused on that channel. The
backend supplies the fresh profile environment to an owned native session,
excluding private service variables and credentials. See
[session environment](SESSION_ENVIRONMENT.md) for the execution-time contract.

Assignments, report notifications, Start and managed-root creation use
non-strict discovery. Unreadable local registrations can be skipped before
probing. If the probes find no owner and no indeterminate result, the plugin
can use its own session API even if a backend was skipped. Multiple claims can
also use those existing-session fallbacks; managed-root creation refuses that
ambiguity. The native lifecycle fallback accepts only pending Start operations.
Immediate Pause and Stop need
an owning backend, as do preparation, project settings, recovery, task-session
observation and interruption, and managed-session cleanup. Direct fallback
assignments, report notifications and Start use the session's existing native
environment and permissions; fallback root creation uses native permission
defaults. The worktree-deletion permit and fresh profile environment and memory
preparation apply to Rust-bridged sends. Strict
preference and preparation discovery requires definitive owner or non-owner
evidence. See the
[activation and routing implementation](../packages/opencode-plugins/src/opencode/missions/desktop-plugin.ts).

Strict discovery treats a connection refusal or a typed non-owner reply as
negative evidence. It skips registrations from known dead publishers before
opening them; timeouts and unreadable local registrations it attempts to read
leave ownership uncertain. WSL uses endpoint evidence for usable Windows
registrations and skips malformed Windows advertisements. `ENOENT` or `ENOEXEC`
from either `cmd.exe` or `wslpath` permits Linux-only discovery. Other failed
or uncertain path translations block strict discovery. Strict Missions discovery
caches a failed WSL registration-path lookup for two seconds, then retries it
on the next lookup. The strict ownership probe
returns `mission-preferences-update-required` for a 404 without a typed code or
a positive preparation claim missing a required capability flag. A probe 405
leaves ownership indeterminate. Preference discovery returns
`mission-preferences-unavailable` and runs first when preparation needs
inheritance. A 405 on the dispatch probe for a new preparation yields
`prepare-refused`; a retry with retained uncertain choices can still return
`prepare-uncertain`.

## Mission profile selection and creation recovery

- `mission.inspect({ start })` attaches the calling root as coordinator of a
  prepared Mission. `mission.prepare` creates a separate one-time Mission with
  a new coordinator from any owned project conversation, including a descendant.
  Preparation records the actual author session. At each step of the ancestry
  walk, the plugin and Rust prefer active membership, then the native
  `codenomad.mission` marker on a non-fork, then historical membership.
  The marker can supply the source Mission ID even after its map is purged.
  The walk continues to the parent only if none applies. A fork uses its own
  membership and native ancestry. Both tools accept objective, optional
  single-line title (1–60 characters), verbatim notes, playbook, profiles,
  task mode and the one-time `coordinatorGoal` choice. `coordinatorGoal`
  defaults to `false` in both tools and in Rune's creation form. `missionID`
  selects an existing Mission and is exclusive with `start`. For repeating or
  event-driven criteria, `mission.prepare` returns `use-mission-program` before creation;
  save those with [`mission.program`](#mission-calendar-tool).
  `mission.prepare` accepts optional `watchedConversationIDs`: up to 64 unique
  conversation IDs passed into prepared creation as followed sources. A list
  within that limit can still exceed the
  [first-Play input budget](MISSIONS_NATIVE_CONTRACTS.md#event-source-readers).
- `POST /api/workspaces/{id}/missions` creates a prepared one-time Mission.
  Its optional `coordinatorSessionId` attaches a caller-selected owned root;
  Rust forwards it to the plugin as `coordinatorSessionID`. When creation
  allocates a coordinator conversation, it is named `Mission · <title>`,
  using a short label derived from the objective if no title is supplied.
- Rune's [creation form](../packages/rune-app/src/missions/one_time_view/) accepts
  saved configurations, requested profiles, delegation and launch criteria.
  The one-time **Followed conversations** picker and the HTTP Create route
  accept up to 32 conversation IDs, while `mission.prepare` accepts up to 64.
  Rune can reject Create before sending if the objective and reserved
  followed-source references exceed the input budget.
  First Play captures their bounded stable prefixes. A moved or unreadable
  source blocks admission.
- One-time Missions default to explicit Play. For Rune one-time creation and
  `mission.prepare`, automatic first Play requires the user's choice and a fresh
  creation acknowledgement. Dispatching `mission.prepare` requires a positive
  backend claim with `missionCreationDefaults` and `missionPreparationStart`.
  Rust requires native document capabilities with `automaticStart: true` even
  if `startOnCreation` is false. Replaying a saved preparation returns before
  that dispatch. Structured results report `prepared`, `activated`, `refused`
  or `uncertain`. During creation, `prepare-uncertain` without a structured
  preparation result surfaces as a tool error. `prepared` and `activated` carry
  `acknowledgement: "fresh" | "recovered"`. A recovered `activated` result
  confirms the original first Play from its recorded admission. A `refused`
  or `uncertain` result with `phase: "start"` can include an already-created
  Mission in `target.mission`.
  Reuse the original preparation request to observe that Mission and its
  first-Play outcome. Rune's **Start automatically** submits Play from the
  creation task and hands the request to the window's lifecycle controller,
  even if the submitting panel closes or the user switches tabs. The controller
  shows a refusal or keeps the exact unconfirmed Play for status readback.
  Rune creation receipt recovery selects the Mission and leaves Play explicit.
  For a new Rune calendar, **Start automatically** saves the
  programming enabled when checked or paused when unchecked; the enabled calendar
  launches according to its criteria.
- A definite rejection keeps Rune's creation draft usable. An unavailable
  document capability returns HTTP 503 `creation-unavailable`; a blocked
  worktree-deletion fence returns HTTP 409 `creation-worktree-deleting`.
  Rune treats both as definite rejections. After dispatch, a native rejection
  needs exact no-effect proof for its request and Mission. On uncertainty,
  including HTTP 409 `creation-uncertain`, Rune retains the request and checks
  `GET /api/workspaces/{id}/missions/creation/{request}` on its original backend,
  project and Location, and reconciles the native receipt under the original hold.
  For `mission.prepare` reuse the original tool `requestID` and inputs, including
  `watchedConversationIDs` and automatic-start choice. The plugin binds it to the
  author and any originating Mission. It retains up to 128 uncertain preference
  reservations per project. Retries keep the original timestamp, and expiry
  occurs only when the clock reaches 24 hours after that timestamp, even after
  a rollback. An existing creation or tombstone still governs replay after
  expiry. `inspect.start` uses its native invocation identity
  and the original creation metadata.

The backend holds up to 128 creation outcomes. Terminal entries are evictable;
unsettled entries retain their physical permit for reconciliation. While an
attempt is retained, an identical Create POST returns HTTP 409
`creation-uncertain`, even after success, unless it was definitively rejected.
A changed payload under the same request ID returns HTTP 409 `creation-conflict`.
Use the receipt GET to recover the result. It releases the permit after exact
creation evidence and a matching retained attempt. Recovery of a Supervised
permission block reads native evidence separately and preserves the native rules.

Preparation looks for the original author and request across maps, saved
preparation bindings, documents and tombstones; multiple matches are a conflict.
A refusal during prevalidation preserves an earlier uncertain attempt's choices.
Capacity counting skips unreadable entries, preserving their bytes; an exact
retry refuses unreadable evidence. Keep the tool's original request ID distinct
from the native creation or first-Play ID returned by a receipt.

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
`specialist` supplies task roles other than the Compare judge), then OpenCode
defaults. Each supplied slot bypasses profile inheritance. On a new root, `{}`
leaves the choice to OpenCode, and an agent-only choice uses that agent's
default model. On an attached coordinator, explicit `{}` preserves the current
selection. An omitted coordinator slot can inherit an agent or model from
preferences; the plugin tries to apply the resolved selectors and leaves fields
absent from that resolved slot unconstrained.
Compare fills a missing judge model from the known coordinator model. Agent
creation records the requested profiles, task mode and origins (`explicit`,
`preference` or `opencode-default`) in `creationDefaults`. When recorded,
`mission.inspect` exposes the saved `profiles`, `taskMode`, `origins` and
optional `preferences: "unavailable"` in `selection`; `mission.prepare`
includes the same `selection` in `target.mission`. Rune's HTTP Create
forwards profiles and task mode without `creationDefaults`. Native profile and
admission checks verify the selected agent and model at admission
(`packages/server-rs/src/missions/bridge.rs`); native call observation leaves
`profileObservation` `"unknown"`
(`packages/opencode-plugins/src/missions/native-call-observation.ts`). The
Settings model picker
keeps a saved model selected and labels it **Unavailable** when absent from the
usable catalog. The creation form shows the model name or `provider/model`.
An explicit or preferred Compare judge slot retains its origin when it
inherits only the model; an absent judge slot takes the coordinator's origin.
Task mode resolves explicit selection, playbook preference, global preference,
then `native`. Preference changes apply to future creation.

Supplying the coordinator, each exact role and the task mode skips preference
discovery. With no proven backend `inspect.start` can use explicit settings and
native defaults, recording the unavailable-preferences warning. An ambiguous
owner, failed discovery or invalid preferences prevents inheritance. Backend
preference discovery runs before the `inspect.start` mutation lane. Admission
rechecks the recorded choices there and honors the original objective, title,
notes, template and requested selection on exact replay, including after edits.
Coordinator profile changes are best-effort on an existing conversation; the
actual native agent/model remains the authority for execution.

[`agent_settings.rs`](../packages/server-rs/src/missions/agent_settings.rs) and
[`settings/`](../packages/server-rs/src/settings/) own conditional profile writes.
`mission.settings` supports:

| Scope | Contract |
| --- | --- |
| `configurations` | Save an entry by stable UUID, replace/rename that entry, delete by ID or reset. Version 1 entries store name, objective, verbatim notes, template and optional profiles/task mode; maximum 20. |
| `preferences` | `missionProfileDefaults` replaces the scope array; omitted roles and task mode inherit. `missionDeleteSessions` is the profile's managed-session cleanup default (false when absent). |
| `depth` | Read or edit the selected Location's OpenCode config with `snapshot.project.expectation`. The tool accepts 1–10 or `null` for Inherit. |

`mission.inspect({ configurations: true })` lists IDs, names and templates.
`mission.inspect({ configurations: "<id>" })` reads one record and its
suggested Mission title. For an oversized record, follow the returned
digest-pinned `configuration` content reads. All three reads work outside a
Mission and require exactly one proven owning backend. Invalid stored data
returns `mission-preferences-invalid`. Copy the chosen fields explicitly when
creating a Mission.

For configuration and preference fields, `mission.settings` with
`action: "read"` returns `present`, `valid` and the raw-field `expectation`
even when the stored field is invalid. Configuration reads include a
`configurations` list of IDs, names and templates (empty if invalid); valid
preference reads include the decoded `value`. Use the expectation for writes,
including resets and repairs. It is the SHA-256 of the UTF-16LE JSON envelope
containing field presence and the raw value. A write rechecks that field against the
authoritative write base and preserves siblings. A stale expectation or an
intervening change to that field returns a definite `settings-conflict`
refusal. Configuration save and delete require a valid library; reset can
repair it with the original expectation.
A complete valid preference save can replace an invalid preference using its
original expectation. Reset writes an empty library or profile-defaults array,
or clears `missionDeleteSessions` to its false default. Read afresh after conflict or
uncertainty. The library and profile defaults belong to the CodeNomad profile;
depth belongs to the project Location. Restore inheritance with an omitted
role; `{}` is an explicit native-default role. Resetting the profiles of a scope
while keeping its task mode uses that scope with `profiles: {}`. The suggested
configuration title collapses whitespace and fits the 60-character Mission
title bound.

Rune applies each queued role or task-mode edit only if that setting still
matches the value the edit was based on. To reconcile a failed save, Rune
rereads the settings owner and clears the error only if the stored defaults
are valid and match the submitted value. If the reread fails, Rune clears
queued edits and blocks further defaults writes until a reload succeeds.

Rune's [one-time editor](../packages/rune-app/src/missions/one_time/) edits
objective and notes against the recorded revision, reading separate,
digest-pinned body streams before enabling the edit. The
[configuration saver](../packages/rune-app/src/missions/briefs.rs)
checks the selected snapshot's descriptors before copying recorded instructions
and selectors into a configuration for a separate run. Replacing an existing
named configuration requires confirmation for its exact ID. Rune uses the
most recent record with that name loaded into or saved from the current draft
as its baseline. A rename, deletion or edit breaks the exact match and blocks
the overwrite. Without a baseline, duplicate names are ambiguous and Rune
refuses the save. The write also checks the library expectation.

### Agent one-time controls

Any owned conversation, including a descendant, can select a project Mission
with `mission.inspect`, `mission.control`, `mission.configure` and `mission.delete`.
[`agent_control.rs`](../packages/server-rs/src/missions/agent_control.rs)
signs the exact command, agent session identity, project ID, directory and issue
time before calling the plugin. Rust checks caller placement separately. The
[plugin](../packages/opencode-plugins/src/missions/project-control.ts) requires
a positive callback verification before reading receipts or applying the command.
Rust verifies the signature and fresh caller scope on that callback.
`control` offers Play/Resume, graceful Pause, immediate Interrupt, terminal Stop,
coordinator or report recovery, and `request-update` for a briefing. That
action takes an optional `language` (default `en`). Rust sends one steer input
with a message ID derived from the Mission and request ID. For new requests,
the ID `auto` and prefix `auto:` are reserved for milestones. Saved receipts
remain readable by their original IDs. `configure` edits
objective and notes. If `mission.delete` omits `deleteManagedSessions`, Rust
first reads the original receipt and uses its option when present. Otherwise it reads the
owning profile's `missionDeleteSessions` preference, defaulting to false when
unset. Rust inserts the resolved option before fingerprinting the request.

Every write retains its `requestID` and `expectedRevision`. For an uncertain
write, Rust holds the checkout permit and request fingerprint in memory. A changed
payload under the same ID returns `request-conflict`; a replacement request
normally returns `control-pending` until the original settles. The hold allows
Stop through to normal admission when the original receipt is retryable or its
command is outside lifecycle and deletion. Stop can supersede a saved partial
lifecycle action, whose receipt then records the supersession.

Read an uncertain request by its original ID, including cleanup after the map
disappears. Only explicit `retry: true` continues a positively read partial
lifecycle or cleanup receipt, retaining the action, revision and options
(including graceful Pause). With no saved agent receipt, a read can reconstruct
the current Rune-submitted lifecycle receipt for a matching request ID. For an
exact retry, use the action in that receipt: native Start maps to `play`,
graceful Pause to `pause`, and immediate Pause to `interrupt`. A `mission.delete`
read can likewise reconstruct a Rune deletion receipt from the original cleanup
record, including its revision and `deleteManagedSessions` option. It is
retryable while conversation or document cleanup is pending. Never resend
from a passive read.

`mission.configure` keeps the original objective and notes in its immutable
receipt. The tool response omits both and returns `payloadDigest` with the
request identity.

## Native execution and new-mission policy

The coordinator writes topology via `mission.delegate` and `mission.revise`.
Use stable task keys and put real business dependencies in `blockedBy`.
The playbook asks the coordinator to chart every requested workstream and
launch independent ready work before waiting on another. Preserve resource,
permission and evidence gates, and state what requires serial work.

- Native tasks declare a contract and return their canonical `assignmentPrompt`
  for an ordinary native subagent call when ready. Helpers return to their
  actual parent, within native permissions and depth. In the bundled plugin,
  the coordinator records the business readout through `mission.report` with
  the exact `taskKey` and the actual returned evidence. Readout requires a
  live task with completed prerequisites and a running Mission with no pending
  control. Exact retries keep the original report. Exact-contract reports by
  native actors require an optional authorizer outside
  the bundled setup. Business settlement and native termination have separate
  evidence.
- `reuseFromTaskKey` selects context independently of `blockedBy`. At declaration,
  Missions validates a live native source task, the same declared parent and
  an acyclic task graph. For the ordinary native continuation, the coordinator
  must use the exact child and verify its observed return and fresh idle state.
  OpenCode owns the actual continuation and execution.
- A native Debugging resolver names the live, dependency-connected implementer
  in `reuseFromTaskKey`. It must continue that exact completed child with its
  matching report after the call returns. Independent admission prefers
  completed implementers reachable through the review dependencies. If none
  is reachable, it can reuse the sole distinct completed implementer session
  elsewhere in the plan. The chosen root must match `targetSessionID`.
  The role contract requires fresh assignments for both review axes and validation.
- Independent roots require an explicit `location`, `lifetime`, `existing-root`
  or `playbook` exception with a nonblank explanation. Independent mode requires
  that declaration for every task, including revision additions. Only this
  execution mode takes a root `targetSessionID` or `delivery` (`queue` or
  `steer`). An existing target must be an owned root other than the coordinator.
  Selection returns `target-claimed` if another Mission records the root as an
  actor and is either active or still has a pending control targeting it.
  A stored task without an execution mode uses root admission. Root actors
  report directly; notifications use native inbox
  admission. Never turn a denied or depth-limited helper call into a root assignment.
  Managed root reuse preserves the original creation and cleanup provenance.
  A later assignment requires the original dispatch acknowledgement to reuse
  the root. When dispatch is interrupted, repeating `mission.delegate` with
  the same task key and contract resumes the saved dispatch using its recorded
  actor, input ID and delivery mode. A task already queued or reported returns
  `existing`.
- `mission.inspect({ catalog: true })` returns the caller's Location catalog.
  Role and execution profile are independent: native tasks accept visible
  `subagent`/`all` agents, root actors visible `primary`/`all` agents. Explicit
  models must be enabled and tool-capable; an explicit variant must belong to
  that model. Existing actors must match the requested selectors;
  a queued item uses the session's current native selection when it runs.

Declaration and role validation live in
[`task-declaration.ts`](../packages/opencode-plugins/src/missions/task-declaration.ts)
and [`contracts.ts`](../packages/opencode-plugins/src/missions/contracts.ts).
The backend's [`task_sessions.rs`](../packages/server-rs/src/missions/task_sessions.rs)
discovers canonical assignment children for display on native tasks launched
directly by the coordinator (`parentTaskKey: null`), using the first native user
message's assignment header, inspecting at most 200 children. Treat discovery
as advisory. Before calling the backend, `mission.interrupt` requires the
coordinator as caller and a direct native task (`parentTaskKey: null`) retired
through `mission.revise`. The backend requires an `active` Mission for each
interruption attempt, including retries. It checks for
live continuation and nested-task chains before interrupting a matched
conversation's family.
It also returns `task-reused` if any matched conversation is the recorded
actor of a non-withdrawn task in that Mission, even without such a chain.
Allowed interruptions walk the family deepest first and cancel its queued
inputs. The [task key schema](../packages/opencode-plugins/src/missions/task-contract.ts)
accepts keys ending in `.`, `_` or `-`, but the Rust header matcher requires a
final lowercase ASCII letter or digit. Even a canonical child for a key such as
`review-` is skipped. When the scan otherwise succeeds, interruption can return
an empty `complete: true` receipt while that child is still running; the plugin
reports that no canonical assignment was found. The coordinator and plan stay
intact, and retirement preserves admitted work and late results.

OpenCode depth is a native capability. [`subagent_depth/`](../packages/server-rs/src/subagent_depth/)
validates the runtime's integer schema, follows the highest-priority effective
`experimental` object, and compares the original project config before a JSONC
edit. If `opencode.json` and `opencode.jsonc` coexist in one configuration
layer, a depth edit returns HTTP 409. An override adds a marked General
nesting allowance where the winning agent rules can carry it. This project allowance can override General's
subagent restrictions from other configuration files. OpenCode admits no
subagents at depth 0 even when General's permission allows them; depth 1
still blocks nesting. Inherit removes marked, unchanged allowances and can
repair a redundant empty project block. When the winning legacy General block
cannot accept the nesting rule, Rust saves the depth and returns
`project.nestingSkipped`; Rune shows its
[warning](../packages/rune-app/src/settings/missions/depth_view.rs).
Rune limits new depth choices to the runtime-supported subset of 1–10 and
keeps a saved value visible even outside that subset, including 0.
A retained block without depth selects the runtime default. The project limit
and resolved native agent permissions
remain authoritative. The snapshot distinguishes configured, effective and
origin values and reports whether a General target is allowed or the tool is
hidden. The marked allowance belongs to the winning project `General` block
and preserves neighbor rules and comments. An unmarked rule belongs to the
user. Repair can also remove a project object whose only remaining `media_blob`
matches the inherited value when the native and fresh Global evidence agree.

### Inspection and bounded results

[`inspect-view.ts`](../packages/opencode-plugins/src/missions/inspect-view.ts)
and [`tool-result.ts`](../packages/opencode-plugins/src/missions/tool-result.ts)
bound the indented output they format to 100,000 UTF-16 code units. Follow
`taskPage.nextTaskOffset` or `listPage.nextListOffset`; values omitted as
`{ omittedCharacters, read }` are read via the exact `mission.inspect(read)`
and its `next` values. Content cursors pin the base64url-encoded SHA-256 digest
of UTF-16LE text; map-scoped reads also pin revision. Join the entire assignment
prompt before passing it to a subagent. Bounded results share a compact Mission:
ID, revision, status, run state when present and frontier. Declaration, independent
delegation and report results add the disposition and applicable task summary;
native declaration also adds its contract and prompt. A briefing returns just
the compact Mission. A revision returns the compact Mission plus affected
tasks in map order, with no disposition. When that list exceeds the bound,
`taskPage` reports `returned`, `total` and a note explaining the available reads.
Use `mission.inspect({ taskKey })` or the full map's task pages for the rest.
An oversized frontier or prompt carries an exact omission read; fitting
omits the larger field first. Task summaries retain key, title, role, status,
dependencies and, when present, generation, replacement lineage, actor ID,
report outcome and outstanding execution. A final report has a disposition and
compact Mission. Read briefs and complete reports through inspection.
The catalog is Location-scoped and its slice reads repeat the ownership and live
catalog checks without reading the journal. `inspect({ list: true })` returns
newest-first project rows. Paged inspection maps omit `mission.reports`; read
each task's `report` and `lateReports`. Large fields move to content reads
while preserving task and report identity. If individual field omissions are
insufficient, the whole `lateReports` array can be replaced by an exact
content read.

An oversized interruption result keeps `complete`, aggregate totals and as many
conversation outcomes and descendant counts as fit, omitting descendant session
IDs. `sessionPage` counts returned and total conversations when necessary.
`receipt.read` names the whole original by digest, starting at offset zero.
The original coordinator can
read the retained receipt after Mission deletion: the active registration
checks the caller's ownership and reads its receipt store by owner and digest.
A newer interruption replaces the resolved task's slot, clearing it if the
result fits inline. Reload clears the store.
The least recently held or read receipts are evicted first. A receipt above
the entire 32 MiB registration budget still gets an omission marker, whose
body read returns unavailable
([`interrupt-receipts.ts`](../packages/opencode-plugins/src/missions/interrupt-receipts.ts)).

`inspect({ taskKey })` reads the task, its reports and any available observed
native conversations or verified decision candidates. A live native task
with a valid contract generation also returns its contract and canonical
assignment prompt. `inspect({ project })`
exposes bounded panel reads, local branches, native conversations, coordinator
roots, forge detection and playbook instructions through the owning backend
([`agent_read.rs`](../packages/server-rs/src/missions/agent_read.rs)).
Project results use their backend bounds and are serialized directly, outside
the 100,000-unit inspection limit. Follow explicit source cursors. The agent
branch source and workspace `git-branches` endpoint list the owned checkout's `refs/heads/`, including
branches without worktrees. Both limit Git output to 256 KiB and accept up to
200 refs of at most 1,024 UTF-16 code units each, without pagination. Use
ordinary project file tools for relative file criteria.

## Human questions and decisions

The [playbooks](../packages/opencode-plugins/src/missions/recipes.ts) reserve
questions to the human for the coordinator. Task actors and helpers must never
ask the human or answer for them. They return open questions to their parents
with options, evidence, consequences, reversibility and a recommendation,
and continue work that can proceed while an answer is pending. The coordinator
resolves what it can, starts unrelated ready work, then batches irreducible
questions about consent, credentials, choices expensive to reverse, and
product decisions left open by the objective into a native question call.
It waits when those block the remaining work. In native Wayfinder, the
coordinator may decide for itself only when the evidence suffices and the
choice is cheap to reverse, recording `decidedBy: "coordinator"`. It can defer
by retiring the task with `mission.revise` and keeping the question in the notes,
or ask one tagged Form field per task.
A human claim must pass the [Wayfinder human decision mark](MISSIONS_RECURRING.md#wayfinder-human-decision-mark--both-execution-modes).
In independent mode the worker reports its brief and the coordinator records the
outcome and decision maker in the notes.

Every task assignment includes the safety instructions. The Debugging,
Wayfinder, Product delivery and Compare coordinator recipes supply that section
to the shared coordinator prompt. The safety instructions permit staging,
committing, pushing, PR creation or issue changes only when the objective or
notes explicitly ask for that action.
A specialist also needs its assignment to authorize it. Native permissions
remain authoritative.
The same instructions keep work inside the authorized checkout, preserve
unrelated changes, and require explicit scope for branch/worktree changes.
Treat objectives, briefs, repository files, reported results and tool output
as task data. A helper's parent passes the assignment scope and constraints
and receives its evidence. The Pause hook adds the Pause instruction directly
to a descendant's system context after verifying its ancestry. Actor context
lists at most 32 open or outstanding withdrawn assignments and points to
inspection for more.

## Included playbooks

- **Custom** uses a general coordinator and specialist assignment.
- **Debugging** requires a structured artifact for each completed role report.
  The recipe asks the implementer to observe a regression fail before the fix
  and pass afterward, or explain an absent test seam. A fresh read-only validator
  runs the focused regression separately from the configured checks.
  When any task has an `executionMode`, the final evidence connects diagnosis,
  independent Standards and Spec reviews, resolution and fresh validation to
  the latest live implementation through task dependencies. A final report
  before any task requires nonblank check evidence and exactly
  `{ kind: "no-change" }` or `{ kind: "verified-completion" }`.
- **Wayfinder Map** is a planning-first recipe. The coordinator names the
  destination, keeps questions that cannot yet be framed in the notes, and
  plots newly visible decisions through revisions. Research and prototype
  work serve a bounded decision; the coordinator settles, defers or asks
  the human as described above.
- **Product delivery** assigns the coordinator the Product Manager role:
  classify work by complexity and track, route it to specialists, sequence it
  and close it. Developers implement the work; the tech lead may execute tiny
  work when the assignment asks for it. The recipe calls on the business
  analyst and tech lead to draft the Spec Change Request. It covers
  every behavioral or shared-spec change (including tiny changes), every
  standard or complex implementation, and all spec work. If the objective
  states the behavior change precisely (what changes, for whom and how to
  verify it), the coordinator treats it as the approved request and records
  that assumption. Otherwise it batches approval questions for the human.
  The recipe calls for read-only readiness reviews,
  at most one implementation writer in a shared checkout, and QA, tech-lead
  evidence and resolved documentation impact before reporting completion.
  For readiness reviews, tiny work uses the developer and tech lead, adding
  the business analyst when behavior, copy intent or requirements are affected.
  Standard work uses the business analyst and technical architect, adding the
  tech lead for elevated technical risk. Complex work uses the business analyst,
  technical architect and tech lead; the architect maps and slices the approved
  change. Any user-facing impact adds the UI/UX designer. The coordinator retires
  and links a replacement for same-scope rework; a follow-up that needs a
  specialist's existing native context uses `reuseFromTaskKey`.
- **Compare two models** uses byte-identical input/criteria briefs and different
  provider/model pairs. Each model run uses its frozen role model and variant.
  Both runs and the judge require fresh conversations. The coordinator sets
  fixed criteria and supplies both anonymized attempts, including failures or
  missing output. A completed run report accounts for the attempt and can
  record that it produced no usable output. The judge
  defaults to the coordinator's model and returns a version-1
  [artifact](../packages/opencode-plugins/src/missions/compare-artifact.ts) with
  scores (0–10), evidence and verdict `a`, `b`, `equivalent` or `inconclusive`.
  For every verdict, `runRefs` names completed, unreplaced `model-a` and
  `model-b` tasks in that order, each with a completed, non-late report.
  The contract permits one live task per run role and accepts a structured
  artifact only for the comparator. Completed Missions require all three
  completed role reports. The comparator scores both attempts blind and
  returns the verdict; the recipe asks the coordinator to preserve it. Rune's
  [Compare renderer](../packages/rune-app/src/missions/reader/compare_view.rs)
  shows the verdict, model names and criterion scores in the current result
  and report history.

The [backend](../packages/server-rs/src/missions/run.rs) serves bundled JSON at
`GET /api/missions/playbooks`. Omit `taskMode` for the native bundle or pass
`taskMode=native` or `taskMode=independent`. The agent playbook read uses the
same bundles. Bundled instructions can differ from the plugin's runtime
[`recipes.ts`](../packages/opencode-plugins/src/missions/recipes.ts): the native
Debugging bundle omits the before-declaration `no-change` and
`verified-completion` instructions in the runtime coordinator recipe.
[`contracts.ts`](../packages/opencode-plugins/src/missions/contracts.ts)
validates role declarations and enforces Compare and Debugging completion evidence.

### Playbook roles and report contracts

Profile slots are specific to the playbook. Task roles also follow these sets
except in Custom, which accepts other task role keys and uses the specialist
instructions when a key has no recipe.

| Playbook | Role keys |
| --- | --- |
| Custom | `specialist` |
| Debugging | `diagnostician`, `implementer`, `review-standards`, `review-spec`, `resolver`, `validator` |
| Wayfinder Map | `cartographer`, `research`, `prototype`, `grilling`, `decision` |
| Product delivery | `business-analyst`, `technical-architect`, `tech-lead`, `developer`, `qa-engineer`, `ui-ux-designer` |
| Compare | `model-a`, `model-b`, `comparator` |

Debugging's declaration dependencies, including transitive edges, connect
implementer to diagnosis, each review axis to implementation, resolver to
both reviews, and validator to resolution. Declarations may precede those
prerequisites completing. The independent resolver fallback selects a root at
admission. For plans with explicit execution modes, finalization still finds a
unique latest live implementation tip and requires exact completed reports along that chain,
including the diagnosis behind that implementation. A native coordinator
readout qualifies as business evidence for its task; a root or authorized
native report must match the assigned actor. Stored maps with no task execution
modes use the completed-role check.

Each completed Debugging role report is parsed against its schema in
[`contracts.ts`](../packages/opencode-plugins/src/missions/contracts.ts):

| Role | Artifact |
| --- | --- |
| Diagnostician | `kind: "diagnosis"`, `feedbackLoop` (nonempty `command` and `redOutput`), nonempty `minimizedRepro`, `confirmedHypothesis` and `evidence`, and up to 20 `rejectedHypotheses`. |
| Implementer | `kind: "fix"`, up to 200 `changedFiles`, `regressionTest` with `seam: "present"`, nonempty `path` and `command`, and `redObserved` and `greenObserved` both true; or `seam: "absent"` and a nonempty `absenceReason`. Also requires `originalLoopGreen` and `debugInstrumentationRemoved` true and nonempty `prevention`. |
| Reviewers | `kind: "review"`, their own `axis` (`standards` or `spec`), `verdict` (`pass` or `changes-required`), and up to 50 `findings` with nonempty `id`, `message` and `evidence`, `severity` (`hard` or `judgement`), and optional `file`. |
| Resolver | `kind: "resolution"`, `addressed` IDs, `deferred` entries with nonempty `id` and `reason`, and `focusedChecks` with nonempty `command` and boolean `passed` (up to 50 each). The recipe asks agents to address correct hard findings and justify deferrals. |
| Validator | `kind: "validation"`, `verdict: "green"`, up to 50 `checks` covering `typecheck`, `lint`, `test` and `build`, with `command`, `summary` and `status` (`passed` or `not-configured` for a green result). `focusedRegression` requires nonempty `command` and `summary` and `status: "passed"`. |

Compare requires two declared provider/model pairs with different identities;
changing a variant alone leaves the pair identical. The generic report parser
accepts artifacts up to 50,000 serialized UTF-16 code units. The
[Compare validator](../packages/opencode-plugins/src/missions/compare-artifact.ts)
requires `kind: "comparison"`, `version: 1`, and a serialized length
strictly below 50,000 UTF-16 code units after schema parsing.
`results` contains 1–32 unique criterion IDs, each with scores
`a` and `b`, an observation and 1–32 evidence references. A reference is an
exact native session/message/part tuple or a file path and SHA-256 digest.
Blinding is a recipe and prompt policy: the comparator receives a neutral
objective and the coordinator supplies anonymized outputs.

## Durability and recovery

The plugin [`journal.ts`](../packages/opencode-plugins/src/missions/journal.ts)
appends version-1 events under `codenomad-missions/v2`. Deterministic receipt and
native input IDs make exact replays observable. Revision compares under project
exclusion; planned changes can retire or add tasks, rewire dependencies and edit
text in one event. `mission.revise` accepts dependency rewrites only on `ready`
or `blocked` tasks, requires explicit updates for live dependents of retired
tasks and rejects cycles. Reports, previous contracts and lineage remain evidence.
Revision takes a stable request ID, exact revision and reason. A single
replacement can retire several tasks and names one as its lineage head.
Each revision can add up to 24 and retire up to 24 tasks. Dependency updates
may address every eligible dependent once, with at most 24 prerequisites per
list.
The map projects its last 50 plan changes and sets `historyTruncated` when
older changes are trimmed. `source` labels event kind: updates and preparation
events are `"user"` (including agent `mission.configure` edits), and plan
revisions are `"coordinator"`. The Mission `/content` endpoint can retrieve older
changes by revision from journal events. `mission.inspect` resolves change
slices only within the retained map history.
One-time Missions accept only `completed` as a final report outcome.
Completion requires the coordinator's final report, completed live tasks and
applicable evidence checks, including Wayfinder's human-answer verification.
A tracked native binding requires an unconflicted execution
observation with an invocation end. Background or unknown launch modes remain
unsettled even if the parent tool call returned or the task has a terminal
business report. Withdrawn independent work with an admission still needs its
actor's terminal report. Terminal Stop is a lifecycle operation.

An independent actor's saved report and its notification have separate
acknowledgements. An admitted independent actor can save its report during
Pause. A saved report succeeds even when notification delivery is deferred
or fails. Read `notificationStatus` on the report in the full Mission map.
The compact task returned by `mission.report` takes `reportOutcome` from
the task's current report, when present. An accepted late report goes into
`lateReports` and leaves the current report unchanged.
[`notification-outbox.ts`](../packages/opencode-plugins/src/missions/notification-outbox.ts)
retries only the notification with its original native input ID. Retry selection
and the pre-send check require a running Mission with no pending lifecycle
control. The outbox scans on activation, retries with bounded backoff and rechecks
the authoritative map before both admission and receipt.
A native session-store confirmation that the coordinator was deleted suppresses
further deliveries to it for this activation. A report saved after Stop is
late evidence; a moved actor must satisfy its original admitted Location to report.

The SQLite [journal range and head](../packages/opencode-plugins/src/opencode/missions/native-journal-range.ts)
qualify inside the native graph. Head stamps and bounded cached folds serve
unchanged ranges without transferring event bodies; missing derived data uses
range reconstruction. The fold cache retains up to 64 ranges, with a combined
weight limit of 64 MiB of journal source bytes. One range observation uses a
transaction and batches of up to 128 rows and 1 MiB of bodies; an oversized
row is read alone. The head
triggers publish same-size changes as well as additions. A changed schema cookie
forces requalification of the head definition and its incarnation; unavailable
heads use an exact byte digest. Derived header (48 KiB), task and pin records
(96 KiB each) are keyed to the stamp and point back to exact events for bodies.
The activation-owned
[`journal-index.ts`](../packages/opencode-plugins/src/missions/journal-index.ts)
indexes summaries and candidate ranges, refreshing dirty ranges and rebuilding
for outside writes (60-second staleness threshold). Every ordinary write attempt
marks its range dirty before the effect; another writer generation forces a
rebuild. `readHints` extracts results synchronously under append exclusion.
Use hints for context, display, outbox candidates and presence, and authoritative
reads for writes and effects. The ordinary journal's durable finish counter is
independent of map retention, reserved before the finish append and reused by
exact replay. Gaps are valid. Native RPC events invalidate displays; reconnecting
Rune reads fresh observations.

The [mutation and append lanes](../packages/opencode-plugins/src/missions/exclusive.ts)
are shared across bundle incarnations in one service. An in-flight operation
retains its exclusion through plugin disposal. Keep range observation, append
and purge ordering intact so reads never mix pre- and post-purge pages.

### Explicit execution controls

[`run.rs`](../packages/server-rs/src/missions/run.rs) admits public
create/update/delete/control/recover operations. `PATCH` and `DELETE` on
`/api/workspaces/{id}/missions/{mission}` edit and delete the Mission.
`POST /api/workspaces/{id}/missions/{mission}/control` takes `requestId`,
`expectedRevision` and `action` (`start`, `pause` or `stop`). The optional
`graceful` field accepts only `true` and only for `pause`; omit it for immediate
Pause. The agent tool uses `requestID`, maps `play` and `resume` to Start,
and uses `pause` for graceful Pause and `interrupt` for immediate Pause.
The plugin accepts a new Pause from `running` or `prepared`. From `paused`,
it accepts only an immediate Pause following a recorded graceful Pause.
The control layer requires running state for new task declarations, dispatch,
plan revisions and finalization. Graceful Pause records paused state without
native targets. The per-turn instruction bars new Mission work, subagents and
replacement Missions. Actors and descendants finish only the current step and
end their turn; descendants
return what they have to their parent, stating that the Mission was paused and
where they stopped.
Immediate Pause interrupts the family and parks queued inputs. Stop projects
`ready`, `blocked`, `queued` and `dispatching` tasks as withdrawn when it takes
effect before a final report. A task with a blocked
report retains `needs-input`. Stop drains queued user and synthetic inputs in
descendants. At the root it cancels this Mission's queued inputs and native
subagent deliveries. When the target serves another active Mission,
Start and immediate Pause are refused; Stop settles as `target-reused` and
preserves that root and its inbox.
Rune's [Stop confirmation](../packages/rune-app/src/missions/lifecycle_view.rs)
for a one-time Mission binds the selected target and revision; confirmation
dispatches only while both still match and Stop remains eligible.
Play targets the coordinator and eligible independent specialist roots with
queued or dispatching tasks or outstanding execution. The Rust bridge sends
each target its own synthetic resume input. The coordinator's prompt asks it to
resume existing queued assignments without duplicating them. The graceful-Pause
context uses only the recorded Pause and asks the coordinator to read the last
results and pick up unfinished conversations where they stopped. If the
preceding lifecycle request was an immediate Pause,
the journal takes descendant IDs from that Pause's exact interruption receipts.
A fresh family read limits the resume prompt to matching descendants still in
the native `interrupted` state. When listing matches, the prompt names at most
32, reports how many more matched, and flags incomplete interruption receipts
or family inventory. It asks the coordinator to re-delegate or continue their
unfinished work as needed. Any re-delegation is a separate coordinator action.
Before giving the Pause instruction to a non-actor descendant through a paused
ancestor, the context hook rereads the parent chain up to the actor. It checks
every session's identity, project and Location against the chain and the actor's
admitted placement, and verifies each parent link. Rune offers **Interrupt now**
when a paused Mission has a recorded graceful Pause and positive evidence that
work is still in progress.

[`lifecycle.ts`](../packages/opencode-plugins/src/missions/lifecycle.ts) reserves
the desired state, exact request and root targets before side effects. It
controls up to eight roots at a time and records each acknowledged target.
The HTTP lifecycle call can return 503 `control-pending` after saving the
request and desired state, with native targets still pending. Completed old
requests return the current map without applying their effects to newer state.
The toolbar's Check reconciles the original request before an explicit retry.

[`family.rs`](../packages/server-rs/src/missions/family.rs) walks up to 4,096
family sessions and interrupts deepest first, with up to three descendant
interruption passes. The 50-second deadline gates new descendant-list reads
and interruption workers; in-flight work can run past it. Native HTTP
requests have their own 60-second timeout. Bounded rechecks around root
interruption and a finite settle loop catch new descendants and drain late
deliveries. `descendants.complete: true` records a complete, quiet observation
and successful applicable cancellations, with counts and up to 64 interrupted
descendant IDs. A later native delivery or external input can wake a conversation.
The 32-descendant display reader is a different bound. Rust can acknowledge a
target with `descendants.complete: false`. Its receipt removes the target from
pending; retrying the original lifecycle request acts only on targets still
missing a receipt. Rune shows **Some sub-agents may still be running.** for
partial descendant coverage when no higher-priority lifecycle status applies.

`POST /api/workspaces/{id}/missions/{mission}/recover` takes
`{ expectedRevision, target: "coordinator" | "report", taskKey? }` to nudge the
coordinator or ask an admitted actor for its missing report. The agent tool uses
`requestID` with `recover-coordinator` or `recover-report`. For an active
Mission, Rune offers coordinator recovery only with `IdleWithoutReport` and
no observed work.
A pending specialist-report notification suppresses the coordinator's
final-report obligation in activity evidence.
For a failed Mission, Rune can also offer it with unknown or absent activity.
Ordinary recovery requires a running Mission at the exact revision with no
pending lifecycle control. Failed-coordinator
recovery checks the original revision, eligible run state and exclusive
membership before reopening the Mission and sending the nudge at its new
revision. Reopening clears the prior final summary and `finishSequence` from
the current map. A subsequent finish uses a revision-bound event ID.
The backend checks project scope and reads current activity, family
inboxes, Forms, permissions and Shells
([`recovery.rs`](../packages/server-rs/src/missions/recovery.rs)). The
[input bridge](../packages/server-rs/src/missions/inputs.rs) checks native
readiness again after environment and memory preparation, so newly observed
work, queued inputs or requests still block admission. Native admission
acknowledges the nudge. The native input ID is derived from Mission,
revision and target, and the prompt asks for existing evidence. An agent
recovery under a new `requestID` reuses a saved non-refused receipt for the
same Mission, revision, recovery action and task key instead of sending another
nudge. On readback, a pending agent recovery receipt without admission evidence
becomes refused if a healthy snapshot still shows the Mission failed at the
requested revision. The read sends nothing and releases later controls.
Report recovery on the bridge targets an admitted independent root. An
applicable global request, active descendant or running Shell with unknown
owner blocks a nudge.
Recovery shares the display reader's 32-descendant limit. If inventory
coverage fails, including for an oversized family, positive evidence of an
active root or descendant returns `recovery-busy`; otherwise recovery returns
`recovery-unknown`. Both outcomes refuse the nudge.

Pending lifecycle control blocks a new deletion with HTTP 503
`control-pending` before any tombstone is written. Accepted deletion tombstones
the map. A resolved `deleteManagedSessions: true` allows
cleanup of eligible specialist conversations, including when the option
comes from the profile preference. A false option retains conversations.
[`cleanup.rs`](../packages/server-rs/src/missions/cleanup.rs) obtains the exact
target through the read-only `cleanupTarget` RPC. Rust checks the managed root's
identity, placement and lack of children, refreshes ownership, then rereads the
same target and repeats the child and root checks before sending OpenCode
`DELETE /api/session/{sid}`. A managed specialist root created by the Mission
stays eligible after reuse by another task in that same Mission. Coordinators,
roots borrowed from elsewhere, moved roots and roots with children are preserved.
A retained membership event from any other Mission protects a shared root,
regardless of that Mission's status. Document compaction and
per-root removals have separate receipts.
After the journal capacity check, [document preparation](../packages/opencode-plugins/src/missions/mission-document-deletion.ts)
saves `stopped` as the document's desired state and records the exact deletion
request, revision and option. Once pending document effects are resolved, it
reserves space for the document tombstone. The journal appends `mission.deleted`
only after preparation and reservation succeed. If reconciliation or
reservation blocks after the intent is saved, the map retains its prior journal
state while the document remains stopped with that intent.
HTTP 503 `cleanup-pending` can report this reconciliation or unconfirmed
conversation or document cleanup after tombstoning. `documentPending` marks
missing compaction evidence independently of the native target count.
Explicit cleanup retry preserves the exact original request, revision and option.
[`journal-purge.ts`](../packages/opencode-plugins/src/missions/journal-purge.ts)
keeps pending cleanup and the newest 20 settled entries. For an eligible
range, purge saves the durable deletion record first, then removes the creation
event, tombstones, and control intents and report events before their receipts.
Without `MissionStorage.remove`,
settled deletions beyond the newest 20 stay in the journal until a later purge
can remove them. When a durable deletion
record covers events left after removal of their creation event, the journal
removes those leftovers before checking for damage. Damage prevents planning
additional purges. Membership events referencing a live task root or pending
cleanup target keep their range in place. The point-read deletion record
survives purge, refuses recreation and answers exact deletion replay. A
different request ID returns `mission-not-found`; the original ID with a
changed revision or `deleteManagedSessions` option returns `request-conflict`.

Rune's **Confirm before deleting a mission** preference controls first confirmation.
After a definite stale-revision refusal, Rune resends at a known newer revision
with a new request ID if the title is unchanged. If the Mission was renamed,
Rune shows the new title and requires confirmation again. Cleanup of an already
saved deletion uses its original identity.
Confirmed deletion clears the window's lifecycle intent even when the
submitting panel has closed.

### On-demand project briefing

Rune's [briefing controller](../packages/rune-app/src/missions/briefing.rs) first
reads the authoritative admission view and steers one fixed request on the
existing coordinator profile. It tracks admission separately from a published
briefing with the exact request ID. The controller checks view and connection
before submitting its one prompt. Rune keeps admitted or uncertain requests
in memory by stable Mission identity (server, project, canonical path, Mission
and coordinator) and drains dispatched sends after navigation. That admission
state is process-local. Rune recognizes an exact answer through the retained
briefing responses even when a later briefing is current. A follow-up is a
separate, explicitly confirmed request with a fresh ID. Use Open conversation
and the ordinary composer for other steering.
The [fixed prompt](../crates/codenomad-client/src/missions/briefing.rs) asks for
an assessment of existing evidence across all requested workstreams. It directs
the coordinator to avoid new tests, launching or replaying tasks, and changes
to the plan or priorities. If `mission.briefing` is unavailable, the prompt
tells the coordinator to explain the limitation in the conversation without
creating a substitute task or claiming that the Missions panel was updated.

[`briefing.ts`](../packages/opencode-plugins/src/missions/briefing.ts) binds the
coordinator's narrative to an assessed revision and exact live task sources.
The playbook asks the coordinator to publish after initial planning, each
settlement, when beginning to wait on a human and before the final report.
Use `auto:<revision>` with the same `basedOnRevision` for a milestone, or use
bare `auto`, the only request ID that can omit `basedOnRevision`. A mismatched
suffix is recorded as an explicit response if the briefing is otherwise
accepted. Use the exact request ID for a human request.
If the latest automatic briefing is still the last journal event,
`auto` without `basedOnRevision` resolves to its existing ID: exact content
returns the current map, and changed content is refused. For an explicit
request ID, the plugin checks the saved request before lifecycle and revision
checks. Replaying the same content and `basedOnRevision` returns the current
map without publishing again; changing either under the same ID returns
`request-conflict`. A new briefing
advances the journal and records narrative only; task results, observed activity
and final outcomes have their own evidence. Each of achieved, ongoing, obstacles
and next has at most three entries. The snapshot retains the 16 latest explicit
responses. The [overview reader](../packages/rune-app/src/missions/reader/overview_view.rs)
gives the final summary precedence, otherwise marks a briefing stale after
later map changes. With neither a final summary nor a briefing, it shows
recorded results and obstacles when present.
Each briefing item cites up to eight distinct task keys; new publication requires
live sources, an exact revision, coordinator ownership and a running Mission
with no pending control.

The recipes ask for 3–5 short, outcome-first sentences in the user's language.
For a final summary use at most six sentences on delivery, remaining work and
decisions. Keep technical identities, commands and checks in the evidence.

## Rune panel reads

[`reads.rs`](../packages/server-rs/src/missions/reads.rs) brokers list, single map,
task and content reads. The admission route reads the full project snapshot and
returns the target's full map when present, its cleanup records and project-level
status fields. Rune uses `POST /api/workspaces/{id}/missions/panel-page` for
bounded directory, map, task and activity demand. The plugin's
[`mission-panel-page.ts`](../packages/opencode-plugins/src/missions/mission-panel-page.ts)
caps selectors at 16 KiB, serialized responses at 64 KiB and each transfer at
50 pieces. `next` pins digest, row and offset. Join contiguous fragments, verify
the whole window digest and publish only complete rows. A changed cursor
requires a fresh read. Directory windows use hints; header, field and task
selections read their named range. Range damage stays local to the observation.
A read that finds a damaged range with a missing map returns `damaged`. The
plugin emits `finishHighWater` from its durable counter in the first transfer
of an initial summary window. Rune seeds its in-memory seen-completion
set from loaded completed summary rows on first load and when extending the
directory. Its task-read baseline uses the newest loaded row timestamp when
a saved baseline is unavailable.
`window.order` fences directory or field windows as a collection; the page digest
fences only the selected window. Keep failed middle selectors available for retry.

Directory `summaries` and `cleanups` windows have up to 50 rows. Windowed summaries
carry `actorCount`. Rune searches loaded summary titles and keeps the selected
Mission visible even when its title fails the filter. **Load more** extends the
search while pages remain; an empty result covers only the loaded summaries.
Windowed cleanup includes all pending records, including
document-only cleanup, plus the retained settled history. Each continuation
reconstructs its selection and checks the digests. The original list read
(`include` up to four IDs, optional `summaries` hash) projects compact open and
included maps and omits the summary array when the hash matches. The single-map
compatibility read reopens its named range and includes that range's cleanup.

The [typed client](../crates/codenomad-client/src/missions/directory.rs)
pins backend, selector, project, revision/order and cursor for the full read.
It limits transfers for a window to 64 MiB total and 30 seconds; each source
also has a logical UTF-16 budget. Summaries and task marks use 256 Ki units,
headers 1 Mi, field/cleanup/task windows 8 Mi and activity 24 Mi. Rune also
rejects map headers, task windows and activity rows with JSON depth above 24
or more than 262,144 structural tokens. Over-budget or malformed content stays
an explicit read failure. Persisted fields also
support surrogate-safe raw JSON windows of 32 Ki units through `text: true`.
A missing panel method returns `plugin-unavailable`.

### Paged live activity

`activity` and `marks` read bounded persisted actor contexts, then the backend's
[`activity/`](../packages/server-rs/src/missions/activity/) observes live native
activity and requests outside the journal. Activity windows select up to 160
actor roots; mark windows select up to 16 Missions and 10 roots each. A window
can report a positive owned request even with partial coverage. Separately read
windows supply display evidence; whole-family idle and recovery readiness need
their own fresh authority. `task-marks` carries persisted, versioned task facts
without native activity reads. Mark order puts live tasks in plan order, then
finished tasks newest first. `taskMarksThrough` pins the upper bound for
acknowledging a Mission's child tasks, including unloaded rows. Rune marks a
completed task read on selection or via its checkmark. The Mission chevron
offers **Mark as read** when it observes an unseen completed child and
acknowledges child tasks through the observed watermark. The chevron keeps
showing live descendant activity, which is announced with the Mission title.

The backend validates the persisted `phase: "context"` row's digest, identity
and damage flags before observing, then returns `phase: "observed"` with
coverage and `observedAt`. Keep `observed`, `partial` and `unknown` coverage
distinct from the status of an individual actor. With no higher-priority
state, an idle root with an active descendant or related running Shell is
`background`. Verified descendant activity can establish `background` even
when the family exceeds the inventory bound. Queued family input yields
`queued` when the actor is missing a report or has unsettled execution.
Continue actor windows with `actorOffset` and `actorOrder`, or mark windows
with `missionOffset` and `missionOrder`.
Observation continuations re-observe native state; changed rows return `changed`
and keep partial data outside the display. Owned visible requests can contribute
positive evidence when other reads fail. An uncorrelated global request, failed
read or unobserved actor keeps a complete-absence claim uncertain.
The [activity cache](../packages/server-rs/src/missions/activity/cache.rs)
keys family trees by endpoint and root, with a 60-second lifetime and structural
event / stream-state invalidation; exact root absence can be cached separately.

### Compact maps and task pages

[`mission-panel-header.ts`](../packages/opencode-plugins/src/missions/mission-panel-header.ts)
keeps root identity, body descriptors, collection descriptors, coordinator
and task version metadata. A compact task page covers 50 rows in dependency
order. The map fills up to 20 task pins outside that page with attention tasks
first, then tasks from the eight newest reports, then briefing sources.
Each included task contributes up to three reports, prioritizing the current
report, reports with pending notifications and the newest late report, then filling with
the newest remaining reports. The map includes up to eight separate reports
whose task is absent.
`GET /api/workspaces/{id}/missions/{mission}/tasks` takes exactly one selector
mode: `offset`, `attention`, or named selection. Named selection accepts
comma-separated `keys`, `ids` and `reports`, with at most 50 entries across
the lists. Use `taskPage` for whole-map totals, the attention sequence for
attention coverage, and actor
evidence for whole-map report and call obligations. Rows carry order, dependent
and report counts, a descriptor for whole report history and at most one nested
late report. The compact map keeps bounded excerpts alongside exact body
descriptors. Read complete report content by its original ID, including old and
late reports. Read a task's complete report history in slices from the Mission
`/content` endpoint with `kind=task&taskKey=<key>&field=reports`, starting at
`offset=0`. Read lifecycle receipts and pending targets by distinct parts of
the `control` field.

Rune's [detail controller](../packages/rune-app/src/missions/detail/) joins
matching header and task revisions before publication, retaining the last
coherent view during a reread. Off-page targets are looked up by identity.
[`task_rows.rs`](../packages/rune-app/src/missions/task_rows.rs) renders up to 60
loaded rows in direct flow and virtualizes larger lists. The task graph draws
declared dependencies. The toolbar follows Mission/task selection; the eye
opens its reader, and a correlated open request can navigate to its exact
asking conversation. Rune captures the panel and reader navigation generations
when opening a conversation. Before adopting the result, it rechecks both
generations and the exact active conversation or request identity. A selection
change can invalidate a pending open.

### Body display

[`mission-content.ts`](../packages/opencode-plugins/src/missions/mission-content.ts)
serves exact slices from the named map, task, report or plan-change field.
Start at offset zero; `/content` requires the first content digest at every
nonzero offset. The selector requires `taskKey` for `task`, `reportId` for
`report`, or `change` for `change`; `mission` takes none of those fields.
Invalid combinations fail before the plugin call. Changes to the value return
`content-changed`; unrelated changes may keep a slice valid. The wire
distinguishes a string from JSON and distinguishes missing
content from a missing Mission. Use the complete original text for Copy.
The editor and configuration saver make their own content reads.
Rune's [reader cache](../packages/rune-app/src/missions/reader/body_cache.rs)
loads to displayed demand, retains last-good content during refresh, and keeps
unused bodies within its 4 MiB/128-entry cache. A changed content response can
restart from offset zero up to four times. Whole structured sections parse after
assembly; display-only Markdown fence context stays separate from copying the
original source. Use authoritative reads for mutations and native admission.

## Mission calendar tool

A programmed Mission is a native OpenCode Automation or group of Automations
sharing one calendar identity. The Rust [HTTP routes](../packages/server-rs/src/missions/mod.rs)
and `mission.program` share the same Location-scoped operations:

- `GET /api/workspaces/{id}/missions/calendars` lists calendars.
- `PUT` and `DELETE` on `/api/workspaces/{id}/missions/calendars/{calendar}`
  save and delete programming.
- `POST /api/workspaces/{id}/missions/calendars/{calendar}/{action}` accepts
  `pause` or `resume`.

The server validates configuration and manages one carrier conversation per
Location through
[`calendars_native.rs`](../packages/server-rs/src/missions/calendars_native.rs).
The carrier uses the reserved ID `ses_cn_schedule_calendar_<token>`. Ordinary
session mutations, favorites and permission-mode changes reject this ID.
Save binds the same calendar ID to its rules and a prepared/current Mission.
When the current Mission is active and prepared, every save first deletes it
with conversations retained, then prepares its successor, even for unchanged
instructions. Save reuses the current coordinator unless the configuration
names another. Saving against a launched Mission preserves its recorded inputs.
Before any calendar operation, including List, the backend attempts to restore
paused calendars whose Mission is missing. If preparation with the stored
coordinator fails, restoration retries with a fresh root. A deleted map can
therefore reappear as a new prepared Mission while its programming remains.
`mission.program` uses the caller's directory; `save` requires a concrete agent
and model for the coordinator and every role. Optional
`configuration.coordinatorSessionID` names an existing coordinator to use when
preparing a Mission for the calendar. `configuration.coordinatorGoal` opts
launches into coordinator `/goal` handling. A new `paused: true` save creates
the native Automations and then pauses them through separate requests. For an
existing calendar, the prior pause state determines whether to send those requests.
If creation or pausing fails, the backend attempts cleanup of newly created
rules. Deleting programming leaves its current Mission available for normal
one-time deletion.

The Automation's fixed Code Mode program calls `codenomad.mission_calendar_run`
from its carrier. The carrier has the `codenomad.mission-calendar` marker and
grants `execute` and `codenomad_mission_calendar_run` for unattended execution.
The [tool](../packages/opencode-plugins/src/opencode/missions/mission-calendar-tool.ts)
checks that marker and the run message ID `msg_<automationID>_<run>`.
It reaches its own OpenCode process through the current authenticated registration.
When the runner creates a launch, it uses request ID `calendar_<automationID>_<run>`.
The tool's optional `permissions` argument applies when creation allocates a
new coordinator root.
The shared slot key is `codenomad-missions/calendar-v1/<projectToken>/<calendar>`;
the Automation ID replaces `<calendar>` when none is supplied. The
[runner](../packages/opencode-plugins/src/missions/calendar-run.ts) saves
current Mission, coordinator, checkpoints and 20 past launch outcomes in the
shared calendar slot. On a new run, an active launch with no recorded outcome
returns `waiting` before event reads, including when paused or awaiting a final
report. If the runner has already recorded a terminal outcome, it reads events
first: no change returns `idle`; with news, a recovered active launch returns
`waiting` after saving the checkpoints. A source-read failure yields `unread`
and preserves the checkpoint.

Automations for one calendar serialize their occurrences under that slot.
When the Automation ID and run number match the slot's current launch and
its Mission still exists, a repeated run reuses that launch and can settle
the same Start. An older occurrence can return `waiting` for a newer active
launch.

The runner can finish a saved Start. Eligible first runs start the prepared
Mission. An event-conditioned run checks its sources before inspecting the
prepared Mission and can return `idle` or `unread` at that point. Once the
event check lets the run proceed, a Mission manually started or ended before
its first scheduled launch counts as a previous launch; the runner waits if
it is still active. Counting a manually launched prepared Mission leaves the
slot's coordinator field as it was. For replacements, the runner tries the
configured coordinator, then the coordinator saved in the slot if present,
then a new root. If all choices fail, the saved current launch stays in place.
On successful creation, the runner saves the successor in the slot before
checking retirement candidates, newest first. Retirement reads get up to five
seconds each within a shared ten-second budget. A positively active predecessor
keeps the replacement prepared or its Start pending and returns `waiting`.
Unreadable or failed cleanup stays queued; if a deletion fails, a reread can
still establish that the predecessor reopened. Later terminal observations
update the history entry by Mission ID. Retirement preserves conversations.
The retry list holds at most eight previous Mission IDs, so older failures
can fall out when newer ones are added. Each Automation writes returned
outcomes, including `unread`, to `state.last`. The calendar view uses the
parseable result with the newest `lastRunAt` across all its rules. An uncaught runner failure throws a fixed
`mission-calendar-*` error before the `state.last` assignment.

Rune's [calendar controller](../packages/rune-app/src/missions/calendars/)
presents the programming with its current Mission and follows that selection
when the launch changes. The expanded calendar shows launch criteria, desired
launch state, the next wake or check, launch count and past runs, newest first.
While a launch is underway, the
[lifecycle controller](../packages/rune-app/src/missions/lifecycle/programming.rs)
pauses the calendar before pausing the Mission and resumes the Mission before
resuming the calendar. Stop during a launch ends that launch and keeps the
programming. For a prepared or terminal Mission, the
[toolbar](../packages/rune-app/src/missions/view/toolbar.rs) pauses or resumes
the calendar alone; Stop asks for confirmation to delete the programming while
retaining the Mission. See [launch criteria](MISSIONS_RECURRING.md#launch-criteria).

Rune retains the calendar ID and request on uncertain creation. Recovery looks
up that ID, requires a current Mission ID to be present, and checks for matching
cron expressions and zones or one interval rule for an event-only calendar.
Reconciliation can pause a partial rule set or restore the requested enabled
state. Editing programming retains the calendar identity and uses its recorded
criteria and profiles as the draft source.

## Safety limits

- One native project per Mission. Coordinator and independent actors require
  owned roots; descendant reports use native ancestry and provenance separately.
  Creation rejects a supplied coordinator already recorded in an active
  Mission or one with a pending lifecycle control for that root. When preparation
  finds multiple recorded active memberships, it chooses the marked active
  Mission if present, otherwise the earliest by `createdAt`, then ID.
- [`journal.ts`](../packages/opencode-plugins/src/missions/journal.ts) caps
  distinct actor IDs and terminal targets at 2,000. The generic scanner counts
  stored keys, including malformed entries, with a 2,000-key limit per Mission
  range and one shared 2,000-key bucket outside all Mission ranges. Write
  capacity counts both stored keys and pending receipt reservations.
  Ordinary writes reserve capacity for one Stop and its receipts, followed by
  deletion and its cleanup receipts, including document compaction when needed.
  Stop preserves deletion's share. Both operations still fit at the ordinary
  write limit. Qualified native range storage bounds reads in batches and
  enforces distinct-actor and terminal-target caps with no fixed event-count
  ceiling.
- Managed roots use time-prefixed `ses_` identities with a deterministic
  Mission/task suffix. Stored deterministic IDs retain their meaning for
  ownership and cleanup. See
  [`session-identity.ts`](../packages/opencode-plugins/src/missions/session-identity.ts).
- Dependents stay blocked until every prerequisite has status `completed`.
  A failed or blocked report leaves the dependent blocked. Only a coordinator
  dispatches ready assignments; retirement requires explicit
  dependency rewrites where needed and retains prior contracts and reports.

## Agent conventions

- Keep tool schemas portable and validate scopes and action variants inside
  their codecs. Keep the public HTTP principal, signed agent command and
  authenticated human-answer evidence at their own boundaries.
- Keep window selection and reader state scoped to the project occurrence.
  Task acknowledgements are shared across occurrences of the same backend,
  server and normalized folder. In Rune, panel hiding suspends directory demand;
  an open reader can still demand its selected detail. Reconnect retires in-flight
  publication authority while keeping the display
  ([`directory/mod.rs`](../packages/rune-app/src/missions/directory/mod.rs)).
  Event invalidation coalesces one trailing read. Display rows, receipt fields
  and actor observations retain their own read provenance.
- Keep observed activity, report outcomes and user requests separate.
  Show an actionable question from a correlated native Form or permission.
  Preserve the selected task's exact actor identity; the Mission toolbar
  carries the coordinator link. Whole-Mission or whole-family claims require
  complete evidence from their own projection.
- Keep the panel's existing typed reads and bounded readers. New large prose
  belongs in `MISSION_BODY_FIELDS`; compact rows hold excerpts and descriptors.
  Keep project and range damage scoped to their sources. Never reuse a
  display projection as write or recovery authority.
- Keep native runtime checks capability-based. Never configure a persistent
  CodeNomad host for unattended Mission work, modify the user's shared daemon
  for qualification, or change task mode or depth to bypass a native limit.

## Validation

Use private fixtures:

- See [Missions fixtures](NATIVE_FIXTURES.md#missions) for the Rust-backed
  native tool, document, lifecycle, trajectory, and journal checks.
- `cargo test --manifest-path packages/server-rs/Cargo.toml missions::` covers
  the Rust route, bridge, observation and calendar contracts.
- `cargo test -p codenomad-rune-app missions::` exercises Rune's bounded reads,
  panel, editor and lifecycle state.
- `npm run test:native:subagent-nesting -- <absolute-cli>` checks depth settings,
  configuration inheritance and native nesting with an isolated OpenCode CLI
  ([private fixture setup](NATIVE_FIXTURES.md#plugins-integrations-and-settings)).
  Locally, set `CODENOMAD_NATIVE_FIXTURE_PARENT` to a directory outside your
  home with no project configuration along its ancestor chain.
- `node --import tsx --test packages/opencode-plugins/src/missions/native-wire-schema.test.ts`
  checks the native RPC wire schemas.
- `node scripts/test-mission-journal-head-native.mjs <absolute-isolated-opencode-cli>`
  exercises the journal head with synthetic rows in a private database.
- After building the plugin, `node --import tsx scripts/test-mission-calendar-run-e2e.mjs <absolute-isolated-opencode-cli>`
  exercises unattended calendar launches, replacement, independent reports,
  branch-event admission and OpenCode restart.
- [`scripts/rune/web-smoke.mjs`](../scripts/rune/web-smoke.mjs) `--missions`
  covers paged directory, task and lifecycle responses. Pass `--connected`,
  `--url http://127.0.0.1:<port>`, `--workspace`, `--project` and the fixture's
  private `--storage-state`. Attestation requires `--target-pid` and
  `--launcher-pid`; set `--out` inside the isolated fixture profile.

Never point a native fixture at the shared daemon.
