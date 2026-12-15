import { createHash, randomBytes } from "node:crypto"
import path from "node:path"
import { Schema } from "effect"
import { nonNegativeInt } from "../schema-contract"

export const MISSION_V3_VERSION = 3 as const
export const MISSION_V3_STORAGE_PREFIX = "missions-v3"
export const MISSION_MAX_NODES = 128
export const MISSION_MAX_SCHEDULES = 16
export const MISSION_MAX_RUNS = 30
export const MISSION_MAX_REPORTS = 50
export const MISSION_TITLE_MAX = 160
export const MISSION_OBJECTIVE_MAX = 20_000
export const MISSION_SUMMARY_MAX = 8_000

export const MissionTemplateIdSchema = Schema.Literals(["custom", "debug", "wayfinder", "delivery", "compare"])
export type MissionTemplateId = typeof MissionTemplateIdSchema.Type

export const MissionStatusSchema = Schema.Literals(["draft", "running", "idle", "paused", "completed", "failed", "stopped"])
export type MissionStatus = typeof MissionStatusSchema.Type

export const MissionNodeStatusSchema = Schema.Literals(["pending", "ready", "running", "blocked", "completed", "failed", "cancelled"])
export type MissionNodeStatus = typeof MissionNodeStatusSchema.Type

export const MissionReportOutcomeSchema = Schema.Literals(["progress", "blocked", "completed", "failed"])
export type MissionReportOutcome = typeof MissionReportOutcomeSchema.Type

export const MissionControlActionSchema = Schema.Literals(["start", "pause", "resume", "stop", "delete"])
export type MissionControlAction = typeof MissionControlActionSchema.Type

export const MissionForgeProviderSchema = Schema.Literals(["github", "gitlab", "gitea"])
export type MissionForgeProvider = typeof MissionForgeProviderSchema.Type

export const MissionScheduleKindSchema = Schema.Literals(["mission", "prompt", "shell"])
export type MissionScheduleKind = typeof MissionScheduleKindSchema.Type

export const MissionScheduleOutcomeSchema = Schema.Literals(["fired", "skipped", "waiting", "failed", "unread"])
export type MissionScheduleOutcome = typeof MissionScheduleOutcomeSchema.Type

export const MissionTaskNodeV3Schema = Schema.Struct({
  id: Schema.String, key: Schema.String, kind: Schema.Literal("task"),
  title: Schema.String, brief: Schema.String, role: Schema.String,
  status: MissionNodeStatusSchema, blockedBy: Schema.Array(Schema.String),
  sessionID: Schema.optionalKey(Schema.String), summary: Schema.optionalKey(Schema.String),
  summaryStatus: Schema.optionalKey(MissionNodeStatusSchema),
  createdAt: Schema.Number, updatedAt: Schema.Number,
})
export type MissionTaskNodeV3 = typeof MissionTaskNodeV3Schema.Type

export const MissionSubMissionNodeV3Schema = Schema.Struct({
  id: Schema.String, key: Schema.String, kind: Schema.Literal("mission"),
  title: Schema.String, brief: Schema.String, role: Schema.optionalKey(Schema.String),
  status: MissionNodeStatusSchema, blockedBy: Schema.Array(Schema.String),
  childMissionID: Schema.String, sessionID: Schema.optionalKey(Schema.String),
  summary: Schema.optionalKey(Schema.String), createdAt: Schema.Number, updatedAt: Schema.Number,
})
export type MissionSubMissionNodeV3 = typeof MissionSubMissionNodeV3Schema.Type

export const MissionNodeV3Schema = Schema.Union([MissionTaskNodeV3Schema, MissionSubMissionNodeV3Schema])
export type MissionNodeV3 = typeof MissionNodeV3Schema.Type

export const MissionTriggerV3Schema = Schema.Union([
  Schema.Struct({ type: Schema.Literal("cron"), cron: Schema.String, tz: Schema.String }),
  Schema.Struct({ type: Schema.Literal("every"), every: Schema.String, tz: Schema.optionalKey(Schema.String) }),
  Schema.Struct({ type: Schema.Literal("at"), at: Schema.String, tz: Schema.optionalKey(Schema.String) }),
])
export type MissionTriggerV3 = typeof MissionTriggerV3Schema.Type

export const MissionEventConditionV3Schema = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("files-changed"), paths: Schema.Array(Schema.String) }),
  Schema.Struct({ kind: Schema.Literal("branch-commits"), ref: Schema.String, directory: Schema.optionalKey(Schema.String) }),
  Schema.Struct({
    kind: Schema.Literal("remote-branch-commits"),
    provider: MissionForgeProviderSchema, host: Schema.String, repository: Schema.String, ref: Schema.String,
  }),
  Schema.Struct({
    kind: Schema.Literal("repository-activity"),
    provider: MissionForgeProviderSchema, host: Schema.String, repository: Schema.String,
    activity: Schema.Literals(["issues", "pull-requests", "releases", "all"]),
    author: Schema.optionalKey(Schema.String),
  }),
  Schema.Struct({
    kind: Schema.Literal("repository-activity"),
    provider: MissionForgeProviderSchema, host: Schema.String, repository: Schema.String,
    event: Schema.Literals(["issue-created", "pull-request-opened", "pull-request-merged"]),
    author: Schema.optionalKey(Schema.String),
  }),
  Schema.Struct({
    kind: Schema.Literals(["github-issue", "github-pull-request", "github-security-alert", "github-notification"]),
    repository: Schema.optionalKey(Schema.String), author: Schema.optionalKey(Schema.String),
  }),
])
export type MissionEventConditionV3 = typeof MissionEventConditionV3Schema.Type

export const MissionEventCheckpointV3Schema = Schema.Struct({
  key: Schema.String, kind: Schema.String, fingerprint: Schema.String,
  updatedAt: Schema.Number, data: Schema.optionalKey(Schema.Json),
})
export type MissionEventCheckpointV3 = typeof MissionEventCheckpointV3Schema.Type

export const MissionScheduleV3Schema = Schema.Struct({
  id: Schema.String, name: Schema.String, kind: MissionScheduleKindSchema, enabled: Schema.Boolean,
  trigger: MissionTriggerV3Schema, prompt: Schema.optionalKey(Schema.String),
  command: Schema.optionalKey(Schema.String), automationID: Schema.optionalKey(Schema.String),
  conditions: Schema.optionalKey(Schema.Array(MissionEventConditionV3Schema)),
  checkpoints: Schema.optionalKey(Schema.Array(MissionEventCheckpointV3Schema)),
  lastTickAt: Schema.optionalKey(Schema.Number), lastRunID: Schema.optionalKey(Schema.String),
  lastOutcome: Schema.optionalKey(MissionScheduleOutcomeSchema),
})
// Registration receipts belong to storage; calendar clients compare the public schedule fields.
const StoredSchedule = Schema.Struct({
  ...MissionScheduleV3Schema.fields, oneShotDueAt: Schema.optionalKey(nonNegativeInt), generation: Schema.optionalKey(nonNegativeInt),
})
export type MissionScheduleV3 = typeof StoredSchedule.Type

// Only an observed, verified one-shot can leave a launch decision behind.
const DeferredTickSchema = Schema.Struct({
  runID: Schema.String, sessionID: Schema.String, lastRunID: Schema.optionalKey(Schema.String),
  directory: Schema.optionalKey(Schema.String),
  scheduleID: Schema.String, ruleKey: Schema.String, receivedAt: Schema.Number,
  checkpoints: Schema.optionalKey(Schema.Array(MissionEventCheckpointV3Schema)), summary: Schema.optionalKey(Schema.String),
})
export type DeferredTick = typeof DeferredTickSchema.Type

export function tickRuleKey(rule: MissionScheduleV3) {
  const { lastTickAt: _, lastOutcome: _outcome, ...binding } = rule
  return stableToken(JSON.stringify(binding))
}

export const MissionRunV3Schema = Schema.Struct({
  id: Schema.String,
  trigger: Schema.Literals(["manual", "schedule", "parent", "resume"]),
  scheduleID: Schema.optionalKey(Schema.String),
  shell: Schema.optionalKey(Schema.Boolean),
  status: Schema.Literals(["running", "completed", "failed", "stopped", "skipped"]),
  startedAt: Schema.Number, endedAt: Schema.optionalKey(Schema.Number),
  summary: Schema.optionalKey(Schema.String),
})
export type MissionRunV3 = typeof MissionRunV3Schema.Type

export const MissionReportV3Schema = Schema.Struct({
  id: Schema.String, nodeKey: Schema.optionalKey(Schema.String), sessionID: Schema.String,
  outcome: MissionReportOutcomeSchema, summary: Schema.String,
  evidence: Schema.Array(Schema.String), next: Schema.Array(Schema.String), createdAt: Schema.Number,
  late: Schema.optionalKey(Schema.Boolean),
  /** A role's structured deliverable (its playbook report contract), e.g. Compare's score table. */
  artifact: Schema.optionalKey(Schema.Unknown),
})
export type MissionReportV3 = typeof MissionReportV3Schema.Type

/** The agent and model a session runs with; omitted fields keep OpenCode's defaults. */
export const MissionExecutionV3Schema = Schema.Struct({
  agent: Schema.optionalKey(Schema.String),
  model: Schema.optionalKey(Schema.Struct({
    providerID: Schema.String, id: Schema.String, variant: Schema.optionalKey(Schema.String),
  })),
})
export type MissionExecutionV3 = typeof MissionExecutionV3Schema.Type

/** The coordinator's execution, and each task role's. */
export const MissionProfilesV3Schema = Schema.Struct({
  coordinator: Schema.optionalKey(MissionExecutionV3Schema),
  roles: Schema.optionalKey(Schema.Record(Schema.String, MissionExecutionV3Schema)),
})
export type MissionProfilesV3 = typeof MissionProfilesV3Schema.Type

export const MissionGoalStateV3Schema = Schema.Struct({
  goalID: Schema.optionalKey(Schema.String),
  status: Schema.optionalKey(Schema.Literals(["active", "paused", "complete"])),
  armingAt: Schema.optionalKey(Schema.Number),
  restartResumes: Schema.Number,
  lastResumedBoot: Schema.optionalKey(Schema.String),
  updatedAt: Schema.Number,
})
export type MissionGoalStateV3 = typeof MissionGoalStateV3Schema.Type

export const AutonomySchema = Schema.Struct({
  phase: Schema.Literals(["working", "children", "blocked", "interrupted", "stalled", "quota", "error", "finished", "budget"]),
  turns: Schema.Number, stalls: Schema.Number, attempts: Schema.Number, since: Schema.Number,
  progress: Schema.optionalKey(Schema.Struct({ resolved: Schema.Number, started: Schema.Number })),
  retryAt: Schema.optionalKey(Schema.Number),
  waiting: Schema.optionalKey(Schema.Array(Schema.String)),
  backgroundAt: Schema.optionalKey(Schema.Number),
  pendingPrompt: Schema.optionalKey(Schema.String),
  tokens: Schema.Number, cost: Schema.Number, tokenBudget: Schema.optionalKey(Schema.Number),
  budgetBase: Schema.optionalKey(Schema.Number),
})
const StoredAutonomy = Schema.Struct({
  ...AutonomySchema.fields,
  // Resume acknowledges prior interruptions, but an accepted opening can already be idle.
  openingSince: Schema.optionalKey(Schema.Number),
  // A text-only opening admitted by the idle hook shares this execution.
  sharedBusyAt: Schema.optionalKey(Schema.Number),
  // Bounded step event keys already charged to this pass for cross-reload idempotence.
  usageKeys: Schema.optionalKey(Schema.Array(Schema.String)),
})
export type Autonomy = typeof StoredAutonomy.Type

export const MissionDocV3Schema = Schema.Struct({
  version: Schema.Literal(MISSION_V3_VERSION),
  id: Schema.String, projectID: Schema.String, projectCanonical: Schema.String,
  parentID: Schema.NullOr(Schema.String), rootID: Schema.String,
  title: Schema.String, objective: Schema.String, notes: Schema.optionalKey(Schema.String),
  template: MissionTemplateIdSchema, status: MissionStatusSchema,
  gracefulPause: Schema.optionalKey(Schema.Boolean),
  profiles: Schema.optionalKey(MissionProfilesV3Schema),
  sessionID: Schema.optionalKey(Schema.String), autoReport: Schema.Boolean,
  migrationCalendarDirectory: Schema.optionalKey(Schema.String),
  nodes: Schema.Array(MissionNodeV3Schema), schedules: Schema.Array(MissionScheduleV3Schema),
  launches: Schema.optionalKey(nonNegativeInt),
  launchLimit: Schema.optionalKey(nonNegativeInt),
  launchEndsAt: Schema.optionalKey(nonNegativeInt),
  runs: Schema.Array(MissionRunV3Schema), reports: Schema.Array(MissionReportV3Schema),
  goal: Schema.optionalKey(MissionGoalStateV3Schema), summary: Schema.optionalKey(Schema.String),
  autonomy: Schema.optionalKey(AutonomySchema),
  revision: Schema.Number, createdAt: Schema.Number, updatedAt: Schema.Number,
})
const CommandWindow = Schema.Struct({ from: Schema.Number, to: Schema.Number })
const StoredMission = Schema.Struct({
  ...MissionDocV3Schema.fields, schedules: Schema.Array(StoredSchedule),
  autonomy: Schema.optionalKey(StoredAutonomy),
  // Native coordinator identity is independent of logical reparenting and adoption.
  nativeParentSessionID: Schema.optionalKey(Schema.NullOr(Schema.String)),
  adoptedMarkerID: Schema.optionalKey(Schema.String),
  // The coordinator owns the parent link even after task reports evict its report.
  coordinatorReportID: Schema.optionalKey(Schema.String),
  // A tick can wait through explicit settlement and eviction of its report.
  reportedRunID: Schema.optionalKey(Schema.String),
  // A calendar edit can change the next launch without changing the Goal
  // settlement policy of the pass already admitted.
  calendarPass: Schema.optionalKey(Schema.Boolean),
  // An edit suspends the calendar while descendant passes can still be active.
  calendarSuspended: Schema.optionalKey(Schema.Boolean),
  // A manually stopped prepared calendar has a plan but no counted launch.
  uncountedPassTasks: Schema.optionalKey(Schema.Array(Schema.String)),
  deferredTicks: Schema.optionalKey(Schema.Array(DeferredTickSchema)),
  // An interruption can keep a delivered opening pending until Resume.
  acknowledgedOpeningID: Schema.optionalKey(Schema.String),
  // The admitted prompt includes the event summary and can outlive a rule edit.
  pendingInstruction: Schema.optionalKey(Schema.Struct({
    sessionID: Schema.String, runID: Schema.String, goalID: Schema.optionalKey(Schema.String),
    messageID: Schema.String, text: Schema.String,
  })),
  // History accepts evidence only. Reservations await admission. Retired
  // bindings stay revoked even when their successor is archived or removed.
  workerOrder: Schema.optionalKey(Schema.Record(Schema.String, Schema.Union([
    nonNegativeInt, Schema.Struct({ reserved: nonNegativeInt }), Schema.Struct({ retired: nonNegativeInt }),
    Schema.Struct({ history: nonNegativeInt, tied: Schema.optionalKey(Schema.Boolean) }),
  ]))),
  // Execution can start out of assignment order without changing a queued report's binding.
  workerExecution: Schema.optionalKey(Schema.Record(Schema.String, nonNegativeInt)),
  goal: Schema.optionalKey(Schema.Struct({
    ...MissionGoalStateV3Schema.fields, armingObjective: Schema.optionalKey(Schema.String),
    armingPreviousID: Schema.optionalKey(Schema.String),
    // A lost confirmation leaves either a candidate ID or a window for a delayed activation.
    armingID: Schema.optionalKey(Schema.String), armingUntil: Schema.optionalKey(Schema.Number),
    // A later passive read restricts which activation may confirm the launch.
    observedID: Schema.optionalKey(Schema.String),
    // The first observation can overtake queued creation events.
    readback: Schema.optionalKey(Schema.Struct({
      sessionID: Schema.String, runID: Schema.String, boot: Schema.String,
      armingAt: Schema.Number, armingObjective: Schema.String, armingPreviousID: Schema.optionalKey(Schema.String),
      observedAt: Schema.Number, armingUntil: Schema.optionalKey(Schema.Number),
    })),
    // A status observation can identify the goal before its creation event arrives.
    creation: Schema.optionalKey(Schema.Struct({
      sessionID: Schema.String, runID: Schema.String, armingAt: Schema.Number, armingUntil: Schema.Number, armingObjective: Schema.String,
      release: Schema.optionalKey(Schema.Boolean),
    })),
    dispatchedAt: Schema.optionalKey(Schema.Number),
    activatedAt: Schema.optionalKey(Schema.Number),
    restartPending: Schema.optionalKey(Schema.Struct({
      queueID: Schema.String, sessionID: Schema.String, runID: Schema.String, pausedAt: Schema.Number,
    })),
    blockedRestart: Schema.optionalKey(Schema.Union([
      Schema.Struct({ boot: Schema.String, sessionID: Schema.String, runID: Schema.String, pausedAt: Schema.Number }),
      Schema.Struct({ sessionID: Schema.String, runID: Schema.String, armingAt: Schema.Number, armingObjective: Schema.String }),
    ])),
    issued: Schema.optionalKey(Schema.Boolean),
    // A queued launch can identify the suspended opening without authorizing native control.
    openingOnly: Schema.optionalKey(Schema.Boolean),
    childResult: Schema.optionalKey(Schema.String),
    childWait: Schema.optionalKey(Schema.Struct({
      sessionID: Schema.String, runID: Schema.String, pausedAt: Schema.optionalKey(Schema.Number),
      pauseWindow: Schema.optionalKey(CommandWindow),
      interrupted: Schema.optionalKey(Schema.Boolean),
      queuedIn: Schema.optionalKey(Schema.String),
      resumeAt: Schema.optionalKey(Schema.Number),
      resumeWindow: Schema.optionalKey(Schema.Struct({
        ...CommandWindow.fields,
        restart: Schema.optionalKey(Schema.Struct({ boot: Schema.String, pausedAt: Schema.Number })),
      })),
    })),
  })),
  // A paused stop retains only unconfirmed interruptions. An empty list waits for descendants.
  pendingStopSessionIDs: Schema.optionalKey(Schema.Array(Schema.String)),
  pendingGoalClear: Schema.optionalKey(Schema.Union([
    Schema.Struct({ sessionID: Schema.String, goalID: Schema.String }),
    Schema.Struct({ sessionID: Schema.String, armingAt: Schema.Number, armingObjective: Schema.String }),
  ])),
})
export type MissionDocV3 = typeof StoredMission.Type

export function beforeFirstPass(doc: MissionDocV3) {
  return doc.launches === undefined ? !doc.runs.some(run => run.status !== "skipped") : doc.launches === 0
}

/** A completed command can follow the active coordinator in stored history. */
export function activeRun(doc: MissionDocV3): MissionRunV3 | undefined {
  for (let i = doc.runs.length - 1; i >= 0; i--) {
    if (doc.runs[i]!.status === "running") return doc.runs[i]
  }
  return undefined
}

/** A command can append its result after a newer admission. Keep receipt
 * order as the tie-breaker for launches within the same millisecond. */
export function lastAdmittedRun(doc: MissionDocV3): MissionRunV3 | undefined {
  let latest: MissionRunV3 | undefined
  for (const run of doc.runs) {
    if (run.status !== "skipped" && (!latest || run.startedAt >= latest.startedAt)) latest = run
  }
  return latest
}

export function isCommandRun(doc: MissionDocV3, run: MissionRunV3): boolean {
  return Boolean(run.shell || (run.trigger === "schedule" && doc.schedules.some(s => s.id === run.scheduleID && s.kind === "shell")))
}

/** Closing admitted run of a settled Mission (`completed`/`failed`).
 * Respects `reportedRunID` and completion order (`endedAt`) so an overlapping shell
 * command never displaces the coordinator pass that actually closed the Mission. */
function closingTerminalRun(doc: MissionDocV3): MissionRunV3 | undefined {
  const reported = doc.reportedRunID ? doc.runs.find(r => r.id === doc.reportedRunID && r.status !== "skipped") : undefined
  let latest: MissionRunV3 | undefined
  for (const run of doc.runs) {
    if (run.status === "skipped") continue
    if (!latest) { latest = run; continue }
    const runEnd = run.endedAt ?? run.startedAt
    const latestEnd = latest.endedAt ?? latest.startedAt
    if (runEnd > latestEnd) { latest = run; continue }
    if (runEnd < latestEnd) continue
    if (run.id === doc.reportedRunID) { latest = run; continue }
    if (latest.id === doc.reportedRunID) continue
    const runCmd = isCommandRun(doc, run) || (run.trigger === "schedule" && latest.trigger !== "schedule")
    const latestCmd = isCommandRun(doc, latest) || (latest.trigger === "schedule" && run.trigger !== "schedule")
    if (runCmd !== latestCmd) { if (!runCmd) latest = run; continue }
    if (run.startedAt >= latest.startedAt) latest = run
  }
  if (reported && latest && latest !== reported && (isCommandRun(doc, latest) || latest.trigger === "schedule")) {
    const repEnd = reported.endedAt ?? reported.startedAt
    if (latest.startedAt <= repEnd) return reported
  }
  return latest
}

/** Terminal pass conclusion when a Mission is settled (`completed`/`failed`) and its
 * closing admitted pass agrees with that status. */
export function terminalPass(doc: MissionDocV3): {
  readonly status: "completed" | "failed"
  readonly summary: string | undefined
  readonly endedAt?: number
} | undefined {
  if ((doc.status !== "completed" && doc.status !== "failed") || beforeFirstPass(doc) || activeRun(doc)) return
  const closing = closingTerminalRun(doc)
  if (!closing || closing.status !== doc.status) return
  return { status: doc.status, summary: closing.summary, endedAt: closing.endedAt }
}

/** Terminal pass summary when a settled Mission's own `summary` was polluted
 * by an out-of-pass non-final Mission report after its closing pass. */
export function terminalSummaryDrift(doc: MissionDocV3): string | undefined {
  const terminal = terminalPass(doc)
  if (!terminal || terminal.summary === undefined || terminal.endedAt === undefined
    || doc.summary === undefined || doc.summary === terminal.summary) return undefined
  const polluted = doc.reports.some(r =>
    r.nodeKey === undefined
    && (r.outcome === "progress" || r.outcome === "blocked")
    && r.summary === doc.summary
    && r.createdAt >= terminal.endedAt!,
  )
  return polluted ? terminal.summary : undefined
}

/** Terminal conclusion of a child Mission's real pass for its parent link,
 * derived only from the matching closing run rather than a possibly stale `child.summary`. */
export function terminalChildLink(child: MissionDocV3): {
  readonly status: "completed" | "failed"
  readonly summary: string | undefined
  readonly endedAt?: number
} | undefined {
  const terminal = terminalPass(child)
  if (!terminal) return
  return { status: terminal.status, summary: child.autoReport ? terminal.summary : undefined, endedAt: terminal.endedAt }
}

/** Aligns an open (non-terminal) parent sub-Mission link with a child's terminal pass.
 * Already-settled links (`completed`/`failed`/`cancelled`) are preserved untouched. */
export function applyTerminalLink(
  node: MissionSubMissionNodeV3,
  terminal: { readonly status: "completed" | "failed"; readonly summary: string | undefined; readonly endedAt?: number },
): MissionSubMissionNodeV3 | undefined {
  if (node.status === "completed" || node.status === "failed" || node.status === "cancelled") return undefined
  const { summary: _, ...rest } = node
  return {
    ...rest,
    status: terminal.status,
    ...(terminal.summary !== undefined ? { summary: terminal.summary } : {}),
    ...(terminal.endedAt !== undefined ? { updatedAt: terminal.endedAt } : {}),
  }
}

export function passID(doc: MissionDocV3) {
  return (activeRun(doc) ?? doc.runs.at(-1))?.id
}

export function matchesDeferredTick(doc: MissionDocV3, rule: MissionScheduleV3, tick: DeferredTick) {
  return doc.status === "idle" && !doc.pendingStopSessionIDs && doc.sessionID === tick.sessionID
    && doc.runs.at(-1)?.id === tick.lastRunID && rule.id === tick.scheduleID && rule.enabled && rule.trigger.type === "at"
    && rule.lastOutcome === "waiting" && rule.lastTickAt === tick.receivedAt && tickRuleKey(rule) === tick.ruleKey
}

/** Revoke the decision in the same write as a pause, replacement or competing
 * pass. Keep the consumed deadline even if an edit later restores the rule. */
export function pruneDeferredTicks(doc: MissionDocV3): MissionDocV3 {
  if (!doc.deferredTicks) return doc
  const { deferredTicks, ...rest } = doc
  const retained: DeferredTick[] = []
  const schedules = doc.schedules.map(rule => {
    const tick = deferredTicks.find(t => t.scheduleID === rule.id)
    if (!tick || rule.lastOutcome !== "waiting" || rule.lastTickAt !== tick.receivedAt) return rule
    if (!matchesDeferredTick(doc, rule, tick)) return { ...rule, lastOutcome: "skipped" as const }
    retained.push(tick)
    return rule
  })
  return { ...rest, schedules, ...(retained.length ? { deferredTicks: retained } : {}) }
}

export function stopPending(doc: MissionDocV3): boolean {
  return doc.status === "paused" && doc.pendingStopSessionIDs !== undefined
}

/** Interruption targets belong to storage, including when a tool returns a Mission directly. */
export function publicMission(doc: MissionDocV3) {
  const { pendingStopSessionIDs: _, pendingGoalClear: _clear, pendingInstruction: _instruction, acknowledgedOpeningID: _ack, deferredTicks: _ticks,
    workerOrder: _order, workerExecution: _execution, calendarSuspended: _calendar, calendarPass: _pass, uncountedPassTasks: _uncounted,
    nativeParentSessionID: _parent, adoptedMarkerID: _marker, coordinatorReportID: _report, reportedRunID: _run, ...mission } = doc
  mission.schedules = mission.schedules.map(({ generation: _, ...schedule }) => schedule)
  if (mission.autonomy) {
    const { openingSince: _opening, sharedBusyAt: _shared, usageKeys: _usageKeys, ...autonomy } = mission.autonomy
    mission.autonomy = autonomy
  }
  if (mission.goal) {
    const { armingObjective: _objective, armingPreviousID: _previous, armingID: _arming, armingUntil: _until, observedID: _observed,
      creation: _creation, readback: _readback, dispatchedAt: _dispatch, activatedAt: _active,
      issued: _issued, openingOnly: _opening, childWait: _wait, childResult: _result,
      restartPending: _pending, blockedRestart: _blocked, ...goal } = mission.goal
    mission.goal = goal
  }
  return stopPending(doc) ? { ...mission, stopPending: true } : mission
}

export const MissionTreeRollupSchema = Schema.Struct({
  missionID: Schema.String, totalMissions: Schema.Number, activeMissions: Schema.Number,
  idleMissions: Schema.Number, pausedMissions: Schema.Number, completedMissions: Schema.Number,
  failedMissions: Schema.Number, totalTasks: Schema.Number, runningTasks: Schema.Number,
  blockedTasks: Schema.Number, completedTasks: Schema.Number, failedTasks: Schema.Number,
  scheduledCount: Schema.Number,
})
export type MissionTreeRollup = typeof MissionTreeRollupSchema.Type

export const decodeMissionDoc = Schema.decodeUnknownSync(StoredMission)
export const decodeMissionDocOption = Schema.decodeUnknownOption(StoredMission)
export const encodeMissionDoc = Schema.encodeSync(StoredMission)

export function stableToken(value: string, length = 24): string {
  return createHash("sha256").update(value).digest("hex").slice(0, length)
}

export function projectTokenFor(projectID: string, projectCanonical: string): string {
  return stableToken(`${projectID}\0${projectCanonical}`, 24)
}

/** OpenCode up to 2.4 gave every folder without a Git commit this project ID; later versions keep it on older records. */
export const GLOBAL_PROJECT_ID = "global"

/**
 * Whether a session or Automation owned by `ownerID` in `directory` belongs to this project: its own ID, or `global`
 * inside this project's folder (never another folder's `global` records).
 */
export function ownedByProject(ownerID: string | undefined, directory: string | undefined, projectID: string, projectCanonical: string): boolean {
  if (!ownerID) return false
  if (ownerID !== GLOBAL_PROJECT_ID) return ownerID === projectID
  if (!directory) return false
  const relative = path.relative(projectCanonical, directory)
  return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative))
}

export function missionDocKey(projectToken: string, missionID: string): string {
  return `${MISSION_V3_STORAGE_PREFIX}/${projectToken}/${missionID}`
}

export function missionProjectPrefix(projectToken: string): string {
  return `${MISSION_V3_STORAGE_PREFIX}/${projectToken}/`
}

export function missionMigratedKey(projectToken: string): string {
  return `${MISSION_V3_STORAGE_PREFIX}/${projectToken}/_migrated`
}

export function makeId(prefix: "msn" | "nod" | "sch" | "run" | "rpt"): string {
  return `${prefix}_${Date.now().toString(36)}${randomBytes(6).toString("hex")}`
}

export function isTerminalMissionStatus(status: MissionStatus): boolean {
  return status === "completed" || status === "failed" || status === "stopped"
}

export function isLiveMissionStatus(status: MissionStatus): boolean {
  return status === "running" || status === "idle" || status === "paused"
}

export function trimText(value: string, max: number): string {
  const trimmed = value.trim()
  return trimmed.length <= max ? trimmed : `${trimmed.slice(0, Math.max(1, max - 1)).trimEnd()}…`
}

export function stripUndefined<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

export function validateMissionDocInvariants(doc: MissionDocV3): void {
  if (!doc.id || doc.id.startsWith("_")) throw new Error("Mission id must be non-empty and cannot start with '_'")
  if (!doc.title.trim()) throw new Error("Mission title cannot be empty")
  if (!doc.objective.trim()) throw new Error("Mission objective cannot be empty")
  if (doc.parentID === doc.id) throw new Error("Mission cannot be its own parent")
  if (doc.parentID === null && doc.rootID !== doc.id) throw new Error("Root mission rootID must match id")
  if (doc.nodes.length > MISSION_MAX_NODES) throw new Error(`Mission exceeds ${MISSION_MAX_NODES} nodes`)
  if (doc.schedules.length > MISSION_MAX_SCHEDULES) throw new Error(`Mission exceeds ${MISSION_MAX_SCHEDULES} schedules`)
  if (!Number.isInteger(doc.revision) || doc.revision < 1) throw new Error("Mission revision must be a positive integer")
  if (doc.autonomy) {
    const { tokens, cost, tokenBudget, budgetBase } = doc.autonomy
    if (!Number.isFinite(tokens) || tokens < 0) throw new Error("Mission autonomy tokens must be a non-negative finite number")
    if (!Number.isFinite(cost) || cost < 0) throw new Error("Mission autonomy cost must be a non-negative finite number")
    if (tokenBudget !== undefined && (!Number.isSafeInteger(tokenBudget) || tokenBudget <= 0)) {
      throw new Error("Mission autonomy tokenBudget must be a positive safe integer")
    }
    if (budgetBase !== undefined && (!Number.isFinite(budgetBase) || budgetBase < 0)) {
      throw new Error("Mission autonomy budgetBase must be a non-negative finite number")
    }
  }
  const keys = new Set<string>()
  for (const node of doc.nodes) {
    if (!node.key.trim()) throw new Error("Mission node key cannot be empty")
    if (keys.has(node.key)) throw new Error(`Duplicate mission node key: ${node.key}`)
    keys.add(node.key)
  }
  const scheduleIds = new Set<string>()
  for (const schedule of doc.schedules) {
    if (!schedule.id.trim()) throw new Error("Mission schedule id cannot be empty")
    if (scheduleIds.has(schedule.id)) throw new Error(`Duplicate schedule id: ${schedule.id}`)
    scheduleIds.add(schedule.id)
  }
}
