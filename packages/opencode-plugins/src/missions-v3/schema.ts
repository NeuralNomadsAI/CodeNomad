import { createHash, randomBytes } from "node:crypto"
import path from "node:path"
import { Schema } from "effect"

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
export type MissionScheduleV3 = typeof MissionScheduleV3Schema.Type

export const MissionRunV3Schema = Schema.Struct({
  id: Schema.String,
  trigger: Schema.Literals(["manual", "schedule", "parent", "resume"]),
  scheduleID: Schema.optionalKey(Schema.String),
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
export type Autonomy = typeof AutonomySchema.Type

export const MissionDocV3Schema = Schema.Struct({
  version: Schema.Literal(MISSION_V3_VERSION),
  id: Schema.String, projectID: Schema.String, projectCanonical: Schema.String,
  parentID: Schema.NullOr(Schema.String), rootID: Schema.String,
  title: Schema.String, objective: Schema.String, notes: Schema.optionalKey(Schema.String),
  template: MissionTemplateIdSchema, status: MissionStatusSchema,
  profiles: Schema.optionalKey(MissionProfilesV3Schema),
  sessionID: Schema.optionalKey(Schema.String), autoReport: Schema.Boolean,
  migrationCalendarDirectory: Schema.optionalKey(Schema.String),
  nodes: Schema.Array(MissionNodeV3Schema), schedules: Schema.Array(MissionScheduleV3Schema),
  runs: Schema.Array(MissionRunV3Schema), reports: Schema.Array(MissionReportV3Schema),
  goal: Schema.optionalKey(MissionGoalStateV3Schema), summary: Schema.optionalKey(Schema.String),
  autonomy: Schema.optionalKey(AutonomySchema),
  revision: Schema.Number, createdAt: Schema.Number, updatedAt: Schema.Number,
})
export type MissionDocV3 = typeof MissionDocV3Schema.Type

export const MissionTreeRollupSchema = Schema.Struct({
  missionID: Schema.String, totalMissions: Schema.Number, activeMissions: Schema.Number,
  idleMissions: Schema.Number, pausedMissions: Schema.Number, completedMissions: Schema.Number,
  failedMissions: Schema.Number, totalTasks: Schema.Number, runningTasks: Schema.Number,
  blockedTasks: Schema.Number, completedTasks: Schema.Number, failedTasks: Schema.Number,
  scheduledCount: Schema.Number,
})
export type MissionTreeRollup = typeof MissionTreeRollupSchema.Type

export const decodeMissionDoc = Schema.decodeUnknownSync(MissionDocV3Schema)
export const decodeMissionDocOption = Schema.decodeUnknownOption(MissionDocV3Schema)
export const encodeMissionDoc = Schema.encodeSync(MissionDocV3Schema)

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
