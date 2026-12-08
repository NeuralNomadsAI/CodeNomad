# Mission launch criteria and documents

Native Automations own programmed launches. See the [calendar tool](MISSIONS.md#mission-calendar-tool)
for the launch and replacement workflow.

## Launch criteria

The ordered `{ when }` wire format accepts `now`, cron rules with IANA zones,
and events. Rune's scheduling cards expose cron and supported events. Empty
criteria or a sole `now` use one-time Play. Calendars accept up to eight events:

- Consecutive schedules are alternatives. Following events are OR conditions
  shared by that schedule group (`if`).
- Event-only calendars check for any new occurrence every 15 minutes.
- Events can select local branch commits, changed files, remote branch commits,
  forge repository activity, or GitHub notifications, security alerts,
  pull requests and issues. The first observation establishes a checkpoint.

The Rust [calendar routes](../packages/server-rs/src/missions/calendars.rs)
check ownership of the calendar's own Location. The
[configuration parser](../packages/server-rs/src/missions/configuration.rs)
parses a `branch-commits` source directory as text. At run time the calendar
passes that directory as the root to the local reader, which checks that it is
an absolute checkout root and verifies its Git placement separately.
The [Automation mapper](../packages/server-rs/src/missions/calendars_native.rs)
returns `calendar-unsupported` for a fallback schedule after events, an end
date, an elapsed-duration end (`ends.afterMs`), a launch-count limit, followed
conversations, or an unsupported event (including Mission and conversation
events). For empty criteria or a sole `now`, calendar Save returns
`calendar-unsupported` with reason `one-time` when `coordinatorSessionID` is
omitted. With a coordinator ID,
configuration normalization returns `calendar-input-invalid` before the
Automation mapper. The same normalization error applies when the coordinator
is named as a followed conversation or a `conversation-message` event source.
The HTTP route returns 422 for `calendar-unsupported` and 400 for
`calendar-input-invalid`. `mission.program` returns these codes as `refused`
in its result, with a `reason` for `calendar-unsupported`.
The [Rune scheduling editor](../packages/rune-app/src/missions/calendars/editor.rs)
uses its retained-policy view for saved criteria outside the editable card
format and refuses Save while `retained_opaque` is set.
**Replace with a new scheduling policy** clears that flag and starts a fresh
cron card. In the stored `{ timing, condition, ends }` format, a supported `every`
rule maps to a native interval Automation; cron rules map to native cron
Automations. The [plugin launch model](../packages/opencode-plugins/src/missions/mission-launch-kind.ts)
interprets both persisted policy shapes.

## Wayfinder human decision mark — both execution modes

Native decision readouts use strict
[`decision-artifact.ts`](../packages/opencode-plugins/src/missions/decision-artifact.ts)
shapes. A coordinator decision requires `kind: "decision"`,
`decidedBy: "coordinator"`, `question`, `decision` and `rationale`, with optional
`alternatives` and `reversal`. An explicit human artifact requires
`kind: "decision"`, `question`, `answer`, and either `coordinator-form-answer`
or `native-form-answer` provenance; `decidedBy: "human"` is optional. The
human claim requires a confirmed mark in `codenomad-missions/human-marks-v1`.
Independent decision workers return a brief; the coordinator records the
decision in the Mission notes.

The decision schema accepts nonempty text up to 20,000 characters, up to 16
alternatives and an answer of one string or 1–32 strings. Both provenance forms
identify the task contract generation, asking `sessionID`, `formID`, question
`messageID` and `toolCallID`, and field key (`q0`–`q99`); `native-form-answer`
also binds the exact parent session, parent message, delegation tool call and
generation in `nativeCall`. The native gate checks the marked answer against
that exact question and field. The role reserves decision-maker claims for
the coordinator's readout.

The Rust [Form reply bridge](../packages/server-rs/src/missions/human_answer.rs)
can mark a session-bound reply when it receives the human-answer opt-in
header and verifies a local login cookie or an authorized paired device, exact
Form target, owned Mission-family session and current connection. For a root
without Mission metadata, including a coordinator attached with
`mission.inspect({ start })`, Rust follows the bounded native parent chain and
sends the exact root ID. The plugin checks that ancestry and verifies the root's
coordinator membership in the project's Mission journal. A backend callback
revalidates the principal and placement. Before Rust dispatches the
marked-reply RPC, missing prerequisites, failed or timed-out binding, and failed
Rust revalidation fall back to ordinary reply admission. After dispatch, Rust
accepts the plugin's `answered` acknowledgement. Without it, including when
the plugin's callback revalidation fails before native Form reply, Rust returns
HTTP 409 with an unconfirmed outcome. Rune uses ordinary Form replies through
[`agent_api/actions.rs`](../crates/codenomad-client/src/agent_api/actions.rs);
those replies leave the Wayfinder human-evidence gate unmet.

The [native mark writer](../packages/opencode-plugins/src/opencode/missions/native-human-answer.ts)
saves `pending` with a fresh attempt ID before the native reply, and promotes
that exact attempt only after positive native acknowledgement. A failed
attempt with a Form still pending can clear its mark; an uncertain reply can
leave it pending. If the native reply succeeds but promotion fails, the plugin
still returns `answered`; the pending mark leaves the Wayfinder gate unmet.
Only confirmed marks qualify; never replay an uncertain answer.

[`decision-gate.ts`](../packages/opencode-plugins/src/missions/decision-gate.ts)
and [`decision-question-tag.ts`](../packages/opencode-plugins/src/missions/decision-question-tag.ts)
bind the coordinator's root Form to one task per field. Native decision
declaration and `mission.inspect({ taskKey })` return the task's `questionTag`;
end the field's question with that tag. Binding uses the question text and
header together,
with exactly one distinct tag, and requires a confirmed answer timestamp at or
after task creation. For a worker's own Form, explicit verification can use
an existing binding, including a continuation, or a qualified native return
by its exact call and generation. An unbound worker needs a fresh
child-creating subagent call from the expected parent
carrying the exact canonical assignment prompt. Only local
native parts (`executed === false`) qualify. In addition to a confirmed mark,
verification requires a durable, completed native question tool part whose
answer metadata matches the marked answer. The gate rechecks the question,
answer provenance and decision binding at final report.

For valid JSON, the bounded coordinator scan selects marks only when the
task's tag appears in a `form.fields[]` description or title, even if the mark
cannot be decoded. For invalid JSON, it searches the raw text for the tag.
For worker answers, discovery first limits the expected parent's
direct project children to 64, so unrelated children can exhaust that budget.
It reads marks regardless of tag only for children created by a fresh subagent
call carrying the canonical assignment. A decoded non-question Form is skipped
before mark-state checks; its only effect on completeness is the scan budget
it uses if selected.
Exceeded bounds, pending or invalid marks that could belong to questions, and
candidates that fail verification make discovery incomplete.
When discovery returns evidence, `mission.inspect({ taskKey })` exposes
`humanAnswers.complete` and `humanAnswers.candidates`. Each verified candidate
has `askedBy: "coordinator" | "decision-task"`. An answer verified through an
existing binding can qualify as an explicit artifact
even when it is absent from inspection. Omit the artifact only for complete
discovery with exactly one candidate. When supplying an artifact for a listed
candidate, pass it unchanged.

## Agent conventions

### Unified document foundation

[`mission-document.ts`](../packages/opencode-plugins/src/missions/mission-document.ts),
[`mission-document-state.ts`](../packages/opencode-plugins/src/missions/mission-document-state.ts)
and [`mission-document-store.ts`](../packages/opencode-plugins/src/missions/mission-document-store.ts)
define `codenomad-missions/documents-v1`. The document owns configuration,
desired state, exact creation and first-Play identities and admitted launch
count. The journal owns execution history and results. Read policy meaning via
`missionLaunchModel`, which handles stored timing and criteria documents.

[`native-mission-document-storage.ts`](../packages/opencode-plugins/src/opencode/missions/native-mission-document-storage.ts)
qualifies transactional compare-and-set in the receiving graph. One-time
creation stores the prepared coordinator and original inputs; first Play
holds the original request, message and admission proof. A prepared hand-off
that requested automatic Play consumes its one exact intent before dispatch.
The [automatic-start CAS](../packages/opencode-plugins/src/missions/automatic-start.ts)
binds author, source Mission, selected Location, document and map revision and
the derived lifecycle request ID. Receipt reads and recovered creation observe
that slot. First Play freezes watched context in its intent for exact replay, computes
`slotEndsAt` from the first-Play timestamp and refuses an ended slot
([`mission-document-one-time.ts`](../packages/opencode-plugins/src/missions/mission-document-one-time.ts));
passage reservation checks each recorded `dueAt` against `slotEndsAt`
([`mission-document-state.ts`](../packages/opencode-plugins/src/missions/mission-document-state.ts)).
Only the matching coordinator admission increases the launch count. Display
metadata includes configuration and time generations and the first-Play
input digest. Journal-only one-time maps continue through their journal controls
with the same stored representation.

`npm run test:mission-document-native -- <absolute-isolated-cli>` checks
prepared document storage and first Play through authenticated Rust routes.
See [Missions fixtures](NATIVE_FIXTURES.md#missions) for setup.

Ordinary calendar Save normalizes the configuration and checks Automation
support before preparing a Mission. When replacing rules, it creates the new
Automations before deleting the previous ones.

During [stored-schedule takeover](../packages/server-rs/src/missions/calendars.rs),
the backend keeps the rules of an existing calendar with the same ID.
Otherwise it creates native Automations from an eligible stored configuration
and pauses them with separate requests. A native `SessionNotFoundError` with
HTTP 404 drops the coordinator selection from the configuration used for
preparation. Unsupported criteria fall back to a newly prepared one-time
Mission. The backend attempts to delete the stored schedule's Automations and
tombstones the schedule, then resumes an existing or newly created calendar
only if the stored schedule was running and unblocked. Busy schedules wait for
a later operation. The runner reads checkpoints, run history and launch counts
from its own calendar slot; a new slot starts with empty history and zero launches.

Inspect stored-schedule conversion without writing to the database:

```text
node --import tsx scripts/inspect-mission-calendar-conversion.mjs [absolute-opencode-db]
```

The script defaults to `~/.local/share/opencode/opencode.db` and reports the
proposed triggers and conditions or the reason a schedule is unsupported.
