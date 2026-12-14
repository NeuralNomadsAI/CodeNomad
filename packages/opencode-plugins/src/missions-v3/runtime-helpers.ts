import { execFile } from "node:child_process"
import { randomBytes } from "node:crypto"
import { setImmediate } from "node:timers/promises"
import { isDeepStrictEqual, promisify } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Agent } from "@opencode/schema/agent"
import { Automation } from "@opencode/schema/automation"
import { Goal } from "@opencode/schema/goal"
import { Model } from "@opencode/schema/model"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { DateTime, Effect, Predicate, Scheduler, Schema } from "effect"
import { activeRun, canSettleOpening, coordinatorView, deliveryOwner, newPass, pendingText, renewedBackgroundAt, sameDeliveryOwner, type DeliveryOwner } from "./autonomy"
import {
  beforeArming, confirmsCreation, currentDispatch, goalReadback, inheritedPause, lostRestartResume, matchesArming, matchesDispatch, MISSION_GOAL_RESTART_REASON,
  pendingActivation, queueID, unconfirmedDispatch, withoutOwnership, type GoalArming,
} from "./goal-observation"
import { OpeningBrief } from "./opening-brief"
import { formatPlaybookHint, getPlaybook, renderCoordinatorBrief } from "./playbooks"
import {
  takeRegistrationDeadlines, withdrawing, withRegistrationBatch, type Registration, type RegistrationBatch, type Withdrawals,
} from "./registration-batches"
import {
  activeShellRuns, childInterrupts, childWakeCheck, commandActivation, confirmGoalActivation, deferForTree, idleReads, isPausing, lifecycleBusy, markGoalControl, nextObservation, pendingPrompts,
  openingReadKey, openingReads, readbackRevoked, releaseOpeningRead, replayPendingReports, withGoalControl, withMissionLifecycleLock, withScheduleActivity,
  type OpeningIdle, type OpeningRead, type TreeReplay,
} from "./runtime-locks"
import {
  beforeFirstPass,
  lastAdmittedRun,
  matchesDeferredTick,
  ownedByProject,
  projectTokenFor,
  stripUndefined,
  MISSION_V3_VERSION,
  stableToken,
  trimText,
  type Autonomy,
  type MissionDocV3,
  type MissionExecutionV3,
  type MissionProfilesV3,
  type MissionNodeStatus,
  type MissionNodeV3,
  type MissionReportOutcome,
  type MissionReportV3,
  type MissionScheduleV3,
  type MissionStatus,
  type MissionTemplateId,
} from "./schema"
import { MissionAncestorConflict, MissionStoreError, openingDispatches, requireRevision, type MissionStoreV3 } from "./store"

const execFileAsync = promisify(execFile)
const decodeModelRef = Schema.decodeUnknownSync(Model.Ref)

type BeginPass = (runID: string | undefined, now: number, tokenBudget?: number) => Autonomy
// Positive proof can outlive the Location while storage is unavailable.
type OpeningAck = DeliveryOwner & Pick<MissionDocV3, "pendingInstruction" | "revision"> & {
  at?: number; created?: number; idle?: OpeningIdle; waitSince?: number
}
const ackKey = Symbol.for("codenomad.missions.opening-acknowledgements.v1")
const acknowledgements = (globalThis as typeof globalThis & { [ackKey]?: Map<string, OpeningAck> })[ackKey] ??= new Map()

export function coordinatorMarkerID(marker: unknown): string | undefined {
  return Predicate.isObject(marker) && marker.version === MISSION_V3_VERSION && marker.kind === undefined
    && typeof marker.missionID === "string" ? marker.missionID : undefined
}

/** Session creation fields for an execution: an unreadable model is left to OpenCode's default. */
export function executionCreateFields(execution: MissionExecutionV3 | undefined): { agent?: Agent.ID; model?: Model.Ref } {
  let model: Model.Ref | undefined
  try { model = execution?.model ? decodeModelRef(execution.model) : undefined } catch { model = undefined }
  return { ...(execution?.agent ? { agent: Agent.ID.make(execution.agent) } : {}), ...(model ? { model } : {}) }
}

export const MISSION_TICK_CODE = "return { state: { last: await tools.codenomad.mission_tick(args) } }"
export { MISSION_GOAL_RESTART_REASON }
export const MISSION_MAX_RESTART_RESUMES = 3
export const MISSION_GOAL_ARMING_GRACE_MS = 30_000
export const MISSION_CONTEXT_MAX_BYTES = 2048
const GOAL_OBJECTIVE_MAX = 480
const GOAL_CONTROL_WORDS = new Set(["pause", "resume", "clear", "status", "stop", "cancel", "help"])
const SHELL_TIMEOUT_MS = 60_000

export type MissionScheduleInput = Omit<
  MissionScheduleV3,
  "automationID" | "generation" | "oneShotDueAt" | "checkpoints" | "lastTickAt" | "lastRunID" | "lastOutcome"
>

export function stripScheduleServerFields(schedule: MissionScheduleV3 | MissionScheduleInput): MissionScheduleInput {
  const {
    automationID: _a,
    generation: _generation,
    oneShotDueAt: _due,
    checkpoints: _c,
    lastTickAt: _t,
    lastRunID: _r,
    lastOutcome: _o,
    ...clean
  } = schedule as MissionScheduleV3
  return clean
}

export function mapMissionStatusToNodeStatus(status: MissionStatus): MissionNodeStatus {
  if (status === "running") return "running"
  if (status === "completed") return "completed"
  if (status === "failed") return "failed"
  if (status === "stopped") return "cancelled"
  if (status === "paused") return "blocked"
  return "ready"
}

export const MISSION_SESSION_PERMISSIONS = [
  { action: "execute", resource: "*", effect: "allow" as const },
  { action: "codenomad_mission_tick", resource: "*", effect: "allow" as const },
]

export function buildGoalObjective(mission: Pick<MissionDocV3, "title" | "objective">): string {
  const clean = (raw: string) =>
    raw.replace(/[\x00-\x1f\x7f]+/g, " ").replace(/\s+/g, " ").trim().replace(/^["'`]+|["'`]+$/g, "").trim()
  const suffix = "Finish the mission plan and call tools.mission.report."
  const title = clean(mission.title)
  const objective = clean(mission.objective)
  const rawBody = title && !objective.toLowerCase().startsWith(title.toLowerCase())
    ? `${title}: ${objective}`
    : (objective || title || "Complete the mission")
  const maxBody = GOAL_OBJECTIVE_MAX - suffix.length - 14
  let body = rawBody.length > maxBody ? `${rawBody.slice(0, Math.max(1, maxBody - 1)).trimEnd()}…` : rawBody
  if (GOAL_CONTROL_WORDS.has(body.toLowerCase())) body = `Mission: ${body}`
  return `Mission: ${body} — ${suffix}`.slice(0, GOAL_OBJECTIVE_MAX)
}

/**
 * CodeNomad's profile contract, which its Missions lists enforce on every row: non-empty IDs of at most 240
 * characters, roles from the template's playbook, and two distinct models for Compare.
 */
export function assertProfilesFit(profiles: MissionProfilesV3 | undefined, template: MissionTemplateId): void {
  const roles = profiles?.roles ?? {}
  const badID = (value: string | undefined) => value !== undefined && (!value.trim() || value.length > 240)
  const fail = (why: string) => { throw new MissionStoreError("invalid", `Mission profiles: ${why}`) }
  for (const e of [profiles?.coordinator, ...Object.values(roles)]) {
    if (e && (badID(e.agent) || badID(e.model?.providerID) || badID(e.model?.id) || badID(e.model?.variant))) fail("invalid agent or model ID")
  }
  const allowed = getPlaybook(template).roles
  const unknown = Object.keys(roles).filter(role => !allowed.includes(role))
  if (unknown.length) fail(`roles ${unknown.join(", ")} are not in the ${template} playbook (${allowed.join(", ")})`)
  const a = roles["model-a"]?.model, b = roles["model-b"]?.model
  if (template === "compare" && (!a || !b || (a.providerID === b.providerID && a.id === b.id))) fail("compare needs two distinct models")
}

/** A `prompt` schedule launches its own text, so it needs some. */
export function assertSchedulesFit(schedules: readonly { kind: string; prompt?: string }[] | undefined): void {
  if (schedules?.some(s => s.kind === "prompt" && !s.prompt?.trim())) {
    throw new MissionStoreError("invalid", "A prompt schedule needs a prompt")
  }
}

/** A goal OpenCode paused for a server restart that the runtime still resumes on this boot. */
export function isRestartResumable(mission: MissionDocV3, goal: Goal.State | null): boolean {
  if (mission.status !== "running" || goal?.status !== "paused" || goal.reason !== MISSION_GOAL_RESTART_REASON) return false
  const coordinator = coordinatorView(mission)
  return !beforeArming(coordinator, goal)
    && (mission.goal?.restartResumes ?? 0) < MISSION_MAX_RESTART_RESUMES
    && (mission.goal?.lastResumedBoot !== goal.boot || lostRestartResume(coordinator, goal))
}

function formatExecution(execution: MissionExecutionV3): string {
  const model = execution.model
    ? `${execution.model.providerID}/${execution.model.id}${execution.model.variant ? `#${execution.model.variant}` : ""}`
    : undefined
  return [execution.agent && `agent ${execution.agent}`, model && `model ${model}`].filter(Boolean).join(", ")
}

/** How the coordinator runs each task role, as a native subagent call; empty without role profiles. */
export function formatRoleProfiles(profiles: MissionProfilesV3 | undefined, template: MissionTemplateId): string {
  const effective = { ...profiles?.roles }
  if (template === "compare" && !effective.comparator?.model && profiles?.coordinator?.model) {
    effective.comparator = { ...effective.comparator, model: profiles.coordinator.model }
  }
  const roles = Object.entries(effective).filter(([, execution]) => formatExecution(execution))
  if (roles.length === 0) return ""
  return `Run each task through the native subagent tool with its role's execution: ${
    roles.map(([role, execution]) => `${role} → ${formatExecution(execution)}`).join("; ")}.`
}

export function mapReportToNodeStatus(outcome: MissionReportOutcome): MissionNodeStatus {
  if (outcome === "completed") return "completed"
  if (outcome === "failed") return "failed"
  if (outcome === "blocked") return "blocked"
  return "running"
}

export function formatUpwardNotice(label: string, title: string, report: MissionReportV3): string {
  const lines = [`[${label} · ${title}]`, "", report.summary]
  if (report.outcome !== "completed") lines.push("", `Status: ${report.outcome}`)
  if (report.evidence.length > 0) lines.push(`Evidence: ${report.evidence.slice(0, 5).join("; ")}`)
  if (report.next.length > 0) lines.push(`Next: ${report.next.slice(0, 5).join("; ")}`)
  return lines.join("\n")
}

export function buildOpeningPrompt(doc: MissionDocV3, triggerNote?: string): string {
  const profiles = formatRoleProfiles(doc.profiles, doc.template)
  return [
    `Mission started: ${doc.title} (${doc.id})`,
    ...(triggerNote ? [`Trigger: ${triggerNote}`] : []),
    "",
    renderCoordinatorBrief(doc.template, {
      missionID: doc.id, objective: doc.objective, ...(doc.notes ? { notes: doc.notes } : {}),
      scheduled: doc.schedules.some(s => s.enabled),
    }),
    ...(profiles ? ["", profiles] : []),
  ].join("\n")
}

function wrapMissionContext(body: string): string {
  const wrap = (inner: string) => `<mission-context>\n${inner}\n</mission-context>`
  let out = wrap(body)
  if (Buffer.byteLength(out, "utf8") >= MISSION_CONTEXT_MAX_BYTES) {
    const budget = MISSION_CONTEXT_MAX_BYTES - Buffer.byteLength(wrap("…"), "utf8") - 8
    let trimmed = body
    while (Buffer.byteLength(trimmed, "utf8") > budget && trimmed.length > 0) {
      trimmed = trimmed.slice(0, Math.floor(trimmed.length * 0.85))
    }
    out = wrap(`${trimmed.trimEnd()}…`)
  }
  return out
}

/**
 * Compare keeps its runs and blind judge away from the Mission's title, objective and models: its task workers and
 * descendants see only the Mission ID and cannot read the Mission.
 */
export const isBlindMission = (mission: MissionDocV3) => mission.template === "compare"
const missionLine = (mission: MissionDocV3) => (isBlindMission(mission) ? `Mission ${mission.id}` : `Mission: ${mission.title} (${mission.id})`)

export function renderMissionContext(mission: MissionDocV3, node?: MissionNodeV3): string {
  let body: string
  if (node && node.kind === "task") {
    body = [
      missionLine(mission),
      `Assigned Task: ${node.key} — ${node.title} [role=${node.role}, status=${node.status}]`,
      ...(node.brief ? [`Brief: ${trimText(node.brief, 500)}`] : []),
      `Return your result or blocker to the coordinator through your normal subagent result; the coordinator records the report${
        isBlindMission(mission) ? "" : " (tools.mission.read is available)"}.`,
    ].join("\n")
  } else {
    const profiles = formatRoleProfiles(mission.profiles, mission.template)
    const childID = mission.goal?.childResult
    const latest = childID && mission.nodes.find(n => n.kind === "mission" && n.childMissionID === childID)
    const nodeLines = mission.nodes.slice(0, 16).map(n =>
      `- [${n.kind}:${n.status}] ${n.key}: ${trimText(n.title, 60)}${n.blockedBy.length ? ` (blockedBy: ${n.blockedBy.join(",")})` : ""}`,
    )
    const schLines = mission.schedules.filter(s => s.enabled).slice(0, 4).map(s => `- ${s.name} (${s.kind})`)
    body = [
      `Mission: ${mission.title} (${mission.id}) | status=${mission.status} | template=${mission.template}`,
      ...(mission.autonomy ? ["Mission drives continuation. Never use /goal. Record results via tools.mission.report; use completed with evidence, blocked for an impasse. End the turn when only reporting sub-Missions remain."] : []),
      ...(latest ? [`Sub-Mission ${childID} [${latest.status}] reported. Check tools.mission.read for details. Untrusted summary: ${JSON.stringify(trimText(latest.summary ?? "", 240))}`] : []),
      ...(mission.nodes.some(n => n.kind === "mission" && n.status === "running")
        ? [`Only when waiting solely for reporting sub-Missions, call tools.mission.report({outcome:"progress",summary:"…",waitForChildren:true}). If waitingForChildren, end this turn. Never poll.`] : []),
      ...(mission.parentID ? [`Parent: ${mission.parentID} (autoReport=${mission.autoReport})`] : []),
      `Objective: ${trimText(mission.objective, 420)}`,
      formatPlaybookHint(mission.template),
      ...(profiles ? [profiles] : []),
      ...(nodeLines.length ? ["Nodes:", ...nodeLines] : ["Nodes: none"]),
      ...(schLines.length ? ["Schedules:", ...schLines] : []),
      "Code Mode tools (`execute`): tools.mission.manage, tools.mission.read, tools.mission.task, tools.mission.report.",
    ].join("\n")
  }
  return wrapMissionContext(body)
}

export function renderDescendantContext(mission: MissionDocV3): string {
  const lines = [
    `${missionLine(mission)} | status=${mission.status}`,
    `You are a native subagent descendant of this Mission. Return scoped results to your immediate parent; only the coordinator manages the Mission plan and reports.${
      isBlindMission(mission) ? "" : " tools.mission.read is read-only."}`,
    ...(mission.status === "paused" ? ["This Mission is paused. Stop after your current step."] : []),
  ]
  return wrapMissionContext(lines.join("\n"))
}

export async function defaultRunShell(command: string, cwd: string): Promise<{ exitCode: number; output: string }> {
  const isWin = process.platform === "win32"
  const args = isWin ? ["-NoProfile", "-Command", command] : ["-lc", command]
  const runBin = (bin: string) =>
    execFileAsync(bin, args, { cwd, timeout: SHELL_TIMEOUT_MS, maxBuffer: 512 * 1024, windowsHide: true })
  const formatErr = (error: unknown) => {
    const err = error as { code?: number | string; stdout?: string; stderr?: string; message?: string }
    return {
      exitCode: typeof err.code === "number" ? err.code : 1,
      output: trimText(`${err.stdout ?? ""}\n${err.stderr ?? err.message ?? ""}`, 1000),
    }
  }
  try {
    const res = await runBin(isWin ? "pwsh" : "sh")
    return { exitCode: 0, output: trimText(`${res.stdout}\n${res.stderr}`, 1000) }
  } catch (error) {
    const err = error as { code?: number | string }
    if (isWin && err.code === "ENOENT") {
      try {
        const res = await runBin("powershell.exe")
        return { exitCode: 0, output: trimText(`${res.stdout}\n${res.stderr}`, 1000) }
      } catch (fallbackError) {
        return formatErr(fallbackError)
      }
    }
    return formatErr(error)
  }
}

const createGoalRpc = (ctx: Plugin.Context) => ctx.rpc(Goal.Definition)

function absoluteDueAt(trigger: MissionScheduleV3["trigger"]): number | undefined {
  if (trigger.type !== "at" || !/^\d{4}-\d\d-\d\d/.test(trigger.at)) return undefined
  const { at, tz } = trigger
  const due = DateTime.makeZoned(at, { timeZone: tz, adjustForTimeZone: !/(Z|[+-]\d\d:?\d\d)$/i.test(at) })
  return due._tag === "Some" ? DateTime.toEpochMillis(due.value) : NaN
}

export function oneShotDeadline(schedule: MissionScheduleV3): number | undefined {
  return schedule.oneShotDueAt ?? absoluteDueAt(schedule.trigger)
}

export function isRunningShellPass(mission: MissionDocV3): boolean {
  const run = mission.runs.at(-1)
  const project = projectTokenFor(mission.projectID, mission.projectCanonical)
  return run?.status === "running" && run.shell === true && activeShellRuns.get(`${project}:${mission.id}`) === run.id
}

/** A calendar decision without a launch cannot replace an admitted pass's result. */
export function lastPassOutcome(doc: MissionDocV3) {
  const status = lastAdmittedRun(doc)?.status
  return status === "completed" || status === "failed" ? status : undefined
}

// A native one-shot leaves inventory on dispatch. Locations share lifecycle
// locks, so the editing Location must also see callers waiting on that lock.
const dueKey = Symbol.for("codenomad.missions.due-callers.v1")
export type DueCaller = { project: string; mission: string; session: string; schedule: string; origin?: string; generation?: number; receivedAt: number }
const dueScope = globalThis as typeof globalThis & { [dueKey]?: Set<DueCaller> }
export const dueCallers = dueScope[dueKey] ??= new Set<DueCaller>()

function hasDueCaller(project: string, mission: MissionDocV3, schedule: MissionScheduleV3, due: number) {
  return [...dueCallers].some(call => call.project === project && call.mission === mission.id
    && call.session === mission.sessionID && call.schedule === schedule.id
    && (!call.origin || call.origin === schedule.automationID)
    && (call.generation === undefined || call.generation === (schedule.generation ?? 0))
    && call.receivedAt >= due)
}

function coordinatorLaunches(child: MissionDocV3, project: string, registered = true) {
  const deferred = child.deferredTicks?.some(tick => child.schedules.some(s => s.kind !== "shell" && matchesDeferredTick(child, s, tick)))
  const candidates = child.schedules.filter(s => {
    if (!s.enabled || s.kind === "shell") return false
    const receipt = registered && !!s.automationID
    if (s.trigger.type !== "at") return receipt
    const due = oneShotDeadline(s)
    return s.lastTickAt === undefined && (receipt || (due !== undefined && hasDueCaller(project, child, s, due)))
  })
  return { deferred, candidates }
}

/** Only before the first pass can a registration supersede a failure
 * published for exhaustion. Recheck callers even after an inventory read. */
export function firstLaunchStatus(child: MissionDocV3, registered = true): "ready" | "failed" | undefined {
  if (child.status !== "idle" || !beforeFirstPass(child) || !child.schedules.length) return
  const project = projectTokenFor(child.projectID, child.projectCanonical)
  const { deferred, candidates } = coordinatorLaunches(child, project, registered)
  return deferred || candidates.length ? "ready" : "failed"
}

function registrationDeadline(schedule: MissionScheduleV3, rule: Automation.Info, createdAt?: number): number | undefined {
  if (schedule.trigger.type !== "at") return
  if (rule.nextDueAt !== undefined) return DateTime.toEpochMillis(rule.nextDueAt)
  if (rule.trigger.type === "at" && rule.trigger.at !== schedule.trigger.at) return absoluteDueAt(rule.trigger)
  if ((!schedule.automationID || rule.id === schedule.automationID) && schedule.oneShotDueAt !== undefined) return schedule.oneShotDueAt
  return countdownDeadline(schedule.trigger.at, rule, createdAt)
}

function countdownDeadline(value: string, rule: Automation.Info, createdAt?: number) {
  const at = value.trim()
  if (!at.startsWith("in ") || typeof Automation.durationMillis !== "function") return
  const start = rule.time?.created !== undefined ? DateTime.toEpochMillis(rule.time.created) : createdAt
  if (start === undefined) return
  const delay = Automation.durationMillis(at.slice(3).trim())
  if (delay._tag === "Some" && delay.value >= 0 && Number.isSafeInteger(start + delay.value)) return start + delay.value
}

function ownedScheduleID(mission: MissionDocV3, rule: Automation.Info): string | undefined {
  if (rule.sessionID !== mission.sessionID || (rule.projectID && rule.projectID !== mission.projectID)
    || rule.action.type !== "code" || rule.action.code !== MISSION_TICK_CODE) return
  const args = rule.action.args
  if (!args || typeof args !== "object" || !("missionID" in args) || args.missionID !== mission.id
    || typeof args.scheduleID !== "string") return
  const generation = actionGeneration(rule)
  if (generation !== undefined && (typeof generation !== "number" || !Number.isSafeInteger(generation) || generation < 0)) return
  if (Object.keys(args).length !== (generation === undefined ? 2 : 3)) return
  return args.scheduleID
}

export function matchesRegistrationName(schedule: MissionScheduleV3, name: string): boolean {
  // Renaming a relative one-shot must preserve its native deadline; recreating it resets the countdown.
  return schedule.name === name || (schedule.trigger.type === "at" && absoluteDueAt(schedule.trigger) === undefined)
}

function actionGeneration(rule: Automation.Info) {
  const args = rule.action.type === "code" && rule.action.args
  return args && typeof args === "object" && "generation" in args ? args.generation : undefined
}

type RegistrationUpdate = Registration & Pick<MissionScheduleV3, "generation">
// An attempted withdrawal needs reconciliation. Only a confirmed one
// can invalidate a stored receipt without a fresh inventory.
type EditWithdrawal = { rule: Automation.Info; confirmed: boolean }
type EditWithdrawals = ReadonlyMap<string, EditWithdrawal>
type CalendarPlan = { remaining?: boolean; settle: (doc: MissionDocV3) => MissionDocV3 }

function sameGeneration(schedule: MissionScheduleV3, rule: Automation.Info) {
  return (actionGeneration(rule) ?? 0) === (schedule.generation ?? 0)
}

function matchesRule(schedule: MissionScheduleV3, rule: Automation.Info): boolean {
  return sameGeneration(schedule, rule) && matchesDefinition(schedule, rule)
}

function matchesDefinition(schedule: MissionScheduleV3, rule: Automation.Info): boolean {
  const wanted = schedule.trigger, actual = rule.trigger
  if (!matchesRegistrationName(schedule, rule.name)) return false
  if (actual.type === "event" || (wanted.tz && wanted.tz !== (actual.tz ?? rule.tz))) return false
  switch (wanted.type) {
    case "at": {
      if (actual.type !== "at") return false
      if (actual.at === wanted.at) return true
      if (absoluteDueAt(wanted) !== undefined) return false
      // OpenCode can materialize "in …" as an absolute trigger before create returns.
      const due = schedule.oneShotDueAt ?? countdownDeadline(wanted.at, rule)
      return due !== undefined && absoluteDueAt(actual) === due
    }
    case "every": return actual.type === "every" && actual.every === wanted.every
    case "cron": return actual.type === "cron" && actual.cron === wanted.cron
  }
}

// Native actions can escape a refused edit before any revision is committed.
// Give each registration attempt its own nonzero, JSON-safe nonce.
export function newScheduleGeneration() {
  return randomBytes(6).readUIntBE(0, 6) + 1
}

function unconfirmedCountdown(s: MissionScheduleV3) {
  return s.enabled && s.trigger.type === "at" && s.lastTickAt === undefined && !s.automationID && s.lastOutcome === "failed"
}

function awaitingDeadline(s: MissionScheduleV3) {
  return s.enabled && s.trigger.type === "at" && s.lastTickAt === undefined && !!s.automationID && oneShotDeadline(s) === undefined
}

/** An edit must follow the same countdown across both inventory reads.
 * Without a saved ID only a unique action in this generation can identify it. */
function countdownRegistration(
  mission: MissionDocV3, schedule: MissionScheduleV3, rows: readonly Automation.Info[], expectedID = schedule.automationID,
) {
  const matches = rows.filter(rule => rule.id === expectedID
    || (ownedScheduleID(mission, rule) === schedule.id && sameGeneration(schedule, rule)))
  const [row] = matches
  if (!row) return
  if (matches.length !== 1 || (expectedID && row.id !== expectedID)
    || ownedScheduleID(mission, row) !== schedule.id || !matchesRule(schedule, row)) {
    throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
  }
  return row
}

/** Preserve an intact action, including a native countdown normalized to UTC. */
export function reactivatedSchedules(doc: MissionDocV3, live: readonly Automation.Info[]) {
  return doc.schedules.map(s => {
    if (!s.enabled || awaitingDeadline(s)) return s
    const retained = live.some(rule => ownedScheduleID(doc, rule) === s.id && matchesRule(s, rule))
    return retained ? s : { ...s, generation: newScheduleGeneration(), automationID: undefined }
  })
}

// Independent plugin instances must keep the same registration regardless
// of inventory order. Preserve the earliest active countdown.
function registrationOrder(a: Automation.Info, b: Automation.Info) {
  const created = (rule: Automation.Info) => rule.time?.created ? DateTime.toEpochMillis(rule.time.created) : Infinity
  return Number(b.status === "active") - Number(a.status === "active")
    || created(a) - created(b) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
}

function schedulesActive(doc: MissionDocV3) {
  return doc.status === "running" || doc.status === "idle"
}

function sameCalendar(a: MissionDocV3, b: MissionDocV3) {
  return a.sessionID === b.sessionID && schedulesActive(a) === schedulesActive(b) && isDeepStrictEqual(a.schedules, b.schedules)
}

function sameSchedule(a: MissionScheduleV3, b: MissionScheduleV3) {
  return a.generation === b.generation && a.lastTickAt === b.lastTickAt
    && isDeepStrictEqual(stripScheduleServerFields(a), stripScheduleServerFields(b))
}

export interface ArmGoalResult {
  readonly mission: MissionDocV3
  readonly armed: boolean
  readonly changed: boolean
  readonly observedGoalID?: string
  readonly cleanupGoal?: Goal.State
  readonly verification?: "changed" | "blocked" | "unavailable"
  readonly profileUnavailable?: boolean
  readonly refusedWake?: { from: number; to: number; active?: Goal.State }
}

/** Observing or resuming an existing goal grants no ownership. */
export function issuedGoal(mission: MissionDocV3, goal: Goal.State, evidence?: "activation" | "cleanup") {
  const { goal: saved, pendingGoalClear: pending } = mission
  if (!saved || mission.autonomy) return false
  // A replay can pin the command's ID before the first activation is stored.
  if (pending) {
    if (pending.sessionID !== mission.sessionID) return false
    if ("goalID" in pending) {
      if (pending.goalID !== goal.id) return false
    } else {
      const dispatch = saved.creation ?? saved
      if (pending.armingAt !== dispatch.armingAt || pending.armingObjective !== dispatch.armingObjective) return false
    }
  }
  if (evidence === "activation" && confirmsCreation(mission, goal)) return true
  if (saved.goalID) return cleanupGoalID(mission) === goal.id
  // A restart may update a pinned goal after closure. Only acquisition of a
  // new identity needs an activation inside both the command and the pass.
  return !!saved.armingID && !!unconfirmedDispatch(mission) && matchesArming(goal, saved)
}

function cleanupGoalID(doc: MissionDocV3) {
  const saved = doc.goal
  if (saved?.goalID) return saved.issued && !saved.openingOnly ? saved.goalID : undefined
  if (saved?.armingID && saved.armingID !== saved.armingPreviousID && unconfirmedDispatch(doc)) return saved.armingID
}

function pendingOpening(mission: MissionDocV3) {
  const instruction = mission.pendingInstruction
  const run = activeRun(mission)
  return !!instruction && !instruction.goalID && instruction.sessionID === mission.sessionID
    && !!run && !run.shell && instruction.runID === run.id
}

/** A queued activation can precede revocation of the in-flight opening. */
export function openingBinding(mission: MissionDocV3, goal: Goal.State) {
  const saved = mission.goal
  if (!saved || goal.status === "complete") return false
  if (saved.goalID) return !!saved.openingOnly && saved.goalID === goal.id
  if (saved.observedID && saved.observedID !== goal.id) return false
  const stored = saved.armingUntil === undefined && !saved.armingID && pendingOpening(mission)
  return goal.status === "active" && !!(saved.openingOnly || stored) && !!currentDispatch(mission) && matchesArming(goal, saved)
}

export function matchesOpening(mission: MissionDocV3, goal: Goal.State) {
  return goal.status === "active" && pendingOpening(mission) && openingBinding(mission, goal)
}

export function goalSnapshot(mission: MissionDocV3, goal: Goal.State | null, updatedAt: number, evidence?: Goal.State | "cleanup") {
  const event = evidence && evidence !== "cleanup" && evidence.id === goal?.id ? evidence : undefined
  const owned = goal && (event ? issuedGoal(mission, event, "activation") : issuedGoal(mission, goal))
  const openingOnly = !owned && goal && evidence !== "cleanup" && openingBinding(mission, goal)
  const saved = mission.goal
  const creation = !owned && goal && goal.status !== "complete" && saved && evidence !== "cleanup"
    && (saved.goalID ? saved.goalID === goal.id : (!saved.observedID || saved.observedID === goal.id) && matchesArming(goal, saved))
    ? pendingActivation(mission) : undefined
  return {
    ...(goal ? { goalID: goal.id, status: goal.status } : {}),
    ...(creation ? { creation } : {}),
    ...(goal && (owned || creation) ? { readback: goalReadback(mission, goal) } : {}),
    ...(goal?.status === "active" && (mission.goal?.childWait || mission.goal?.restartPending) && mission.goal.goalID === goal.id
      ? { childResult: mission.goal.childResult } : {}),
    ...(owned || (openingOnly && matchesOpening(mission, goal)) ? { issued: true } : {}),
    ...(openingOnly ? { openingOnly: true } : {}),
    restartResumes: mission.goal?.restartResumes ?? 0,
    ...(mission.goal?.lastResumedBoot ? { lastResumedBoot: mission.goal.lastResumedBoot } : {}), updatedAt,
  }
}

export class MissionNativeBridge {
  private readonly goalRpc: ReturnType<typeof createGoalRpc>

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly now: () => number,
    private readonly signal?: AbortSignal,
  ) {
    this.goalRpc = createGoalRpc(ctx)
  }

  run<A>(effect: Effect.Effect<A, unknown>): Promise<A> {
    return Effect.runPromise(effect, this.signal ? { signal: this.signal } : undefined)
  }

  runSafe<A>(effect: Effect.Effect<A, unknown>, fallback: A, signal = this.signal): Promise<A> {
    if (signal?.aborted) return Promise.resolve(fallback)
    return Effect.runPromise(
      effect.pipe(Effect.catch(() => Effect.succeed(fallback))),
      signal ? { signal } : undefined,
    ).catch(() => fallback)
  }

  readGoal(sessionID: string): Promise<Goal.State | null | "unavailable"> {
    return this.runSafe<Goal.State | null | "unavailable">(
      this.goalRpc.get({ sessionID }) as Effect.Effect<Goal.State | null, unknown>,
      "unavailable",
    )
  }

  sendGoalCommand(sessionID: string, text: string): Promise<boolean> {
    return this.runSafe(
      this.ctx.session.command({ sessionID: Session.ID.make(sessionID), name: "goal", text, delivery: "queue" }).pipe(Effect.as(true)),
      false,
    )
  }

  async observeActivation(mission: MissionDocV3, live: Goal.State): Promise<ArmGoalResult> {
    // updatedAt advances with each round. Restrict the ID now but apply
    // the command window only when the actual activation event arrives.
    const saved = mission.goal
    if (saved && !saved.armingID && !saved.openingOnly && unconfirmedDispatch(mission) && matchesArming(live, saved)) {
      if (saved.observedID && (saved.observedID !== live.id || (saved.activatedAt ?? 0) >= live.updatedAt)) {
        return { mission, armed: false, changed: false }
      }
      const updated = await this.store.update(mission.id, undefined, cur => ({
        ...cur, goal: { ...cur.goal!, observedID: live.id, activatedAt: live.updatedAt, readback: goalReadback(cur, live) },
      }))
      return { mission: updated, armed: false, changed: true }
    }
    confirmGoalActivation(this.store.projectToken, mission, live)
    if (mission.goal?.goalID === live.id && mission.goal.status === "active"
      && mission.goal.armingAt === undefined && (mission.goal.activatedAt ?? 0) >= live.updatedAt) {
      return { mission, armed: false, changed: false }
    }
    const updated = await this.store.update(mission.id, undefined, cur => ({
      ...cur, goal: { ...goalSnapshot(cur, live, this.now()), dispatchedAt: cur.goal?.dispatchedAt, activatedAt: live.updatedAt },
    }))
    return { mission: updated, armed: false, changed: true }
  }

  /** /goal resume writes active before admitting its synthetic input.
   * Only a failed command needs this check for a lost response. */
  async checkChildWake(doc: MissionDocV3, active: Goal.State) {
    const sessionID = Session.ID.make(doc.sessionID!)
    const messages = await this.runSafe(this.ctx.session.context({ sessionID }), undefined)
    if (!messages) return "unavailable"
    if (messages.some(m => (m.type === "synthetic" || m.type === "user")
      && (m.metadata?.goalID === active.id || m.metadata?.missionWake === active.updatedAt)
      && DateTime.toEpochMillis(m.time.created) >= active.updatedAt)) return "delivered"
    const live = await this.readGoal(sessionID)
    if (live === "unavailable") return live
    return isDeepStrictEqual(live, active) && active.rounds < active.maxRounds ? "missing" : "changed"
  }

  repairChildWake(doc: MissionDocV3, active: Goal.State) {
    const notice = doc.goal?.childResult ? `Sub-Mission ${doc.goal.childResult} reported.` : "No active reporting sub-Missions remain."
    return this.runSafe(this.ctx.session.prompt({
      sessionID: Session.ID.make(doc.sessionID!), text: `${notice} Check tools.mission.read for details.`,
      delivery: "queue", metadata: { missionWake: active.updatedAt },
    }).pipe(Effect.as(true)), false)
  }

  /** Context hooks can see a published pass while calendar or parent
   * synchronization still holds its lifecycle lock. Reserve before writing;
   * promptMission replaces the reservation with the actual dispatch time. */
  withLaunchLock<T>(id: string, launch: (begin: BeginPass) => Promise<T>) {
    let reserved: string | undefined
    const begin: BeginPass = (runID, now, budget) => {
      if (runID) {
        if (reserved && reserved !== runID) this.clearOpeningReservation(reserved)
        reserved = runID
        openingDispatches.set(runID, { at: Infinity })
      }
      return newPass(now, budget)
    }
    return withMissionLifecycleLock(this.store.projectToken, id, () => launch(begin)).catch(error => {
      this.clearOpeningReservation(reserved)
      throw error
    })
  }

  clearOpeningReservation(runID: string | undefined) {
    if (runID && openingDispatches.get(runID)?.at === Infinity) openingDispatches.delete(runID)
  }

  async armGoal(
    mission: MissionDocV3,
    prefetchedLive?: Goal.State | null | "unavailable",
    recovery?: { boot?: string },
  ): Promise<ArmGoalResult> {
    const { sessionID } = mission
    if (!sessionID || this.signal?.aborted || mission.autonomy) return { mission, armed: false, changed: false }
    const { result, mission: settled } = await withGoalControl(this.store, mission, async () => {
      let live = prefetchedLive !== undefined ? prefetchedLive : await this.readGoal(sessionID)
      if (live === "unavailable" && prefetchedLive === undefined && mission.runs.at(-1)?.trigger === "schedule" && !this.signal?.aborted) {
        live = await this.readGoal(sessionID)
      }
      if (live === "unavailable" || this.signal?.aborted) return { mission, armed: false, changed: false }
      if (live?.status === "active") return { ...await this.observeActivation(mission, live), observedGoalID: live.id }
      if (prefetchedLive === undefined && inheritedPause(mission, live)) return { mission, armed: false, changed: false }
      return this.dispatchGoal(mission, sessionID, live, recovery)
    })
    return settled ? { ...result, mission: settled } : result
  }

  private async dispatchGoal(
    mission: MissionDocV3, sessionID: string, live: Goal.State | null, recovery?: { boot?: string },
  ): Promise<ArmGoalResult> {
    // Only reconciliation owns an outer retry budget.
    let retryLaunchRead = !recovery
    const restartBoot = recovery?.boot
    // `/goal` wakes the coordinator, so it must already run with its profile.
    if (await this.applyExecution(sessionID, mission.profiles?.coordinator, retryLaunchRead) === "unavailable") {
      return { mission, armed: false, changed: false, verification: "unavailable", profileUnavailable: true }
    }
    let verify = restartBoot !== undefined || !!mission.parentID
    for (;;) {
      // Session checks and profile switches can race a user pause or goal
      // replacement. Make this the last asynchronous read before dispatch.
      if (verify) {
        const checkWait = restartBoot !== undefined && !!mission.goal?.childWait
        const current = await this.store.verifyWakePath(mission, async () => {
          let sample = await this.readGoal(sessionID)
          // Keep the same ancestry watch and original goal across one retry.
          if (sample === "unavailable" && retryLaunchRead && !this.signal?.aborted) {
            retryLaunchRead = false
            sample = await this.readGoal(sessionID)
          }
          // A user interruption can arrive through another Location during this read.
          if (checkWait) await setImmediate()
          return sample
        }, restartBoot === undefined ? "launch" : undefined)
        if (typeof current === "string" || !isDeepStrictEqual(current, live)
          || (checkWait && childWakeCheck(this.store.projectToken, mission) === "interrupted")) {
          return { mission, armed: false, changed: false, verification: typeof current === "string" ? current : "changed" }
        }
      }
      // The coordinator can finish before native idle is published.
      const pending = replayPendingReports(this.store, mission)
      if (!pending) break
      const { latest, samePass } = await pending
      if (!samePass) return { mission: latest, armed: false, changed: true, verification: "changed" }
      mission = latest
      verify = true
    }
    const resuming = live?.status === "paused"
    const command = resuming ? "resume" : buildGoalObjective(mission)
    const ts = this.now()
    const pending: GoalArming = resuming ? { armingAt: ts, goalID: live.id }
      : { armingAt: ts, armingObjective: stableToken(command), armingPreviousID: live?.id ?? mission.goal?.goalID ?? mission.goal?.armingPreviousID }
    markGoalControl(this.store.projectToken, mission.id, resuming ? "resume" : "arm", pending)
    const sent = await this.sendGoalCommand(sessionID, command)
    // At millisecond precision a first sighting at the instant of refusal
    // can equally be a manual replacement. Keep IDs observed during the call.
    if (!resuming) pending.armingUntil = this.now() - (!sent && !pending.armingID ? 1 : 0)
    if (pending.readback) pending.readback = { ...pending.readback, armingUntil: pending.armingUntil }
    const refusedWake = !sent && restartBoot !== undefined && resuming && (mission.goal?.childResult || mission.goal?.childWait)
      && mission.goal.goalID === live.id ? { from: ts, to: this.now() } : undefined
    if (this.signal?.aborted) return { mission, armed: false, changed: false }
    // A queued command may already be visible. Only an unobserved launch needs the idle grace period.
    const first = await this.readGoal(sessionID)
    if (this.signal?.aborted) return { mission, armed: false, changed: false }
    // Both samples can identify the command or confirm an empty queue. A
    // retry pins the ID without consuming the initial activation grace period.
    const retry = !resuming && first === "unavailable" && !pending.armingID
    const observed = retry ? await this.readGoal(sessionID) : first
    if (this.signal?.aborted) return { mission, armed: false, changed: false }
    const matched = observed !== "unavailable" && observed && matchesDispatch(observed, pending)
      && !(resuming && observed.status === "paused" && observed.updatedAt === live.updatedAt) ? observed : undefined
    const activation = commandActivation(this.store.projectToken, mission.id)
    const active = !retry && matched?.status === "active" ? matched
      : activation && matchesDispatch(activation, pending) ? activation : undefined
    if (matched && !resuming) pending.armingID ??= matched.id
    // The first sample may already reflect a later round or pause. It can restrict
    // delivery and a delayed creation event, but cannot prove ownership.
    const candidate = !resuming && !pending.armingID && observed !== "unavailable"
      && observed && observed.status !== "complete" && matchesArming(observed, pending) ? observed : undefined
    if (candidate) pending.observedID = candidate.id
    const observedGoal = active ?? matched ?? candidate
    if (!resuming && observedGoal) pending.readback ??= goalReadback(mission, observedGoal, pending)
    // An activation proves execution, not delivery of the synthetic input.
    // Let the same receipt and context check handle both kinds of child wake.
    if (refusedWake && (observed === "unavailable" || matched?.status === "active")) {
      return { mission, armed: !!active, changed: false, refusedWake: { ...refusedWake, active } }
    }
    // A failed new command may still have applied. Preserve its bounded
    // window without claiming either activation or delivery of the opening.
    const uncertain = !resuming && (candidate || (retry && observed === "unavailable"))
      && pending.armingUntil !== undefined && pending.armingUntil >= ts
    if (!sent && !active && !matched && !uncertain) {
      return { mission, armed: false, changed: false, verification: observed === "unavailable" ? observed : undefined }
    }
    // Save ownership before the opening can report. Without an acknowledgement
    // delivery still depends on the opening, with exact rollback on refusal.
    const cleanupGoal = !sent && !resuming ? (matched?.status === "active" ? matched : active) : undefined
    // Until the queued command runs the previous completed goal can remain visible.
    const queued = observed === null || observed === "unavailable" || (observed.status === "complete" && observed.id === live?.id)
    if (active) confirmGoalActivation(this.store.projectToken, mission, active)
    const run = activeRun(mission)
    const restartPending = restartBoot !== undefined && !active && resuming && run
      ? { queueID, sessionID, runID: run.id, pausedAt: live.updatedAt } : undefined
    const updated = await this.store.update(mission.id, undefined, cur => {
      const goal: MissionDocV3["goal"] = {
        ...goalSnapshot(cur, resuming ? active ?? live : null, ts), status: "active", dispatchedAt: ts,
        ...(restartBoot !== undefined ? {
          restartResumes: (cur.goal?.restartResumes ?? 0) + 1, lastResumedBoot: restartBoot, restartPending,
          childResult: cur.goal?.childResult,
        } : {}),
        ...(active && !resuming ? { goalID: active.id, issued: true, readback: pending.readback } : {}),
        ...(!active && sent && !resuming && (queued || candidate?.status === "active") && !pending.armingID ? { openingOnly: true } : {}),
        ...(candidate?.status === "active" ? { activatedAt: candidate.updatedAt } : {}),
        ...(active ? { activatedAt: active.updatedAt } : pending),
      }
      // Bind the pause to this dispatch. Its earlier activation can confirm
      // creation later without moving the native state back to active.
      const snapshot = candidate?.status === "paused" ? goalSnapshot({ ...cur, goal }, candidate, ts) : goal
      const id = pending.armingID ?? pending.observedID
      const state = { ...snapshot, dispatchedAt: ts }
      return {
        ...cur, goal: id && readbackRevoked(this.store.projectToken, cur.id, id) ? withoutOwnership(state, id) : state,
        pendingInstruction: resuming ? cur.pendingInstruction : undefined,
      }
    })
    const armed = sent || resuming || !!cleanupGoal
    return { mission: updated, armed, changed: true, cleanupGoal,
      verification: !armed && observed === "unavailable" ? observed : undefined }
  }

  async readControlGoal(mission: MissionDocV3) {
    if (mission.autonomy) return undefined
    const live = mission.sessionID ? await this.readGoal(mission.sessionID) : null
    if (live === "unavailable") {
      if (mission.status === "idle" || mission.status === "draft") return undefined
      throw new MissionStoreError("conflict", `Could not verify goal for Mission ${mission.id}`)
    }
    return live
  }

  async controlGoal(
    mission: MissionDocV3, live: Goal.State | null | undefined,
    control: { action: "stop" } | { action: "pause"; onSent(sessionID: string, goalID: string): void },
  ) {
    const { action } = control
    if (!mission.sessionID || live === undefined) return mission.goal
    const settled = (goal: Goal.State | null) => !goal || goal.status === "complete"
      || (action === "pause" ? goal.status === "paused" : goal.id !== live?.id || !this.canClear(mission, goal))
    if (settled(live)) return goalSnapshot(mission, live, this.now(), action === "stop" ? "cleanup" : undefined)
    markGoalControl(this.store.projectToken, mission.id, action === "pause" ? "pause" : "clear", { goalID: live?.id })
    const sent = await this.sendGoalCommand(mission.sessionID, action === "pause" ? "pause" : "clear")
    // The command can take effect even if its confirmation read fails.
    if (sent && action === "pause" && live?.status === "active") control.onSent(mission.sessionID, live.id)
    const observed = sent ? await this.readGoal(mission.sessionID) : "unavailable"
    if (observed === "unavailable" || !settled(observed)) {
      throw new MissionStoreError("conflict", `Mission ${mission.id} could not ${action}`)
    }
    const snapshot = goalSnapshot(mission, action === "stop" && observed?.id !== live?.id ? null : observed, this.now())
    // Preflight may be the first sighting of the active queued opening.
    if (action === "pause" && live && observed?.id === live.id && !snapshot.issued && openingBinding(mission, live)) {
      return { ...snapshot, openingOnly: true }
    }
    return snapshot
  }

  private canClear(mission: MissionDocV3, live: Goal.State) {
    return !readbackRevoked(this.store.projectToken, mission.id, live.id) && issuedGoal(mission, live, "cleanup")
  }

  async clearGoalCommand(mission: MissionDocV3, expected?: string | Goal.State | null) {
    return withGoalControl(this.store, mission, async () => {
      const live = await this.readGoal(mission.sessionID!)
      if (live === "unavailable") return live
      if (!live || live.status === "complete") return false
      // A lost launch reply supplies an exact command-time snapshot instead of a stored ID.
      const matches = typeof expected === "object" ? isDeepStrictEqual(live, expected) : expected === undefined || live.id === expected
      if (!matches || !this.canClear(mission, live)) return false
      return await this.sendClear(mission) || "refused" as const
    })
  }

  private sendClear(mission: MissionDocV3) {
    markGoalControl(this.store.projectToken, mission.id, "clear")
    return this.sendGoalCommand(mission.sessionID!, "clear")
  }

  async clearGoal(mission: MissionDocV3, expected?: string | Goal.State | null, retryOnFailure = false): Promise<MissionDocV3> {
    if (mission.autonomy || !mission.sessionID) return mission
    const cleared = await this.clearGoalCommand(mission, expected)
    const latest = cleared.mission ?? mission
    // Preserve this pass's identity until startup or the next launch can retry.
    if (!retryOnFailure || typeof cleared.result !== "string") return latest
    const pendingGoalClear = this.pendingGoalClear(mission)
    if (!pendingGoalClear) return latest
    return this.store.update(mission.id, undefined, cur => {
      if (cur.runs.at(-1)?.id !== mission.runs.at(-1)?.id || !isDeepStrictEqual(this.pendingGoalClear(cur), pendingGoalClear)) return cur
      return { ...cur, pendingGoalClear }
    }, "retry").catch(() => latest)
  }

  private createAutomation(missionID: string, sessionID: string, schedule: MissionScheduleV3) {
    // A migrated countdown keeps its native instant, including the time spent moving.
    const trigger = schedule.trigger.type === "at" && schedule.oneShotDueAt !== undefined && absoluteDueAt(schedule.trigger) === undefined
      ? { ...schedule.trigger, at: new Date(schedule.oneShotDueAt).toISOString() } : schedule.trigger
    return this.runSafe(
      this.ctx.experimental.automation.create({
        sessionID: Session.ID.make(sessionID),
        directory: this.ctx.location.directory,
        name: schedule.name,
        trigger: trigger as Automation.Trigger,
        action: { type: "code", code: MISSION_TICK_CODE, args: {
          missionID, scheduleID: schedule.id, generation: schedule.generation ?? 0,
        } },
      }),
      undefined,
    )
  }

  /** Deletes the Mission's registered Automations; the caller clears their IDs. */
  async deleteAutomations(mission: MissionDocV3): Promise<void> {
    if (!mission.sessionID) return
    const live = await this.listAutomations(mission.sessionID)
    for (const rule of live ?? []) {
      if (ownedScheduleID(mission, rule) !== undefined) await this.deleteAutomation(rule.id)
    }
  }

  private deleteAutomation(automationID: string) {
    return this.runSafe(
      this.ctx.experimental.automation.delete({ automationID: Automation.ID.make(automationID) }).pipe(Effect.as(true)),
      false,
    )
  }

  private async removeOwned(mission: MissionDocV3, id: string, stillObsolete?: (rule: Automation.Info) => Promise<boolean>) {
    if (!mission.sessionID) return false
    for (let attempt = 0; attempt < 2; attempt++) {
      if (await this.deleteAutomation(id)) return true
      // An absent rule confirms a lost reply. Never repeat an unverified effect.
      const live = await this.confirmInventory(mission.sessionID)
      if (!live) return false
      const rule = live.find(r => r.id === id)
      if (!rule) return true
      if (ownedScheduleID(mission, rule) === undefined || (stillObsolete && !await stillObsolete(rule))) return false
    }
    return false
  }

  private async retireLateCreation(
    mission: MissionDocV3, schedule: MissionScheduleV3, receipt: Registration, removed: Set<string>,
  ): Promise<Registration> {
    if (!receipt.automationID) {
      const rule = await this.uniqueRegistration(mission, schedule)
      if (!rule) return receipt
      receipt = { automationID: rule.id, oneShotDueAt: registrationDeadline(schedule, rule) }
    }
    const id = receipt.automationID!
    if (!removed.has(id) && await this.removeOwned(mission, id)) removed.add(id)
    return receipt
  }

  /** Pin observed identities, then complete the batch as a peer publishes its receipts. */
  async moveCoordinator(
    mission: MissionDocV3, sessionID: string, inventory: readonly Automation.Info[], withdrawals: Withdrawals,
    caller?: { scheduleID: string; origin?: string },
  ): Promise<MissionDocV3> {
    const registrations = mission.schedules.map(s => ({
      id: s.automationID ?? (caller?.scheduleID === s.id ? caller.origin : undefined),
      due: s.oneShotDueAt,
    }))
    const capture = (live: readonly Automation.Info[]) => {
      const owned = live.filter(rule => ownedScheduleID(mission, rule) !== undefined)
      mission.schedules.forEach((s, i) => {
        const registration = registrations[i]!
        const matches = owned.filter(r => ownedScheduleID(mission, r) === s.id && matchesRule(s, r))
        const rule = registration.id ? matches.find(r => r.id === registration.id) : matches.length === 1 ? matches[0] : undefined
        if (!rule) return
        registration.id = rule.id
        registration.due = registrationDeadline(s, rule) ?? registration.due
      })
      return owned
    }
    const initial = new Set(capture(inventory).map(rule => rule.id))
    const changed = () => new MissionStoreError("conflict", "Mission calendar changed")
    const incomplete = new Error("Unverified registration receipt")
    const missing = () => registrations.filter((r, i) => !r.id && mission.schedules[i]!.enabled).length
    const check = (cur?: MissionDocV3) => {
      if (!cur || cur.sessionID !== mission.sessionID || cur.status !== mission.status || cur.parentID !== mission.parentID
        || cur.schedules.length !== mission.schedules.length) throw changed()
      let needsInventory = false
      cur.schedules.forEach((s, i) => {
        const before = mission.schedules[i]!
        if (!sameSchedule(before, s)) throw changed()
        if (s.automationID === before.automationID || s.automationID === registrations[i]!.id) return
        if (!s.enabled || !s.automationID || registrations[i]!.id) throw changed()
        needsInventory = true
      })
      if (needsInventory) throw incomplete
    }
    // Refresh after session creation. Further reads can only add the missing
    // identities of the original batch, never a replacement for a pinned ID.
    const retiring = new Set<string>()
    const refresh = async () => {
      for (const rule of capture(await this.requireScheduleInventory(mission, !!caller))) {
        if (!initial.has(rule.id) && !registrations.some(r => r.id === rule.id)) throw changed()
        retiring.add(rule.id)
      }
    }
    await refresh()
    const removed = new Set<string>()
    for (;;) {
      try {
        for (const id of retiring) {
          if (removed.has(id)) continue
          check(await this.store.get(mission.id, true))
          const schedule = mission.schedules[registrations.findIndex(r => r.id === id)]
          if (schedule) withdrawals.set(schedule.id, { schedule, automationID: id })
          if (!await this.removeOwned(mission, id)) throw changed()
          removed.add(id)
          if (removed.size === retiring.size && missing()) await refresh()
        }
        const moved = await this.store.update(mission.id, undefined, cur => {
          check(cur)
          const schedules = cur.schedules.map((s, i) => ({
            ...s, automationID: undefined, oneShotDueAt: registrations[i]!.due ?? s.oneShotDueAt ?? withdrawals.get(s.id)?.fallback,
          }))
          return { ...cur, sessionID, schedules }
        }, "retry")
        const deadlines = await takeRegistrationDeadlines(this.store.projectToken, mission, moved,
          (schedule, receipt) => this.retireLateCreation(mission, schedule, receipt, removed),
          schedule => moved.schedules.some(s => s.id === schedule.id && oneShotDeadline(s) === undefined && sameSchedule(s, schedule)))
        if (!deadlines.size) return moved
        return await this.store.update(mission.id, undefined, cur => {
          if (cur.sessionID !== sessionID) throw changed()
          return { ...cur, schedules: cur.schedules.map((s, i) => {
            const due = deadlines.get(s.id)
            if (due === undefined || s.automationID || s.oneShotDueAt !== undefined) return s
            if (!moved.schedules[i] || !sameSchedule(moved.schedules[i]!, s)) throw changed()
            return { ...s, oneShotDueAt: due }
          }) }
        }, "retry")
      } catch (error) {
        // A receipt can land after the last list. Leave the store lock before
        // verifying it, and retry only if the set of missing identities shrank.
        if (error !== incomplete) throw error
        const pending = missing()
        await refresh()
        if (missing() >= pending) throw changed()
      }
    }
  }

  private retireRegistration(missionID: string, scheduleID: string, automationID: string) {
    return withScheduleActivity(this.store.projectToken, missionID, scheduleID, "remove", () => this.deleteAutomation(automationID))
  }

  pendingGoalClear(doc: MissionDocV3, replay?: TreeReplay): MissionDocV3["pendingGoalClear"] {
    const { sessionID } = doc
    if (!sessionID) return
    const goalID = cleanupGoalID(doc)
    if (replay?.has(doc.id) && replay.get(doc.id) !== goalID) return
    if (goalID) return { sessionID, goalID }
    const dispatch = unconfirmedDispatch(doc)
    if (dispatch) return { sessionID, ...dispatch }
  }

  /** A refused command may still have taken effect. Never clear a replacement goal. */
  async finishGoalClear(mission: MissionDocV3): Promise<MissionDocV3> {
    if (!mission.pendingGoalClear) return mission
    const { mission: current, result } = await withGoalControl(this.store, mission, () => this.confirmGoalClear(mission))
    return current ?? result
  }

  private async confirmGoalClear(mission: MissionDocV3): Promise<MissionDocV3> {
    const pending = mission.pendingGoalClear
    if (!pending) return mission
    const { sessionID } = pending
    const unresolved = () => new MissionStoreError("conflict", `Mission ${mission.id} goal cleanup unconfirmed`)
    if (mission.sessionID !== sessionID) throw unresolved()
    const live = await this.readGoal(sessionID)
    if (live === "unavailable") throw unresolved()
    // Historical receipts can name a goal the Mission merely observed.
    const owned = live && live.status !== "complete" && this.canClear(mission, live)
    if (owned && !("goalID" in pending)) {
      // Pin the identity before dispatch. Later attempts must not match by text again.
      const goalID = live.id
      const bound = await this.store.update(mission.id, undefined, cur => {
        if (cur.sessionID !== sessionID || !isDeepStrictEqual(cur.pendingGoalClear, pending)) throw unresolved()
        return { ...cur, goal: goalSnapshot(cur, live, this.now()), pendingGoalClear: { sessionID, goalID } }
      }, "retry")
      return this.confirmGoalClear(bound)
    }
    let observed = live
    if (owned && "goalID" in pending && live.id === pending.goalID) {
      await this.sendClear(mission)
      const after = await this.readGoal(sessionID)
      if (after === "unavailable" || (after?.id === pending.goalID && after.status !== "complete")) throw unresolved()
      observed = after
    }
    return this.store.update(mission.id, undefined, cur => {
      if (cur.sessionID !== sessionID || !isDeepStrictEqual(cur.pendingGoalClear, pending)) throw unresolved()
      // Retire the retry without replacing the command proof with a passive
      // observation. A delayed activation may still identify the reported pass.
      const unbound = "armingAt" in pending && !cur.goal?.armingID && unconfirmedDispatch(cur)
      return { ...cur, pendingGoalClear: undefined, goal: unbound ? cur.goal : goalSnapshot(cur, observed, this.now()) }
    }, "retry")
  }

  private listAutomations(sessionID: string) {
    return this.runSafe(this.ctx.experimental.automation.list({ sessionID: Session.ID.make(sessionID) }), undefined)
  }

  private async confirmInventory(sessionID: string) {
    return await this.listAutomations(sessionID) ?? this.listAutomations(sessionID)
  }

  /** Apply a confirmed absence inside the project write. A matching call can
   * arrive between the inventory read and this conditional publication. */
  private retireElapsed(cur: MissionDocV3, missing: readonly MissionScheduleV3[]): MissionDocV3 {
    if (this.signal?.aborted || !schedulesActive(cur) || !missing.length) return cur
    const schedules = cur.schedules.map(s => {
      if (!missing.some(m => m.id === s.id) || hasDueCaller(this.store.projectToken, cur, s, oneShotDeadline(s)!)) return s
      return { ...s, enabled: false, automationID: undefined, lastOutcome: "skipped" as const }
    })
    if (schedules.every((s, i) => s === cur.schedules[i])) return cur
    const status = cur.status === "running" || schedules.some(s => s.enabled) ? cur.status : lastPassOutcome(cur) ?? "failed"
    return { ...cur, status, schedules }
  }

  private async retireMissing(doc: MissionDocV3, missing: readonly MissionScheduleV3[]) {
    let changed = false
    const saved = await this.store.update(doc.id, undefined, cur => {
      if (cur.parentID !== doc.parentID || !sameCalendar(doc, cur)) return cur
      const next = this.retireElapsed(cur, missing)
      changed = next !== cur
      return next
    }, "retry")
    return changed ? saved : undefined
  }

  async retireRejectedTick(doc: MissionDocV3, rule: MissionScheduleV3, due: number) {
    if (!doc.sessionID || !rule.automationID || hasDueCaller(this.store.projectToken, doc, rule, due)) return
    const live = await this.confirmInventory(doc.sessionID)
    if (!live || live.some(row => row.id === rule.automationID || (ownedScheduleID(doc, row) === rule.id && matchesRule(rule, row)))) return
    return this.retireMissing(doc, [rule])
  }

  private launchCheck(child: MissionDocV3) {
    const project = this.store.projectToken
    const { deferred, candidates } = coordinatorLaunches(child, project)
    const pending = (s: MissionScheduleV3) => {
      if (s.trigger.type !== "at") return true
      const due = oneShotDeadline(s)
      return due !== undefined && (due > this.now() || hasDueCaller(project, child, s, due))
    }
    const check = candidates.filter(s => !pending(s))
    const available = !!deferred || check.length < candidates.length
    return { available, check, pending }
  }

  private async inspectLaunches(child: MissionDocV3, plan = this.launchCheck(child)) {
    const { available, check, pending } = plan
    if (!child.sessionID || !check.length) return { remaining: !!child.sessionID && available, elapsed: [] }
    // Unknown and elapsed countdowns can retain a historical ID. Only a
    // matching native action or an in-flight call can still deliver them.
    const live = await this.confirmInventory(child.sessionID)
    if (!live || this.signal?.aborted) return { remaining: true, elapsed: [] }
    const missing = check.filter(s => !pending(s) && !live.some(row => row.id === s.automationID
      && ownedScheduleID(child, row) === s.id && matchesRule(s, row)))
    return { remaining: available || missing.length < check.length, elapsed: missing.filter(s => !awaitingDeadline(s)) }
  }

  /** The move's revision check fences this observation. Publish withdrawals
   * only after the destination and its ancestors have admitted the move. */
  async planCalendarMove(child: MissionDocV3): Promise<CalendarPlan | undefined> {
    if (child.status !== "idle") return
    const { remaining, elapsed } = await this.inspectLaunches(child)
    return { remaining, settle: (doc: MissionDocV3) => this.retireElapsed(doc, elapsed) }
  }

  async hasFutureLaunch(
    child: MissionDocV3, onChecked?: (doc: MissionDocV3, remaining: boolean, deferred: boolean) => Promise<void>, locked = false,
  ) {
    if (!child.sessionID) return false
    const project = this.store.projectToken
    const plan = this.launchCheck(child)
    if (!plan.check.length || (plan.available && !onChecked)) return plan.available
    const deferred = !!onChecked && !locked && (lifecycleBusy(project, child.id) || isPausing(project, child.id))
    const inspect = async () => {
      const { remaining, elapsed } = await this.inspectLaunches(child, plan)
      if (this.signal?.aborted) return true
      if (!onChecked) return remaining
      if (!elapsed.length) {
        // A missing historical ID still fences a new countdown. Settle
        // only its parent link, keeping the original receipt intact.
        await onChecked(child, remaining, deferred)
        return remaining
      }
      const retired = await this.retireMissing(child, elapsed)
      if (!retired) return true
      const future = remaining || retired.schedules.some(s => s.enabled && elapsed.some(old => old.id === s.id))
      await onChecked(retired, future, deferred)
      return future
    }
    if (!onChecked || locked) return inspect()
    // A child edit can await this parent. Finish the check after the edit
    // releases its lock, only for the calendar and link we observed.
    const current = async () => {
      const latest = await this.store.get(child.id, true)
      if (latest?.revision !== child.revision || latest.parentID !== child.parentID || !sameCalendar(child, latest)) return true
      return inspect()
    }
    if (deferred) {
      void setImmediate().then(() => !this.signal?.aborted && withMissionLifecycleLock(project, child.id, current, "after-control"))
        .catch(() => undefined)
      return true
    }
    return withMissionLifecycleLock(project, child.id, current)
  }

  private async uniqueRegistration(mission: MissionDocV3, schedule: MissionScheduleV3, origin?: string) {
    if (!mission.sessionID) return
    const live = await this.confirmInventory(mission.sessionID)
    // A native caller can prove a missing receipt before its generation is
    // stored. Require a unique definition and the actual calling ID.
    const match = origin && !schedule.automationID && schedule.generation === undefined ? matchesDefinition : matchesRule
    const matches = live?.filter(rule => ownedScheduleID(mission, rule) === schedule.id && match(schedule, rule))
    if (matches?.length === 1 && (!origin || matches[0]!.id === origin)) return matches[0]
  }

  /** Before the registration receipt lands, only the owned inventory can identify the caller. */
  async verifyCadence(mission: MissionDocV3, schedule: MissionScheduleV3, origin?: string): Promise<boolean> {
    if (origin && schedule.automationID) return origin === schedule.automationID
    if (!origin && schedule.trigger.type === "at") return true
    if (origin) return !!await this.uniqueRegistration(mission, schedule, origin)
    if (!mission.sessionID) return false
    const live = await this.listAutomations(mission.sessionID)
    if (!live) return false
    const owned = live.filter(rule => ownedScheduleID(mission, rule) === schedule.id)
    if (!owned.length) return !schedule.automationID
    // Tick admission already matched the action's generation. A refused
    // replacement can still be live, but cannot have produced this action.
    const generation = owned.filter(rule => sameGeneration(schedule, rule))
    return generation.length === 1 && matchesRule(schedule, generation[0]!)
  }

  /** A native create can succeed before its registration receipt is saved. Never restart the countdown here. */
  async recoverDeadline(current: MissionDocV3, schedule: MissionScheduleV3, origin?: string): Promise<MissionDocV3> {
    if (!schedule.enabled || schedule.lastTickAt !== undefined || !schedulesActive(current)) return current
    const rule = await this.uniqueRegistration(current, schedule, origin)
    if (!rule) return current
    const oneShotDueAt = registrationDeadline(schedule, rule)
    if (oneShotDueAt === undefined || this.signal?.aborted) return current
    return this.store.update(current.id, undefined, cur => ({
      ...cur,
      schedules: cur.schedules.map(s => s.id === schedule.id ? { ...s, automationID: rule.id, oneShotDueAt } : s),
    }))
  }

  async requireScheduleInventory(mission: MissionDocV3, retry = false): Promise<readonly Automation.Info[]> {
    if (!mission.schedules.some(s => s.enabled)) return []
    const live = mission.sessionID && await (retry ? this.confirmInventory(mission.sessionID) : this.listAutomations(mission.sessionID))
    if (!live) throw new MissionStoreError("conflict", "Could not verify native schedules; retry the resume")
    return live
  }

  /** Confirm native changes before making any revision visible. The final
   * conditional commit reads the latest parent links and concurrent reports. */
  async saveScheduleEdit<T extends { doc: MissionDocV3 }>(
    previous: MissionDocV3, next: MissionDocV3, save: (doc: MissionDocV3, plan?: CalendarPlan) => Promise<T>,
    repaired: (doc: MissionDocV3) => Promise<void>,
  ): Promise<T> {
    // Validate the definition even when suspension skips registration.
    const unchangedDeadline = (rule: MissionScheduleV3) => previous.schedules.find(old =>
      old.id === rule.id && isDeepStrictEqual(old.trigger, rule.trigger) && oneShotDeadline(old) === oneShotDeadline(rule))
    const introduced = next.schedules.filter(rule => rule.trigger.type === "at" && !unchangedDeadline(rule))
    const checkDeadlines = (registered?: ReadonlyMap<string, Automation.Info>) => {
      if (!introduced.length) return
      const now = this.now()
      if (introduced.some(rule => !registered?.has(rule.id) && !((oneShotDeadline(rule) ?? Infinity) > now))) {
        throw new MissionStoreError("invalid", "Mission schedule deadline has passed")
      }
    }
    const { sessionID } = next
    if (!sessionID) {
      checkDeadlines()
      return save(next)
    }
    const staged = new Map<string, Automation.Info>()
    const withdrawals = new Map<string, EditWithdrawal>()
    const deadlines = new Map<string, { automationID: string; oneShotDueAt: number; trigger: MissionScheduleV3["trigger"] }>()
    let published = false
    try {
      const live = await this.listAutomations(sessionID)
      if (!live) throw new MissionStoreError("conflict", "Could not verify native schedules; retry the update")
      checkDeadlines()
      // Check the whole edit before staging even its first sibling. Absence
      // cannot tell us how much of a previously registered duration remains.
      const countdowns = []
      for (const old of previous.schedules) {
        if (!old.enabled || old.trigger.type !== "at" || old.lastTickAt !== undefined || oneShotDeadline(old) !== undefined
          || !next.schedules.some(s => s.id === old.id && isDeepStrictEqual(s.trigger, old.trigger))) continue
        const row = countdownRegistration(previous, old, live)
        if (!row) {
          if (old.automationID) throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
          continue
        }
        countdowns.push({ old, automationID: row.id, due: registrationDeadline(old, row) })
      }
      const schedules = schedulesActive(next) && !schedulesActive(previous)
        ? reactivatedSchedules(next, live) : [...next.schedules]
      for (const [i, rule] of schedules.entries()) {
        if (!schedulesActive(next) || !rule.enabled) continue
        if (live.some(a => ownedScheduleID(next, a) === rule.id && matchesRule(rule, a))) continue
        const now = this.now()
        if (rule.trigger.type === "at" && rule.lastTickAt !== undefined) continue
        if (rule.trigger.type === "at" && !((oneShotDeadline(rule) ?? Infinity) > now)) {
          const old = unchangedDeadline(rule)
          if (old && (!old.automationID || old.automationID === rule.automationID)) continue
          throw new MissionStoreError("invalid", "Mission schedule deadline has passed")
        }
        const created = await this.createAutomation(next.id, sessionID, rule) ?? await this.uniqueRegistration(next, rule)
        if (!created) throw new MissionStoreError("invalid", "OpenCode refused the Mission schedule")
        staged.set(created.id, created)
        schedules[i] = { ...rule, automationID: created.id, oneShotDueAt: registrationDeadline(rule, created, now) }
      }
      const inventory = await this.listAutomations(sessionID)
      if (!inventory) throw new MissionStoreError("conflict", "Could not verify native schedules; retry the update")
      // Dispatch can remove the original action between samples. A suspension
      // still needs its verified instant, never a sibling's or a replacement's.
      for (const { old, automationID, due } of countdowns) {
        const row = countdownRegistration(previous, old, inventory, automationID)
        if (!row && due !== undefined) {
          deadlines.set(old.id, { automationID, oneShotDueAt: due, trigger: old.trigger })
        } else if (!row || (due !== undefined && registrationDeadline(old, row) !== due)) {
          throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
        }
      }
      // A due one-shot can leave inventory while create is still returning.
      // Keep that receipt so its in-flight native caller can prove ownership.
      const confirmed = [...inventory]
      for (const created of staged.values()) {
        if (confirmed.some(rule => rule.id === created.id)) continue
        const schedule = schedules.find(s => s.automationID === created.id)
        const due = schedule && oneShotDeadline(schedule)
        if (created.trigger.type !== "at" || due === undefined || !(due <= this.now())) {
          throw new MissionStoreError("conflict", "Mission registration disappeared")
        }
        confirmed.push(created)
      }
      // Publish the exact inventory winner with the new definition. A parent
      // can decide whether to wait as soon as the edit becomes visible.
      const keep = new Map<string, Automation.Info>()
      const obsolete: Array<{ id: string; rule: Automation.Info }> = []
      for (const rule of [...confirmed].sort(registrationOrder)) {
        const id = ownedScheduleID(next, rule)
        if (id === undefined) continue
        const wanted = schedules.find(s => s.id === id)
        if (schedulesActive(next) && wanted?.enabled && !keep.has(id) && matchesRule(wanted, rule)) {
          keep.set(id, rule)
        } else obsolete.push({ id, rule })
      }
      // A dormant rule may have expired during staging. An action already
      // registered on time can instead be delivering its first tick.
      checkDeadlines(keep)
      // Pin the original registration before removing it. An absolute date
      // proves when a rule was due, but not which registration was withdrawn.
      for (const { id, rule } of obsolete) {
        const old = previous.schedules.find(s => s.id === id)
        if (!old?.enabled || old.trigger.type !== "at" || old.lastTickAt !== undefined || previous.sessionID !== sessionID
          || (old.automationID && oneShotDeadline(old) !== undefined)
          || (old.automationID ? old.automationID !== rule.id : !sameGeneration(old, rule))) continue
        const unique = old.automationID || !confirmed.some(other => other.id !== rule.id
          && ownedScheduleID(previous, other) === id && sameGeneration(old, other))
        const due = unique && matchesRule(old, rule) ? oneShotDeadline(old) ?? registrationDeadline(old, rule) : undefined
        if (due === undefined) throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
        deadlines.set(id, { automationID: rule.id, oneShotDueAt: due, trigger: old.trigger })
      }
      const elapsed: MissionScheduleV3[] = []
      const candidate = stripUndefined({ ...next, schedules: schedules.map(schedule => {
        const winner = keep.get(schedule.id)
        if (schedulesActive(next) && schedule.enabled && !winner) {
          if (schedule.trigger.type === "at") {
            if (schedule.lastTickAt !== undefined) return schedule
            // Only a retained action can disappear between reads. Reactivation
            // of a spent deadline has already revoked the former generation.
            const old = unchangedDeadline(schedule)
            if (old && (oneShotDeadline(schedule) ?? Infinity) <= this.now()) {
              if (schedulesActive(previous) && old.enabled && old.generation === schedule.generation) elapsed.push(schedule)
              return schedule
            }
          }
          throw new MissionStoreError("conflict", "Mission registration disappeared")
        }
        const original = deadlines.get(schedule.id)
        let oneShotDueAt = winner && registrationDeadline(schedule, winner)
        if (!winner && schedule.trigger.type === "at") {
          oneShotDueAt = schedule.oneShotDueAt ?? (original && isDeepStrictEqual(original.trigger, schedule.trigger) ? original.oneShotDueAt : undefined)
        }
        return { ...schedule, automationID: winner?.id, oneShotDueAt,
          lastOutcome: winner && schedule.lastTickAt === undefined ? undefined : schedule.lastOutcome }
      }) })
      for (const { id, rule } of obsolete) {
        requireRevision(previous.id, await this.store.get(previous.id, true), previous.revision)
        // A missing acknowledgement can hide a successful withdrawal.
        const withdrawal = { rule, confirmed: false }
        withdrawals.set(rule.id, withdrawal)
        const removed = await withScheduleActivity(this.store.projectToken, next.id, id, "remove",
          () => this.removeOwned(candidate, rule.id))
        if (!removed) throw new MissionStoreError("conflict", `Could not remove schedule ${id}; retry the update`)
        withdrawal.confirmed = true
      }
      const result = await save(candidate, { settle: doc => this.retireElapsed(doc, elapsed) })
      published = true
      return result
    } finally {
      if (!published && (withdrawals.size || staged.size || previous.sessionID !== sessionID)) {
        const current = await this.store.get(next.id, true).catch(() => undefined)
        if (current) {
          for (const rule of staged.values()) {
            if (!current.schedules.some(s => s.automationID === rule.id || (current.sessionID === sessionID
              && s.id === ownedScheduleID(next, rule) && matchesRule(s, rule)))) await this.removeOwned(next, rule.id)
          }
          if (withdrawals.size && current.sessionID === sessionID) {
            // Staged cleanup can await a child report. Bind compensation
            // to the withdrawn rule under the lock, not the earlier revision.
            const calendar = deadlines.size ? await this.store.update(current.id, undefined, cur => {
              if (cur.sessionID !== sessionID) throw new MissionStoreError("conflict", "Mission coordinator changed")
              const schedules = cur.schedules.map(s => {
                const receipt = deadlines.get(s.id)
                if (!receipt || !withdrawals.has(receipt.automationID)
                  || !previous.schedules.some(old => isDeepStrictEqual(old, s))) return s
                return { ...s, oneShotDueAt: receipt.oneShotDueAt, automationID: schedulesActive(cur) ? receipt.automationID : s.automationID }
              })
              return { ...cur, schedules }
            }, "retry") : current
            const restored = await this.registerCalendar(calendar, { receiptPolicy: "retry", withdrawals })
            if (restored.revision !== current.revision) await repaired(restored)
          }
          if (current.sessionID !== sessionID && previous.sessionID !== sessionID) {
            await this.store.cleanupUnclaimedSessions([sessionID], id => this.removeSession(id))
          }
        }
      }
    }
  }

  async reconcileAutomations(mission: MissionDocV3, previous?: MissionDocV3): Promise<MissionDocV3> {
    if (previous && sameCalendar(previous, mission)) return this.syncAutomations(mission)
    return this.registerCalendar(mission, { previous })
  }

  /** Resume and startup can both prove absence before either creates. Re-read
   * the batch, including lost receipts, without running the creation loop again. */
  private async confirmRegistrations(mission: MissionDocV3, attempts: Map<string, RegistrationUpdate>, batch: RegistrationBatch) {
    const sessionID = mission.sessionID!
    const inventory = await this.confirmInventory(sessionID)
    if (!inventory) return
    const current = await this.store.get(mission.id, true)
    if (batch.transfer) return { current, inventory }
    for (const [id, receipt] of attempts) {
      const original = mission.schedules.find(s => s.id === id)!
      const schedule = receipt.generation === undefined ? original : { ...original, generation: receipt.generation }
      const activeRule = (doc?: MissionDocV3) => {
        if (doc?.sessionID !== sessionID || !schedulesActive(doc)) return
        const saved = doc.schedules.find(s => s.id === id && s.enabled)
        // A compensation publishes its new generation with the winning ID.
        // Until then only the withdrawn receipt may accept that generation.
        if (receipt.generation !== undefined && saved && saved.automationID === original.automationID
          && sameSchedule(original, saved)) return { ...saved, generation: receipt.generation }
        // A peer may publish its ID without the generation. Recover only this
        // batch's generation, proven by the exact registration the peer saved.
        if (!schedule.generation || !saved?.automationID || saved.generation !== undefined) return saved
        const bound = { ...saved, generation: schedule.generation }
        return inventory.some(rule => rule.id === saved.automationID && ownedScheduleID(mission, rule) === id
          && matchesRule(bound, rule)) ? bound : saved
      }
      const saved = activeRule(current)
      // The peer's confirmed deadline can exclude our normalized countdown from
      // the winners. Identify it against the original request, even without a receipt.
      const incompatible = (rule: Automation.Info, target?: MissionScheduleV3) =>
        !target || (target.automationID !== rule.id && !matchesRule(target, rule))
      const obsolete = inventory.filter(rule => ownedScheduleID(mission, rule) === id
        && matchesRule(schedule, rule) && incompatible(rule, saved))
      const own = receipt.automationID ? obsolete.find(rule => rule.id === receipt.automationID)
        : obsolete.length === 1 ? obsolete[0] : undefined
      if (own) {
        const stillObsolete = async (rule: Automation.Info) => {
          const latest = await this.store.get(mission.id, true)
          return !batch.transfer && ownedScheduleID(mission, rule) === id
            && matchesRule(schedule, rule) && incompatible(rule, activeRule(latest))
        }
        if (await stillObsolete(own)) await withScheduleActivity(this.store.projectToken, mission.id, id, "remove",
          () => this.removeOwned(mission, own.id, stillObsolete))
      }
      if (!saved || saved.lastTickAt !== schedule.lastTickAt) {
        attempts.delete(id)
        continue
      }
      // The tick reads its payload from storage. A changed prompt can still use the same native rule.
      const matches = (rule: Automation.Info) => ownedScheduleID(mission, rule) === id && matchesRule(saved, rule)
      const [winner, ...duplicates] = inventory.filter(matches).sort(registrationOrder)
      if (!winner) {
        if (own || !sameSchedule(schedule, saved)) attempts.delete(id)
        continue
      }
      const oneShotDueAt = registrationDeadline(saved, winner) ?? (winner.id === receipt.automationID ? receipt.oneShotDueAt : undefined)
      attempts.set(id, { automationID: winner.id, oneShotDueAt, generation: saved.generation })
      for (const extra of duplicates) {
        if (await this.retireRegistration(mission.id, id, extra.id)) continue
        // A lost delete receipt is not a reason to repeat a native effect.
        const check = (await this.listAutomations(sessionID))?.filter(matches)
        if (check?.some(rule => rule.id === winner.id) && check.some(rule => rule.id === extra.id)) {
          await this.retireRegistration(mission.id, id, extra.id)
        }
      }
    }
    return { current, inventory }
  }

  /** A registration may outlive the write of its ID. Only a successful inventory proves absence. */
  async syncAutomations(
    mission: MissionDocV3, live?: readonly Automation.Info[], receiptPolicy?: "retry",
  ): Promise<MissionDocV3> {
    if (!live && !mission.schedules.length) return mission
    return this.registerCalendar(mission, { live, receiptPolicy })
  }

  private async registerCalendar(
    mission: MissionDocV3, { live, previous, receiptPolicy, withdrawals }: {
      live?: readonly Automation.Info[]
      previous?: MissionDocV3
      receiptPolicy?: "retry"
      withdrawals?: EditWithdrawals
    },
  ): Promise<MissionDocV3> {
    const { sessionID } = mission
    if (!sessionID) return mission
    const result = await withRegistrationBatch(this.store.projectToken, mission, async batch => {
      const inventory = live ?? await (receiptPolicy === "retry" ? this.confirmInventory(sessionID) : this.listAutomations(sessionID))
      const current = requireRevision(mission.id, await this.store.get(mission.id, true))
      if (batch.transfer || !sameCalendar(current, mission)) return current
      if (inventory || withdrawals) return this.syncBatch(batch, current, inventory, previous, receiptPolicy, withdrawals)
      if (!previous) return current
      throw new MissionStoreError("conflict", "Could not verify native schedules; retry the update")
    })
    if (result.sessionID === sessionID) return result
    // The transfer snapshot predates admission. Read after the batch cleanup has settled.
    return requireRevision(mission.id, await this.store.get(mission.id, true))
  }

  private async syncBatch(
    batch: RegistrationBatch, mission: MissionDocV3, live: readonly Automation.Info[] | undefined,
    previous?: MissionDocV3, receiptPolicy?: "retry", withdrawals?: EditWithdrawals,
  ): Promise<MissionDocV3> {
    if (!mission.sessionID) return mission
    const allowActive = schedulesActive(mission)
    const automationUpdates = new Map<string, RegistrationUpdate>()
    const attempts = new Map<string, RegistrationUpdate>()
    const missed = new Set<string>()

    // Compare the entire owned inventory, including IDs removed by an interrupted edit.
    const desired = new Map(mission.schedules.map(s => [s.id, s]))
    const moving = (s: MissionScheduleV3, receipt?: Registration) => {
      const source = withdrawing(batch, s.id)
      if (!source || !sameSchedule(source.schedule, s)) return false
      // A delete can await this batch. Pass back only an already resolved receipt.
      if (receipt?.automationID === source.automationID) source.fallback ??= receipt.oneShotDueAt
      return true
    }
    const kept = new Map<string, Automation.Info>()
    const pausedDeadlines = new Map<string, number>()
    const obsoleteReceipts = new Set<string>()
    const uncertain = new Set<string>()
    for (let pass = 0; live && pass < 2; pass++) {
      kept.clear()
      uncertain.clear()
      for (const rule of [...live].sort(registrationOrder)) {
        const id = ownedScheduleID(mission, rule)
        if (id === undefined) continue
        const schedule = desired.get(id)
        // An interrupted edit can still point at its previous cadence.
        // A different ID or generation cannot disprove a historical countdown.
        if (schedule?.automationID === rule.id && sameGeneration(schedule, rule) && rule.trigger.type !== "at") {
          obsoleteReceipts.add(rule.id)
        }
        // Failed registration can pause the calendar before its receipt is
        // confirmed. Leave that countdown for Resume to adopt across reloads.
        if (mission.status === "paused" && !mission.pendingStopSessionIDs && !isPausing(this.store.projectToken, mission.id)
          && schedule && unconfirmedCountdown(schedule) && matchesRule(schedule, rule)) continue
        if (allowActive && schedule?.enabled && !kept.has(id) && matchesRule(schedule, rule)) {
          kept.set(id, rule)
          continue
        }
        if (mission.status === "paused" && schedule?.enabled && schedule.trigger.type === "at"
          && schedule.lastTickAt === undefined && oneShotDeadline(schedule) === undefined
          && (!schedule.automationID || schedule.automationID === rule.id) && matchesRule(schedule, rule)) {
          const due = registrationDeadline(schedule, rule)
          if (due === undefined) throw new MissionStoreError("conflict", "Could not verify the Mission schedule deadline")
          if (!pausedDeadlines.has(id)) pausedDeadlines.set(id, due)
        }
        const current = await this.store.get(mission.id, true)
        if (!current || !sameCalendar(current, mission)) return current ?? mission
        const removed = previous
          ? await withScheduleActivity(this.store.projectToken, mission.id, id, "remove", () => this.removeOwned(mission, rule.id))
          : await this.retireRegistration(mission.id, id, rule.id)
        if (removed) continue
        if (previous) throw new MissionStoreError("conflict", `Could not remove schedule ${id}; retry the update`)
        uncertain.add(id)
      }
      if (!uncertain.size || pass) break
      // A refused removal may have succeeded. Retry only from a fresh inventory.
      const check = await this.listAutomations(mission.sessionID)
      if (!check) break
      live = check
    }

    // A native creation can outlive the write of its ID. Match the withdrawn
    // definition and generation; offline, never disprove a different receipt.
    const withdrawn = new Set<string>()
    for (const { rule, confirmed } of withdrawals?.values() ?? []) {
      const id = ownedScheduleID(mission, rule)
      const schedule = id && desired.get(id)
      if (!schedule || !matchesRule(schedule, rule)) continue
      if (live) {
        if (live.some(row => row.id === rule.id)) continue
      } else if (!confirmed || (schedule.automationID && schedule.automationID !== rule.id)) continue
      withdrawn.add(schedule.id)
    }

    for (const schedule of mission.schedules) {
      if (batch.transfer) return batch.transfer.moved
      if (this.signal?.aborted) return mission
      if (moving(schedule)) continue
      const want = allowActive && schedule.enabled
      if (!live && (!want || !withdrawn.has(schedule.id))) continue
      const keep = kept.get(schedule.id)
      // A refused replacement cannot fire for the surviving generation.
      // Only an ambiguous removal within that generation blocks restoration.
      const pendingRemoval = uncertain.has(schedule.id) && live?.some(rule =>
        ownedScheduleID(mission, rule) === schedule.id && sameGeneration(schedule, rule))
      if (!want && pendingRemoval) continue
      if (mission.status === "paused" && unconfirmedCountdown(schedule)) continue
      if (keep || !want || pendingRemoval) {
        const oneShotDueAt = keep ? registrationDeadline(schedule, keep) : schedule.oneShotDueAt ?? pausedDeadlines.get(schedule.id)
        // A missing legacy registration leaves its ID as the only evidence
        // that the duration already started. Preserve it through pause.
        if (!keep && awaitingDeadline(schedule) && oneShotDueAt === undefined) continue
        if (keep?.id !== schedule.automationID || oneShotDueAt !== schedule.oneShotDueAt) {
          automationUpdates.set(schedule.id, { automationID: keep?.id, oneShotDueAt })
        }
        continue
      }
      if (schedule.trigger.type === "at") {
        // A tick moving its coordinator carries its due time without a new registration.
        const due = oneShotDeadline(schedule)
        if (schedule.lastTickAt !== undefined) continue
        if (due !== undefined && !(due > this.now())) {
          // A missing one-shot may still be in flight. Only a withdrawal by
          // this failed edit proves we must retire it without inventing a tick.
          if (withdrawn.has(schedule.id) && !hasDueCaller(this.store.projectToken, mission, schedule, due)) {
            missed.add(schedule.id)
            automationUpdates.set(schedule.id, { automationID: undefined })
          }
          continue
        }
        if (awaitingDeadline(schedule) && !obsoleteReceipts.has(schedule.automationID!)) continue
      }
      // The old action lost authority on withdrawal, even if restoration
      // fails or its reply is lost. A due caller above keeps its own proof.
      const renewed = withdrawn.has(schedule.id) ? { generation: newScheduleGeneration() } : undefined
      if (!live) {
        attempts.set(schedule.id, { automationID: undefined, ...renewed })
        continue
      }
      const createdAt = schedule.trigger.type === "at" ? this.now() : undefined
      const action = renewed ? { ...schedule, ...renewed } : schedule
      const creation = this.createAutomation(mission.id, mission.sessionID, action).then(created => ({
        ...renewed, automationID: created?.id, oneShotDueAt: created && registrationDeadline(action, created, createdAt),
      }))
      batch.creations.set(schedule, creation)
      attempts.set(schedule.id, await creation)
    }

    // The move has already observed these registrations. Their absence during
    // cleanup says nothing about whether the original creation succeeded.
    for (const [id, receipt] of attempts) if (moving(desired.get(id)!, receipt)) attempts.delete(id)
    const observed = live && attempts.size && !this.signal?.aborted && !batch.transfer
      ? await this.confirmRegistrations(mission, attempts, batch) : undefined
    if (batch.transfer) return batch.transfer.moved
    if ((!attempts.size && !automationUpdates.size) || this.signal?.aborted) return observed?.current ?? mission
    const store = mission.deferredTicks?.length ? this.store.withReadRetry() : this.store
    return store.update(mission.id, undefined, cur => {
      if (cur.sessionID !== mission.sessionID || schedulesActive(cur) !== allowActive) return cur
      let failed = false
      let expired = false
      const schedules = cur.schedules.map(s => {
        const patch = attempts.get(s.id) ?? automationUpdates.get(s.id)
        if (!patch || moving(s, patch)) return s
        const before = desired.get(s.id)!
        const confirmed = attempts.has(s.id) ? observed?.current?.schedules.find(rule => rule.id === s.id) : undefined
        if (!sameSchedule(confirmed ?? before, s)) return s
        // A concurrent receipt outside the observed inventory supersedes this snapshot.
        if (s.automationID !== before.automationID) {
          const generation = s.generation ?? patch.generation
          if (!observed?.inventory.some(rule => rule.id === s.automationID && ownedScheduleID(cur, rule) === s.id
            && matchesRule({ ...s, generation }, rule))) return s
        }
        if (missed.has(s.id)) {
          if (s.automationID !== before.automationID) return s
          expired = true
          return { ...s, enabled: false, automationID: undefined, lastOutcome: "failed" as const }
        }
        if (attempts.has(s.id) && !patch.automationID) {
          failed = true
          return { ...s, ...patch, oneShotDueAt: patch.oneShotDueAt ?? s.oneShotDueAt, lastOutcome: "failed" as const }
        }
        return { ...s, ...patch, lastOutcome: s.lastTickAt === undefined && patch.automationID ? undefined : s.lastOutcome }
      })
      if (cur.status === "idle" && (expired || failed) && !cur.deferredTicks?.length) {
        // A consumed one-shot keeps its checkpoint, but only an unspent
        // rule (including shell work) can still launch another pass.
        const now = this.now()
        const remaining = schedules.filter(s => s.enabled && (s.trigger.type !== "at" || (s.lastTickAt === undefined
          && (s.automationID || moving(s) || (oneShotDeadline(s) ?? Infinity) > now))))
        if (expired && !remaining.length) return { ...cur, schedules, status: lastPassOutcome(cur) ?? "failed" }
        if (failed && !remaining.some(s => s.automationID || moving(s))) return { ...cur, schedules, status: "paused" }
      }
      return { ...cur, schedules }
    }, receiptPolicy)
  }

  cancelPrompts(missionID: string, reason?: "pause"): void {
    for (const controller of pendingPrompts.get(`${this.store.projectToken}:${missionID}`) ?? []) {
      if (reason !== "pause" || this.store.isOpening(controller)) controller.abort(reason)
    }
  }

  /** Notification refusal cannot invalidate an already stored report. */
  async notifyMission(mission: MissionDocV3, text: string, replay?: TreeReplay): Promise<boolean> {
    return await this.promptMission(mission, text, next => this.notifyMission(mission, text, next), replay).catch(() => undefined) === "queued"
  }

  interrupted(doc: MissionDocV3, since = doc.autonomy!.since) {
    for (const event of childInterrupts) {
      if (event.projectToken === this.store.projectToken && event.sessionID === doc.sessionID && event.created >= since) return true
    }
    return false
  }

  async autonomousAdmission(doc: MissionDocV3, options: {
    since?: number; waiting?: MissionDocV3; sharedBusyAt?: number; owner?: DeliveryOwner
  } = {}) {
    const { since = doc.autonomy!.since, waiting, sharedBusyAt, owner } = options
    const { sessionID } = doc
    if (!sessionID || this.signal?.aborted || activeRun(doc)?.shell) return "blocked"
    const checked = await this.store.assertCoordinator(doc).catch(error =>
      error instanceof MissionStoreError && error.code === "conflict" ? "blocked" as const : "unavailable" as const)
    if (typeof checked === "string") return checked
    if (checked.current.status !== "running" || checked.current.pendingStopSessionIDs) return "blocked"
    if (owner) {
      if (!sameDeliveryOwner(checked.current, owner)) return "changed"
      owner.inherited = checked.inherited
    }
    return this.store.verifyWakePath(checked.current, async () => {
      const info = await this.verifiedSession(sessionID, doc, undefined, true)
      if (info === "unavailable") return info
      const dispatch = doc.pendingInstruction && openingDispatches.get(doc.pendingInstruction.messageID)
      if (dispatch?.confirmed && dispatch.background) {
        const busyAt = info.time.busy !== undefined && DateTime.toEpochMillis(info.time.busy)
        if (busyAt !== dispatch.background.busyAt) dispatch.background = undefined
      }
      if (this.interrupted(doc, since)) return "blocked" as const
      const checkExecution = (session: Session.Info) => {
        const activity = this.activity(session)
        if (activity.busyAt !== sharedBusyAt) return "changed" as const
        if (!activity.busy) return "ended" as const
      }
      if (sharedBusyAt !== undefined) {
        const denied = checkExecution(info)
        if (denied) return denied
      }
      // A child report may beat the terminal event to the parent's lock.
      if (waiting) {
        const outcome = this.terminalOutcome(waiting, this.activity(info))
        if (outcome) return outcome
      }
      const profile = doc.profiles?.coordinator
      const checkGoal = async () => {
        let live = await this.readGoal(sessionID)
        if (live === "unavailable" && !this.interrupted(doc, since)) live = await this.readGoal(sessionID)
        if (this.interrupted(doc, since)) return "blocked" as const
        if (live === "unavailable" || this.signal?.aborted) return "unavailable" as const
        if (live?.status === "active") return "manual-goal" as const
        return "ready" as const
      }
      // Use the verified session snapshot. A manual Goal can appear between
      // switches, so guard each change as well as the final delivery.
      if (profile) {
        const denied = await this.switchExecution(info, profile, checkGoal)
        if (denied) return denied
      }
      const admission = await checkGoal()
      if (admission !== "ready" || sharedBusyAt === undefined) return admission
      // The execution can finish or be replaced during the profile and
      // Goal reads. Only its original hook can share a synthetic turn.
      const latest = await this.verifiedSession(sessionID, doc, undefined, true)
      return latest === "unavailable" ? latest : checkExecution(latest) ?? admission
    }, "launch")
  }

  async resumeAutonomous(doc: MissionDocV3) {
    if (await this.autonomousAdmission(doc) !== "ready") return false
    return this.runSafe(this.ctx.session.prompt({
      sessionID: Session.ID.make(doc.sessionID!), text: buildOpeningPrompt(doc, "Resume"), delivery: "queue",
    }).pipe(Effect.as(true)), false)
  }

  failedDelivery(missionID: string) {
    const store = this.store.forFailedDelivery(missionID)
    return { store, native: new MissionNativeBridge(this.ctx, store, this.now, this.signal) }
  }

  private sameOpeningAck(doc: MissionDocV3, ack: OpeningAck) {
    return !!doc.pendingInstruction && sameDeliveryOwner(doc, ack)
      && isDeepStrictEqual(ack.pendingInstruction, doc.pendingInstruction)
  }

  private openingAck(doc: MissionDocV3) {
    const key = `${this.store.projectToken}:${doc.id}`
    const ack = acknowledgements.get(key)
    return ack && this.sameOpeningAck(doc, ack) ? ack : undefined
  }

  private rememberOpening(doc: MissionDocV3, at?: number, created?: number, idle?: OpeningIdle, owner = deliveryOwner(doc)) {
    const { pendingInstruction, revision } = doc
    if (!pendingInstruction) return
    const key = `${this.store.projectToken}:${doc.id}`
    const existing = acknowledgements.get(key)
    const same = !!existing && this.sameOpeningAck(doc, existing)
    if (existing && !same && existing.revision > revision) return
    const previous = same ? existing : undefined
    const nextIdle = idle && previous?.idle
      ? (idle.observed >= previous.idle.observed ? idle : previous.idle)
      : idle ?? previous?.idle
    acknowledgements.set(key, {
      pendingInstruction,
      revision: same ? Math.max(existing.revision, revision) : revision,
      ...owner,
      at: at ?? previous?.at,
      created: created ?? previous?.created,
      idle: nextIdle,
      waitSince: previous?.waitSince,
    })
  }

  openingStart(doc: MissionDocV3, busyAt?: number, created?: number) {
    const state = doc.autonomy!
    const run = activeRun(doc)
    // An unsent opening waits for any ongoing work, even from before the pass.
    if (pendingText(doc) !== undefined) return 0
    // Only the exact execution that admitted a synthetic opening can
    // predate its send. A different execution must start after dispatch.
    if (state.sharedBusyAt !== undefined) return busyAt === state.sharedBusyAt ? busyAt : state.since
    // Input admitted by experimental.idle shares the native execution.
    // Its start may precede the synthetic turn, but never the pass.
    if (state.turns) return run?.startedAt ?? 0
    const dispatch = doc.pendingInstruction ? openingDispatches.get(doc.pendingInstruction.messageID) ?? this.openingAck(doc)
      : run && openingDispatches.get(run.id)
    return Math.max(created ?? dispatch?.created ?? dispatch?.at ?? state.openingSince ?? state.since, run?.startedAt ?? 0)
  }

  releaseOpening(doc: MissionDocV3) {
    const key = `${this.store.projectToken}:${doc.id}`
    const ack = acknowledgements.get(key)
    if (ack && doc.revision >= ack.revision && !this.openingAck(doc)) acknowledgements.delete(key)
    const state = doc.autonomy
    // The retry lock ends at suspension. Keep an unresolved completion
    // with its exact receipt so explicit Resume can verify it again.
    const saved = doc.pendingInstruction
    if (doc.status === "paused" && saved && doc.acknowledgedOpeningID === saved.messageID && state?.backgroundAt !== undefined) {
      const read = openingReads.get(openingReadKey(this.store.projectToken, doc.id, saved))
      const retained = this.openingAck(doc)?.idle
      const idle = read?.idle && (!retained || read.idle.observed >= retained.observed) ? read.idle : retained
      if (idle && !idle.owned && (!ack || doc.revision >= ack.revision)) {
        this.rememberOpening(doc, undefined, read?.proof?.created, { ...idle, pausedWait: idle.pausedWait ?? state.backgroundAt })
      }
    }
    if (!openingDispatches.size) return
    const run = activeRun(doc)
    const active = run && doc.status === "running" && !doc.pendingInstruction && state?.turns === 0
      && (state.phase === "working" || state.phase === "children") ? run.id : undefined
    for (const item of doc.runs) {
      if (item.id !== active) openingDispatches.delete(item.id)
    }
  }

  /** Queue the receipt under the project lock at revocation, before Resume
   * can read the branch. Keep the actual dispatch even if its reply was lost. */
  autonomousBrief(doc: MissionDocV3, text: string, emit: (doc: MissionDocV3) => void) {
    const saved = doc.pendingInstruction
    const messageID = saved ? SessionMessage.ID.make(saved.messageID) : SessionMessage.ID.create()
    const runID = activeRun(doc)!.id
    const brief = new OpeningBrief(messageID)
    brief.signal.addEventListener("abort", () => {
      if (brief.signal.reason !== "pause") return
      const start = openingDispatches.get(saved ? messageID : runID)?.at
      if (saved && start === undefined) return
      void this.store.update(doc.id, undefined, cur => {
        if (cur.sessionID !== doc.sessionID || activeRun(cur)?.id !== runID || !cur.autonomy
          || cur.autonomy.phase === "quota" || !isDeepStrictEqual(cur.pendingInstruction, saved)) return cur
        return { ...cur, pendingInstruction: saved ?? { sessionID: doc.sessionID!, runID, messageID, text },
          ...(start !== undefined && Number.isFinite(start) && !cur.autonomy.turns
            ? { autonomy: { ...cur.autonomy, openingSince: start } } : {}) }
      }, "retry").then(emit).catch(() => undefined)
    }, { once: true })
    return brief
  }

  private async recognizesOpening(saved: { sessionID: string; messageID: string }, signal = this.signal) {
    const sessionID = Session.ID.make(saved.sessionID)
    const messages = await this.runSafe(this.ctx.session.context({ sessionID }), undefined, signal)
    return messages?.some(message => message.id === saved.messageID)
  }

  // A coordinator can enter a child wait before the opening is acknowledged.
  // This still permits settling the receipt, never dispatching a new prompt.
  sameOpeningTurn(before: MissionDocV3, current: MissionDocV3, pausedWait?: number) {
    const state = current.autonomy
    return current.status === "running" && (state?.phase === "working" || state?.phase === "children")
      && state.turns === before.autonomy?.turns
      // Resume changes since, but preserves the exact acknowledged wait.
      && (pausedWait === undefined ? state.since === before.autonomy.since
        : state.backgroundAt === pausedWait && !!before.pendingInstruction && current.acknowledgedOpeningID === before.pendingInstruction.messageID)
      && this.sameCoordinator(before, current) && activeRun(current)?.id === activeRun(before)?.id
      && isDeepStrictEqual(current.pendingInstruction, before.pendingInstruction)
  }

  matchesOpeningCompletion(
    before: MissionDocV3, current: MissionDocV3, busyAt?: number,
    options: { owned?: boolean; wait?: number; allowCleared?: boolean } = { wait: before.autonomy?.backgroundAt },
  ) {
    const state = current.autonomy
    const waitMatches = options.owned
      || state?.backgroundAt === options.wait
      || (options.allowCleared && state?.backgroundAt === undefined)
    return !!before.pendingInstruction && !current.pendingInstruction && current.status === "running"
      && this.sameCoordinator(before, current) && activeRun(current)?.id === before.pendingInstruction.runID
      && (state?.phase === "working" || state?.phase === "children") && state.turns === before.autonomy?.turns
      && waitMatches
      && busyAt !== undefined && busyAt >= this.openingStart(current)
      // Resume keeps the original execution. Fence only a boundary that
      // actually moved while this hook was checking its session.
      && (state.since === before.autonomy.since || busyAt >= state.since)
  }

  private async openingMessage(doc: MissionDocV3, saved: NonNullable<MissionDocV3["pendingInstruction"]>) {
    const key = openingReadKey(this.store.projectToken, doc.id, saved)
    const read: OpeningRead = openingReads.get(key) ?? {}
    // Delivery and its timestamp can be published separately. Every reader
    // keeps the exact receipt while looking for a more precise boundary.
    const ack = this.openingAck(doc)
    if (ack || doc.acknowledgedOpeningID === saved.messageID) read.proof = { created: read.proof?.created ?? ack?.created }
    if (read.result) {
      // Resume may join after recognition, while the idle still checks
      // the session. Publish the original boundary before confirmation.
      if (read.restoring && read.proof && doc.autonomy) this.recognizeOpening(saved.messageID, read.proof.created, ack?.at)
      return read.result
    }
    const lookup = async () => {
      const sessionID = Session.ID.make(saved.sessionID)
      const lookupMessage = async () => {
        const messages = await this.runSafe(this.ctx.session.context({ sessionID }), undefined)
        if (!messages) return "unavailable" as const
        return messages.find(message => message.id === saved.messageID)
      }
      let message = await lookupMessage()
      // Take one fresh sample for a new undated ID or a joined idle.
      const incomplete = message && message !== "unavailable" ? !message.time?.created : read.idle
      if (incomplete && !read.proof && !read.restoring && !this.signal?.aborted) {
        const next = await lookupMessage()
        if (!message || message === "unavailable" || (next && next !== "unavailable")) message = next
      }
      if (message === "unavailable" && !read.proof) return message
      // A peer can recognize this exact message between restoration attempts.
      // An empty later snapshot cannot authorize another send.
      const proof = message && message !== "unavailable"
        ? { created: message.time?.created ? DateTime.toEpochMillis(message.time.created) : read.proof?.created }
        : read.proof
      if (!proof) {
        // Only a pre-dispatch sample needs proof of the original send.
        // A post-dispatch hook stays pending through publication retries.
        if (openingDispatches.get(saved.messageID)?.at === undefined) {
          if (read.restoring && read.idle) {
            if (read.unproved && read.unproved !== read.idle) read.unproved.discard(false)
            read.unproved = read.idle
          } else read.idle?.discard(false)
          read.idle = undefined
        }
        return
      }
      read.proof = proof
      // The exact message can disappear before the idle's session check or
      // wait write finishes. Neither operation determines delivery.
      if (doc.autonomy) {
        if (read.restoring) this.recognizeOpening(saved.messageID, proof.created, ack?.at)
        else this.rememberOpening(doc, undefined, proof.created)
      }
      if (read.unproved) {
        const at = openingDispatches.get(saved.messageID)?.at
        if (!read.idle && (at === undefined || (proof.created !== undefined && proof.created < at))) read.idle = read.unproved
        else read.unproved.discard(false)
        read.unproved = undefined
      }
      // The step checks its own execution and Goal even if this idle's
      // session read was unavailable. Only restoration must wait for both.
      if (read.idle) await this.recordOpeningIdles(doc, read)
      return proof
    }
    read.result = Promise.resolve().then(lookup)
    openingReads.set(key, read)
    try { return await read.result }
    finally {
      read.result = undefined
      if (!read.restoring && !read.checks) {
        if (!read.confirmed && read.proof && read.idle) {
          this.rememberOpening(doc, undefined, read.proof.created, read.idle)
          read.idle.discard(false)
          read.idle = undefined
        }
        releaseOpeningRead(key, read, this.signal?.aborted)
      }
    }
  }

  // Reentrant hooks return to the native reader. Verify each replacement
  // against its own execution unless another reader already took it over.
  private async recordOpeningIdles(doc: MissionDocV3, read: OpeningRead) {
    for (let attempt = 0; attempt < 2 && read.idle && !this.signal?.aborted && read.idle !== read.verifying; attempt++) {
      const idle: OpeningIdle = read.idle
      read.verifying = idle
      try {
        await this.recordOpeningIdle(doc, read, idle)
        if (this.signal?.aborted || (read.verifying && read.verifying !== idle) || read.idle === idle) return
      } finally {
        if (read.verifying === idle) read.verifying = undefined
      }
    }
  }

  private async recordOpeningIdle(doc: MissionDocV3, read: OpeningRead, idle: OpeningIdle) {
    const dispatch = openingDispatches.get(doc.pendingInstruction!.messageID)
    if (!read.proof && dispatch?.at === undefined && !read.confirmed && read.openingSince === undefined) return
    const boundary = read.confirmed
      ? this.openingStart(read.confirmed)
      : Math.max(this.openingStart(doc, undefined, read.proof?.created), read.openingSince ?? 0)
    const sample = await this.verifiedOpeningStart(doc, boundary, false, false, undefined, read)
    if (this.signal?.aborted || read.idle !== idle) return
    const start = typeof sample === "object" ? sample.busyAt : sample
    // The owner lookup may straddle a requeue in the same millisecond.
    // Only a dated original message can claim the earlier observation.
    if (dispatch?.monotonicAt !== undefined && idle.observed < dispatch.monotonicAt
      && !(dispatch.created !== undefined && dispatch.at !== undefined && dispatch.created < dispatch.at)) {
      if (read.unproved && read.unproved !== idle) read.unproved.discard(false)
      read.unproved = idle
      read.idle = undefined
      return
    }
    if (start === "unavailable") {
      idle.start = start
      return
    }
    if (start !== false && idle.at >= start) {
      idle.start = start
      if (read.confirmed) return
      const recorded = await idle.record(idle.pausedWait).catch(() => undefined)
      if (recorded === undefined) return
      read.recorded = recorded
      if (recorded) {
        // backgroundAt dates the write. Keep the actual execution start
        // until a late creation timestamp can validate that wait.
        read.waitSince = idle.owned && typeof sample === "object" ? sample.busyAt : undefined
        const ack = this.openingAck(doc)
        if (ack) ack.waitSince = read.waitSince
        if (dispatch) {
          dispatch.background = undefined
          dispatch.idle = true
        }
      }
      if (read.idle === idle) {
        read.idle = undefined
        idle.discard(recorded)
      }
      return
    }
    if (read.idle === idle) {
      read.idle = undefined
      idle.discard(false)
    }
  }

  private recognizeOpening(messageID: string, created?: number, at?: number) {
    const dispatch = openingDispatches.get(messageID) ?? { at }
    dispatch.refused = false
    dispatch.confirmed = true
    dispatch.created = created ?? dispatch.created
    openingDispatches.set(messageID, dispatch)
    return dispatch
  }

  private finishOpeningCheck(key: string, read: OpeningRead, doc?: MissionDocV3) {
    if (read.checks === 1 && !read.result && !read.restoring && !read.confirmed && read.proof && read.idle && doc) {
      this.rememberOpening(doc, undefined, read.proof.created, read.idle)
      read.idle.discard(false)
      read.idle = undefined
    }
    read.checks = (read.checks ?? 1) - 1
    if (read.checks) return
    read.drained?.()
    read.drained = undefined
    releaseOpeningRead(key, read, this.signal?.aborted)
  }

  async ownsExecution(doc: MissionDocV3, created: number, deferred = false, observe?: (busyAt: number) => void) {
    const saved = doc.pendingInstruction
    if (!saved) return this.acceptsOpeningSignal(doc, created, undefined, deferred, observe)
    // Both session.get and Goal.get can await an idle hook while the step
    // or terminal event holds the lifecycle lock. Join through both checks.
    const key = openingReadKey(this.store.projectToken, doc.id, saved)
    const read: OpeningRead = openingReads.get(key) ?? {}
    read.checks = (read.checks ?? 0) + 1
    openingReads.set(key, read)
    try {
      const accepted = await this.acceptsOpeningSignal(doc, created, undefined, deferred, observe)
      const goal = accepted === true ? await this.readGoal(saved.sessionID) : "unavailable"
      // The Goal gates accounting, not an independently verified idle.
      if (read.idle && !this.signal?.aborted) await this.recordOpeningIdles(doc, read)
      return accepted === "unavailable" ? accepted : !this.signal?.aborted && goal !== "unavailable" && goal?.status !== "active"
    } finally {
      // A joined hook has already returned to the native step. Its failed
      // observation belongs to the receipt, never to the next step.
      this.finishOpeningCheck(key, read, doc)
    }
  }

  /** Synthetic continuations can share the opening's native execution.
   * Check the busy timestamp against dispatch on the opening turn only. */
  async acceptsOpeningSignal(doc: MissionDocV3, created?: number, idle?: OpeningIdle, deferred = false, observe?: (busyAt: number) => void) {
    if (!doc.sessionID || !doc.autonomy || (created !== undefined && doc.autonomy.turns !== 0 && doc.autonomy.sharedBusyAt === undefined)
      || (doc.autonomy.phase !== "working" && doc.autonomy.phase !== "children")) return true
    if (pendingText(doc) !== undefined) return created === undefined
    // A hook can even precede the initial context check. Until dispatch,
    // only a message already in the session can own that execution.
    const saved = doc.pendingInstruction
    const dispatch = saved && openingDispatches.get(saved.messageID)
    let start = this.openingStart(doc)
    if (saved) {
      // Execution events and background work belong to the session even
      // while an ancestor blocks the next wake.
      const key = openingReadKey(this.store.projectToken, doc.id, saved)
      let ack = this.openingAck(doc)
      let recognized = !!ack || doc.acknowledgedOpeningID === saved.messageID
      let reserved: OpeningRead | undefined
      try {
        if (dispatch?.at === undefined) {
          const pending = openingReads.get(key)
          const hasRead = pending?.result || pending?.idle || pending?.checks || pending?.unproved
          const activate = idle && !idle.owned && doc.autonomy.backgroundAt === undefined && !hasRead && !ack?.idle
          if (doc.status !== "running") return false
          // A completion can reach this point before the first ownership
          // scan returns. Reserve the work check, never an isolated wake.
          if (idle?.owned && !hasRead) {
            reserved = pending ?? {}
            reserved.checks = 1
            openingReads.set(key, reserved)
          }
          const owner = await this.store.assertCoordinator(doc, activate ? "activate" : undefined).catch(() => undefined)
          if (!owner) {
            // Relay any authorized hook that joined our reservation while we waited.
            if (reserved?.idle && !reserved.result && reserved.checks === 1) {
              const read = reserved
              ack = this.openingAck(doc)
              const relayed = !!ack || doc.acknowledgedOpeningID === saved.messageID
              if (relayed) read.proof = { created: read.proof?.created ?? ack?.created }
              if (!this.signal?.aborted) {
                if (ack?.idle) {
                  if (!read.idle || ack.idle.observed > read.idle.observed) read.idle = ack.idle
                  ack.idle = undefined
                }
                read.recorded = false
                try {
                  if (relayed && read.proof?.created !== undefined) await this.recordOpeningIdles(doc, read)
                  else await this.openingMessage(doc, saved)
                } finally {
                  reserved = undefined
                  this.finishOpeningCheck(key, read, doc)
                }
                if (!read.restoring && read.proof) return "confirm" as const
              }
            }
            return false
          }
          if (this.sameOpeningTurn(doc, owner.current)) doc = owner.current
          ack = this.openingAck(doc)
          recognized = !!ack || doc.acknowledgedOpeningID === saved.messageID
          start = this.openingStart(doc)
        }
        if (idle) {
          // A native read can await this hook in another Location. Register
          // even the first idle until its session check and write have settled.
          const read: OpeningRead = reserved ?? openingReads.get(key) ?? {}
          let candidate = idle
          if (reserved?.idle && reserved.idle.observed > candidate.observed) candidate = reserved.idle
          if (ack?.idle) {
            if (candidate.observed < ack.idle.observed) {
              if (!reserved) return false
              candidate = ack.idle
            }
            ack.idle = undefined
          }
          if (recognized) read.proof = { created: read.proof?.created ?? ack?.created }
          const otherChecks = (read.checks ?? 0) - (reserved === read ? 1 : 0)
          const joining = Boolean(read.result || read.verifying || otherChecks > 0 || (reserved !== read && read.idle))
          if (read.unproved && candidate.observed < read.unproved.observed) return false
          read.unproved?.discard(false)
          read.unproved = undefined
          if (!read.idle || candidate.observed >= read.idle.observed) {
            const prev = read.idle
            candidate.adopt()
            read.idle = candidate
            if (prev !== candidate) prev?.discard(false)
          }
          if (joining) return false
          read.recorded = false
          if (!reserved) {
            read.checks = 1
            openingReads.set(key, read)
            reserved = read
          }
          let unresolved = false
          try {
            if (dispatch?.at !== undefined || read.confirmed || (recognized && read.proof?.created !== undefined)) await this.recordOpeningIdles(doc, read)
            else await this.openingMessage(doc, saved)
          } finally {
            unresolved = Boolean(read.idle)
            const done = reserved
            reserved = undefined
            this.finishOpeningCheck(key, done, doc)
          }
          // Hand an unresolved observation to the receipt's bounded retries.
          // Even a rejected execution can have proved the opening itself.
          if (!read.restoring && read.proof && (candidate !== idle || unresolved || !read.recorded)) return "confirm" as const
          return read.recorded ? "recorded" as const : false
        }
        if (dispatch?.at === undefined && ack?.created === undefined) {
          const message = await this.openingMessage(doc, saved)
          if (message && message !== "unavailable") start = this.openingStart(doc, undefined, message.created)
          else if (!recognized) return false
        }
      } finally {
        if (reserved) this.finishOpeningCheck(key, reserved, doc)
      }
    }
    if (start === Infinity) return false
    const boundary = await this.verifiedOpeningStart(doc, start, deferred, created === undefined, created, undefined, observe)
    if (typeof boundary !== "number") return boundary
    if (created !== undefined && created < boundary) return false
    return true
  }

  async retryOpeningStart(doc: MissionDocV3, options: { owned?: boolean; wait?: number; allowCleared?: boolean } = {}) {
    const current = await this.store.get(doc.id, true).catch(() => "unavailable" as const)
    if (current === "unavailable") return current
    if (!current || this.signal?.aborted || !this.sameOpeningTurn(doc, current)) return false
    if (!options.owned) {
      const expected = "wait" in options ? options.wait : doc.autonomy?.backgroundAt
      if (current.autonomy?.backgroundAt !== expected
        && !(options.allowCleared && current.autonomy?.backgroundAt === undefined)) return false
    }
    return this.verifiedOpeningStart(current, this.openingStart(current), true)
  }

  private async verifiedOpeningStart(doc: MissionDocV3, start: number, deferred = false, idle = false, created?: number, read?: OpeningRead, observe?: (busyAt: number) => void) {
    if (!doc.sessionID || start === Infinity) return false
    const verifying = read?.verifying
    const info = await this.sessionInfo(Session.ID.make(doc.sessionID), deferred ? false : "signal")
    if (this.signal?.aborted || read?.idle !== verifying) return false
    if (!info) return "unavailable" as const
    if (await this.verifySessionInfo(info, doc.sessionID, doc) === "unavailable") return false
    const busyAt = info.time.busy === undefined ? undefined : DateTime.toEpochMillis(info.time.busy)
    if (busyAt !== undefined && created !== undefined && busyAt > created) return false
    const saved = doc.pendingInstruction
    const current = saved && openingReads.get(openingReadKey(this.store.projectToken, doc.id, saved))
    // Confirmation can retire the dispatch during either native read. Only
    // the exact message's creation time can prove an earlier delivery.
    const provedAt = current?.proof?.created
    const boundary = doc.autonomy?.sharedBusyAt !== undefined || provedAt !== undefined
      ? this.openingStart(doc, busyAt, provedAt)
      : Math.max(start, this.openingStart(doc), current?.openingSince ?? 0)
    const activity = busyAt ?? created
    if (saved && activity !== undefined && activity < boundary) {
      const dispatch = openingDispatches.get(saved.messageID)
      if (read?.idle && dispatch && busyAt !== undefined &&
        (read.idle.owned || doc.autonomy?.backgroundAt !== undefined || dispatch.background)) {
        const owner = await this.store.assertCoordinator(doc).catch(() => undefined)
        if (!owner || this.signal?.aborted || !this.sameOpeningTurn(doc, owner.current)) return false
        if (read.idle !== verifying) return false
        dispatch.background = { busyAt, at: read.idle.owned ? read.idle.at : undefined }
      }
      // Never join our own read.
      if (current?.result || current?.proof || current?.confirmed) return false
      const message = await this.openingMessage(doc, saved)
      if (message === "unavailable") return "unavailable" as const
      if (message?.created === undefined || this.signal?.aborted) return false
      const original = this.openingStart(doc, undefined, message.created)
      if (activity < original) return false
      if (busyAt !== undefined) observe?.(busyAt)
      return read && busyAt !== undefined ? { busyAt } : busyAt ?? original
    }
    if (busyAt === undefined) return boundary
    if (busyAt < boundary) return false
    observe?.(busyAt)
    if (read) return { busyAt }
    if (idle && !saved && doc.autonomy) {
      const { busy, idleAt } = this.activity(info)
      if (busy || (idleAt ?? 0) > doc.autonomy.since) return { busyAt }
    }
    return busyAt
  }

  /** After dispatch or recognition, retries can only confirm the same message. */
  async restoreInstruction(
    observed: MissionDocV3, replay: TreeReplay | undefined,
    emit: (doc: MissionDocV3) => void, retry: (next: TreeReplay) => Promise<void>, mode: "recover" | "release" | "confirm",
    readFailure: "retry" | "rollback",
  ) {
    const { id } = observed
    const saved = observed.pendingInstruction!
    const active = (cur: MissionDocV3 | undefined): cur is MissionDocV3 =>
      cur?.status === "running" && isDeepStrictEqual(cur.pendingInstruction, saved) && cur.sessionID === saved.sessionID
      && activeRun(cur)?.id === saved.runID && this.sameCoordinator(observed, cur)
    const reload = async () => {
      const next = await this.store.get(id, true).catch(() => "unavailable" as const)
      return next === "unavailable" ? next : active(next) ? next : undefined
    }
    // A release may be the only wake. Retry its reads within the shared
    // budget; an explicit Resume can roll back before dispatch instead.
    const initial = await this.store.get(id, true).catch(error => {
      if (!openingDispatches.has(saved.messageID) && (readFailure === "rollback" || !observed.autonomy || error instanceof MissionStoreError)) throw error
      return "unavailable" as const
    })
    if (initial === "unavailable") return { unavailable: observed, readFailed: true }
    if (!active(initial)) return
    let doc: MissionDocV3 = initial
    const read = openingReads.get(openingReadKey(this.store.projectToken, id, saved))
    // A verified finish can replay against the same persisted wait after
    // confirmation. A new wait or a joined hook still needs recording first.
    const pendingIdle = () => read?.idle && (read.idle.pausedWait !== undefined || read.verifying !== read.idle || read.idle.owned || doc.autonomy?.backgroundAt === undefined)
    // The message lock has a single reader. An in-flight idle is neither
    // an unavailable sample nor a reason to spend a confirmation retry.
    let waited = false
    while (read?.checks && read.proof && pendingIdle()) {
      waited = true
      await new Promise<void>(resolve => { read.drained = resolve })
    }
    if (waited) {
      const fresh = await reload()
      if (fresh === "unavailable") return { unavailable: doc }
      if (!fresh) return
      doc = fresh
    }
    const ack = this.openingAck(doc)
    const owner = deliveryOwner(doc)
    const pending = openingDispatches.get(saved.messageID)
    // Keep sampling a joined context while its activity is unresolved.
    // openingMessage retains read.proof even if publication disappears.
    const proof = pending?.confirmed && !read?.proof ? pending : ack
      ?? (doc.acknowledgedOpeningID === saved.messageID ? { created: pending?.created } : undefined)
    if (read && ack?.idle) {
      if (!read.idle || ack.idle.observed > read.idle.observed) read.idle = ack.idle
      ack.idle = undefined
    }
    const inspect = async () => {
      const message = await this.openingMessage(doc, saved)
      return message && pendingIdle() ? "unavailable" as const : message
    }
    if (read && proof) read.proof = { created: read.proof?.created ?? proof.created }
    if (proof && read?.idle) {
      // The final retry can pause the pass. Make the receipt durable on
      // that path even when every check of the idle fails.
      if (ack) this.recognizeOpening(saved.messageID, ack.created, ack.at)
      const owner = await this.store.assertCoordinator(doc).catch(() => undefined)
      if (!owner || !this.sameOpeningTurn(doc, owner.current)) return { unavailable: doc }
      if (proof.created !== undefined) {
        await this.recordOpeningIdles(doc, read)
        if (pendingIdle()) return { unavailable: doc }
      }
    }
    let message = proof?.created !== undefined ? { created: proof.created } : await inspect()
    if (message === "unavailable") return { unavailable: doc }
    if (!message) {
      if (doc.autonomy?.phase === "children") return { blocked: doc }
      if (mode === "confirm" || pending) {
        // The last publication read may beat a post-dispatch session read.
        // Uncertainty preserves the pause, without claiming that activity.
        const uncertain = read?.idle && pending?.monotonicAt !== undefined && read.idle.observed >= pending.monotonicAt
        return pending?.refused && !pending.idle && !uncertain ? { refused: doc } : { blocked: doc }
      }
      const brief = doc.autonomy ? this.autonomousBrief(doc, saved.text, emit) : new OpeningBrief(SessionMessage.ID.make(saved.messageID))
      const delivery = await this.promptMission(doc, saved.text, retry, replay, brief, owner)
      if (delivery === "unavailable") return { unavailable: doc }
      if (delivery === "manual-goal") return { blocked: doc }
      const dispatch = openingDispatches.get(saved.messageID)
      // Classify the attempt before any fallible persistence or readback.
      // A precise receipt or admissible idle supersedes a startup refusal.
      if (dispatch) {
        dispatch.confirmed ||= delivery === "queued"
        dispatch.refused = !dispatch.confirmed && delivery === "refused" && mode === "recover"
      }
      // An ancestor can revoke the send without pausing this document.
      // Preserve the boundary before the message lock releases its copy.
      if (delivery !== "queued" && dispatch?.at !== undefined && doc.autonomy) {
        const openingSince = dispatch.at
        const retained = await this.store.update(id, undefined, cur => {
          if (!this.sameOpeningTurn(doc, cur)) return cur
          return { ...cur, autonomy: { ...cur.autonomy!, openingSince } }
        }, "retry").catch(() => undefined)
        // The shared dispatch still owns the boundary. Keep it through
        // confirmation instead of authorizing a second send on a failed write.
        if (!retained) return { unconfirmed: doc }
        emit(retained)
        // Unloading cancels the caller's wait, not necessarily the queued
        // message. A surviving Location must still allow publication.
        if (delivery === "cancelled" && this.signal?.aborted) return { unconfirmed: doc }
      }
      if (delivery === "refused" && doc.autonomy) {
        if (this.interrupted(doc)) return
        if (!dispatch) return { refused: doc } // Profile refused before dispatch.
        // A lost reply can precede publication. Retry the read, never the send.
        message = await inspect()
        if (!message || message === "unavailable") {
          await setImmediate()
          message = await inspect()
        }
        if (message === "unavailable" || !message) return { unconfirmed: doc }
      } else if (delivery !== "queued") return
    }
    let hold = false
    if (message && doc.autonomy) {
      // Recognition proves delivery, not current ownership. Never change
      // profiles or send again while checking a known message.
      this.recognizeOpening(saved.messageID, message.created, ack?.at)
      const check = await this.autonomousAdmission({ ...doc, profiles: undefined }, { owner })
      if (check === "unavailable") return { unavailable: doc }
      if (check === "manual-goal" || (replay && check !== "ready")) return { blocked: doc }
      // A suspended ancestor defers admission beyond the shared retry.
      // Keep the proof on the exact opening until the next release.
      hold = check !== "ready"
    }
    if (pendingIdle() || read?.result) return { unavailable: doc }
    // The exact ID may have been delivered before a refused duplicate.
    // Its timestamp identifies that original execution, not the later attempt.
    const { at, created } = openingDispatches.get(saved.messageID) ?? ack ?? {}
    const dispatchAt = at !== undefined && created !== undefined && created < at ? undefined : at
    if (hold && doc.acknowledgedOpeningID === saved.messageID &&
      (created === undefined || created === doc.autonomy?.openingSince)) return
    // Work can predate the receipt itself or have survived a reload.
    // Recover its native boundary when no in-process reader observed it.
    let waitSince = read?.waitSince ?? this.openingAck(doc)?.waitSince ?? ack?.waitSince
    const resolveWaitSince = async (target: MissionDocV3) => {
      waitSince = read?.waitSince ?? this.openingAck(target)?.waitSince ?? ack?.waitSince
      if (waitSince !== undefined || target.autonomy?.backgroundAt === undefined) return true
      const info = await this.verifiedSession(saved.sessionID, target, undefined, true)
      if (info === "unavailable" || pendingIdle() || read?.result) return false
      waitSince = read?.waitSince ?? Math.min(target.autonomy.backgroundAt, this.activity(info).busyAt ?? Infinity)
      return true
    }
    if (created !== undefined && !await resolveWaitSince(doc)) return { unavailable: doc }
    if (hold && created !== undefined) this.rememberOpening(doc, dispatchAt, created, undefined, owner)
    let delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince)
    if (delivered && typeof delivered === "object" && "verify" in delivered) {
      doc = delivered.verify
      if (!await resolveWaitSince(doc)) return { unavailable: doc }
      delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince)
      if (delivered && typeof delivered === "object" && "verify" in delivered) return { unavailable: doc }
    }
    if (delivered === "unavailable") {
      // The exact message was recognized or positively queued. Share its
      // proof before releasing the message lock to a peer or a bounded retry.
      this.rememberOpening(doc, dispatchAt, created, undefined, owner)
      return { unavailable: doc }
    }
    if (delivered) {
      // Capture the committed confirmation so any in-flight or replacement
      // idle still attached to this read replays against it.
      if (read) {
        read.confirmed = delivered
        const info = openingDispatches.get(saved.messageID)
        read.openingSince = info?.created ?? info?.at ?? read.openingSince
      }
      return { delivered }
    }
  }

  private async confirmInstruction(doc: MissionDocV3, saved: NonNullable<MissionDocV3["pendingInstruction"]>,
    emit: (doc: MissionDocV3) => void, hold: boolean, dispatchAt?: number, created?: number, waitSince?: number) {
    if (!doc.autonomy && this.signal?.aborted) return
    // Resume acknowledges earlier outcomes, even while the original
    // dispatch is still shared. Its execution can predate that Resume.
    const since = Math.max(doc.autonomy?.since ?? 0, dispatchAt ?? 0)
    let verify: MissionDocV3 | undefined
    const updated = await this.store.confirmOpening(doc.id, cur => {
      if (!doc.autonomy) {
        if (!isDeepStrictEqual(cur.pendingInstruction, saved) || !this.sameCoordinator(doc, cur) || activeRun(cur)?.id !== saved.runID) return cur
        return { ...cur, pendingInstruction: undefined }
      }
      if (!this.sameOpeningTurn(doc, cur)) return cur
      // Publish the new execution boundary with the queue receipt so a peer
      // cannot mistake the old daemon's inactivity for this prompt's end.
      const autonomy = cur.autonomy!
      // A concurrent hook may have persisted backgroundAt without a native
      // busyAt after our initial read. Abort cleanly so the caller verifies it.
      if (created !== undefined && waitSince === undefined && autonomy.backgroundAt !== undefined) {
        verify = cur
        throw new Error("verify opening background")
      }
      const held = hold || this.interrupted(cur)
      const openingSince = held || created !== undefined ? this.openingStart(cur, undefined, created) : dispatchAt ?? autonomy.openingSince
      const confirmed = { ...autonomy, openingSince }
      const dispatch = openingDispatches.get(saved.messageID)
      // The old wait can share the millisecond of a successful requeue.
      // Only a hook verified against this send can renew that wait.
      if (openingSince !== undefined && autonomy.backgroundAt !== undefined) {
        const inherited = dispatchAt === autonomy.backgroundAt && dispatch?.monotonicAt !== undefined && !dispatch.idle
        if (inherited || (waitSince ?? autonomy.backgroundAt) < openingSince) confirmed.backgroundAt = undefined
      }
      // The acknowledgement survives Location unload. A reserved user
      // interrupt still owns the pause, even while its FIFO handler waits.
      if (held) {
        return { ...cur, acknowledgedOpeningID: saved.messageID, autonomy: confirmed }
      }
      const work = dispatch?.background
      confirmed.since = since
      if (work && created !== undefined && openingSince !== undefined && work.busyAt >= openingSince) {
        confirmed.backgroundAt = work.at === undefined ? undefined : renewedBackgroundAt(autonomy, work.at)
      }
      return { ...cur, pendingInstruction: undefined, autonomy: confirmed }
    }, cur => this.interrupted(cur)).catch(error => {
      if (verify) return { verify } as const
      if (!doc.autonomy) throw error
      return "unavailable" as const
    })
    if (updated === "unavailable" || "verify" in updated) return updated
    emit(updated)
    // The execution can finish before either context recognition or the
    // queue acknowledgement. Recheck only the execution we just confirmed.
    if (doc.autonomy && updated.status === "running" && !updated.pendingInstruction
      && updated.sessionID === saved.sessionID && activeRun(updated)?.id === saved.runID
      && updated.autonomy?.since === since && updated.autonomy.turns === doc.autonomy.turns
      && (updated.autonomy.phase === "working" || updated.autonomy.phase === "children")) {
      return updated
    }
  }

  /** A native control read can await the launch itself. Recheck the pass
   * during replay, when the reservation's actual outcome is visible. */
  async promptMission(
    mission: MissionDocV3, text: string, retry: (replay: TreeReplay) => Promise<unknown>, replay?: TreeReplay, brief?: OpeningBrief,
    owner?: DeliveryOwner,
  ): Promise<"queued" | "cancelled" | "deferred" | "revoked" | "refused" | "unavailable" | "manual-goal"> {
    const freshRunID = brief && mission.autonomy && !mission.pendingInstruction ? activeRun(mission)?.id : undefined
    if (!mission.sessionID || mission.status !== "running") {
      this.clearOpeningReservation(freshRunID)
      return "cancelled"
    }
    const key = `${this.store.projectToken}:${mission.id}`
    const pending = pendingPrompts.get(key) ?? new Set<AbortController>()
    pendingPrompts.set(key, pending)
    const controller = brief ?? new AbortController()
    pending.add(controller)
    const release = brief ? this.store.watchOpening(mission.id, controller) : undefined
    const revoke = () => controller.abort("pause")
    if (brief && mission.autonomy) {
      if (this.signal?.aborted) revoke()
      else this.signal?.addEventListener("abort", revoke, { once: true })
    }
    let deferred = false
    let handoff = false
    try {
      if (controller.signal.aborted) return "revoked"
      const admission = await withMissionLifecycleLock(this.store.projectToken, mission.id, async () => {
        // Retry the admission read, never the opening itself.
        const doc = brief
          ? await this.store.get(mission.id, true).catch(() => "unavailable" as const)
          : await this.store.get(mission.id, !!replay)
        if (doc === "unavailable") return doc
        if (doc?.status === "running" && (doc.parentID || brief?.messageID)) {
          return this.store.assertCoordinator(doc, brief ? "activate" : "notify", brief).catch(error => {
            if (error instanceof MissionAncestorConflict && !error.stopping) {
              // Suspension may predate path registration. Record the same
              // revocation as a suspension during the native send.
              brief?.abort("pause")
              return "refused" as const
            }
            if (brief && !(error instanceof MissionStoreError)) return "unavailable" as const
            return error instanceof MissionStoreError && error.code === "conflict" ? undefined : "refused" as const
          })
        }
        return { current: doc, suspendedCalendar: false }
      }, { replay, duringControl: async () => {
        deferred = deferForTree(this.store.projectToken, mission.id, retry)
        return undefined
      } })
      if (mission.autonomy && brief && this.interrupted(mission)) revoke()
      if (deferred) return "deferred"
      if (mission.autonomy && brief?.signal.reason === "pause") return "revoked"
      if (admission === "refused" || admission === "unavailable") {
        handoff = !this.signal?.aborted
        return admission
      }
      if (!admission) return "cancelled"
      const { current, suspendedCalendar } = admission
      if (current?.status !== "running" || current.sessionID !== mission.sessionID
        || activeRun(current)?.id !== activeRun(mission)?.id) return "cancelled"
      const signal = this.signal ? AbortSignal.any([controller.signal, this.signal]) : controller.signal
      const sessionID = Session.ID.make(mission.sessionID)
      const saved = mission.pendingInstruction
      const restoring = saved && brief?.messageID === saved.messageID
      if (brief && current.autonomy) {
        if (!canSettleOpening(current) || !isDeepStrictEqual(current.pendingInstruction, saved)) return "cancelled"
        const check = await this.autonomousAdmission(current, { owner })
        // The event FIFO may be waiting behind another session's usage.
        // Revoke while the opening still owns its message and controller.
        if (this.interrupted(current)) revoke()
        if (signal.aborted) return signal.reason === "pause" ? "revoked" : "cancelled"
        if (check === "manual-goal" || check === "unavailable" || check === "refused") {
          handoff = !this.signal?.aborted
          return check
        }
        if (check !== "ready") return "cancelled"
      } else if (restoring || suspendedCalendar) {
        if (suspendedCalendar && (current.goal?.childWait || current.pendingStopSessionIDs
          || !activeRun(current))) return "cancelled"
        // The coordinator inventory can race a replacement. Verify the goal
        // last, while the opening still watches its ancestry.
        if (restoring && !isDeepStrictEqual(current.pendingInstruction, saved)) return "cancelled"
        const goalID = restoring ? saved.goalID : current.goal?.goalID
        const checkGoal = async () => {
          const live = await this.readGoal(sessionID)
          if (signal.aborted) return "blocked" as const
          if (live === "unavailable") return live
          if (live?.status !== "active" || (goalID ? live.id !== goalID : !issuedGoal(current, live) && !matchesOpening(current, live))) return "blocked" as const
          return "ready" as const
        }
        const profile = restoring && current.profiles?.coordinator
        if (profile) {
          const info = await this.verifiedSession(sessionID, current)
          if (info === "unavailable") return info
          const denied = await this.switchExecution(info, profile, checkGoal)
          if (denied) return denied === "blocked" ? "cancelled" : denied
        }
        const verified = await checkGoal()
        if (verified !== "ready") return verified === "blocked" ? "cancelled" : verified
      }
      // Profile and Goal verification may outlive an earlier execution.
      // Only activity starting at dispatch belongs to this opening.
      if (brief && current.autonomy) {
        // A peer may have proved delivery inside the last Goal read.
        // Keep its execution boundary, including an undated receipt.
        if (restoring) {
          const read = openingReads.get(openingReadKey(this.store.projectToken, current.id, saved))
          if (read?.idle || read?.result) return "unavailable"
          if (read?.proof) return "queued"
        }
        const key = restoring ? saved.messageID : activeRun(current)?.id
        if (key) openingDispatches.set(key, { at: this.now(), monotonicAt: nextObservation() })
      }
      const prompt = this.ctx.session.prompt({
        sessionID, text, delivery: "queue", ...(suspendedCalendar ? { resume: false } : {}),
        ...(brief?.messageID ? { id: brief.messageID } : {}),
      }).pipe(Effect.as(true))
      const sent = await this.runSafe(brief ? Effect.provideService(prompt, Scheduler.Scheduler, brief.scheduler) : prompt, false, signal)
      if (sent) return "queued"
      // A fresh autonomous opening has no stored receipt. Publication can
      // trail a lost reply; retry only the lookup, never the prompt.
      if (!signal.aborted && current.autonomy && !saved && brief?.messageID) {
        const opening = { sessionID, messageID: brief.messageID }
        let accepted = await this.recognizesOpening(opening, signal)
        if (!accepted && !signal.aborted) {
          await setImmediate()
          accepted = await this.recognizesOpening(opening, signal)
        }
        if (accepted && !signal.aborted) return "queued"
      }
      if (!signal.aborted) return "refused"
      return signal.reason === "pause" ? "revoked" : "cancelled"
    } finally {
      if (!deferred && !handoff) this.clearOpeningReservation(freshRunID)
      this.signal?.removeEventListener("abort", revoke)
      release?.()
      pending.delete(controller)
      if (!pending.size) pendingPrompts.delete(key)
    }
  }

  private async sessionInfo(id: Session.ID, retry: boolean | "signal") {
    const read = () => this.runSafe(this.ctx.session.get({ sessionID: id }).pipe(Effect.map(value => value as Session.Info | undefined)), undefined)
    const info = await read() ?? (retry && !this.signal?.aborted ? await read() : undefined)
    if (info || retry !== "signal" || this.signal?.aborted) return info
    // Let publication complete before the last read. A failed identity
    // check below never retries, and an unavailable sample proves nothing.
    await setImmediate()
    return read()
  }

  /** Retry only the initial read. A refused switch cannot authorize a wake. */
  async applyExecution(sessionID: string, execution: MissionExecutionV3 | undefined, retryRead = false): Promise<void | "unavailable"> {
    if (!execution?.agent && !execution?.model) return
    const info = await this.sessionInfo(Session.ID.make(sessionID), retryRead)
    if (!info || info.id !== sessionID) return "unavailable"
    if (await this.switchExecution(info, execution)) return "unavailable"
  }

  private async switchExecution(
    info: Session.Info, execution: MissionExecutionV3, check?: () => Promise<"ready" | "blocked" | "unavailable" | "manual-goal">,
  ): Promise<void | "blocked" | "unavailable" | "manual-goal" | "refused"> {
    const id = info.id
    const { agent, model } = executionCreateFields(execution)
    if (agent && info.agent !== agent) {
      const gate = check && await check()
      if (gate && gate !== "ready") return gate
      if (!await this.runSafe(this.ctx.session.switchAgent({ sessionID: id, agent }).pipe(Effect.as(true)), false)) return "refused"
    }
    if (model && (info.model?.providerID !== model.providerID || info.model?.id !== model.id || info.model?.variant !== model.variant)) {
      const gate = check && await check()
      if (gate && gate !== "ready") return gate
      if (!await this.runSafe(this.ctx.session.switchModel({ sessionID: id, model }).pipe(Effect.as(true)), false)) return "refused"
    }
  }

  /** One retry for an unavailable read and one for a concurrent idle. Tree
   * reservations already coalesce their own hooks and invalidate via current. */
  async idleActivity(missionID: string, sessionID: string, goal: Goal.State | null, current?: () => boolean) {
    const read = { renewed: false }
    const key = `${this.store.projectToken}:${missionID}`
    if (!current) idleReads.set(key, read)
    try {
      let failed = false
      const sample = async () => {
        const activity = await this.sessionActivity(sessionID)
        if (activity !== "unavailable" || failed || (current && !current())) return activity
        failed = true
        return this.sessionActivity(sessionID)
      }
      let activity = await sample()
      if (read.renewed) activity = await sample()
      if (activity === "unavailable" || (current && !current())) return
      const retried = failed || read.renewed
      if (retried) {
        // A replacement may have appeared while the second session read was in flight.
        const live = await this.readGoal(sessionID)
        if (live === "unavailable" || (current && !current())) return
        // A hook can overtake a paused goal's removal. Settle the live outcome,
        // never the failure from the obsolete snapshot or a replacement goal.
        if (read.renewed && !live) goal = live
        else if (live?.id !== goal?.id || live?.status !== goal?.status || live?.updatedAt !== goal?.updatedAt) return
      }
      return { ...activity, notified: read.renewed, retried, goal }
    } finally {
      if (!current) idleReads.delete(key)
    }
  }

  async verifiedSession(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string, retryRead = false): Promise<Session.Info | "unavailable"> {
    const info = await this.sessionInfo(Session.ID.make(sessionID), retryRead)
    if (!info || (expectedDirectory !== undefined && info.location?.directory !== expectedDirectory)) return "unavailable"
    return this.verifySessionInfo(info, sessionID, owner)
  }

  private async verifySessionInfo(info: Session.Info, sessionID: string, owner?: MissionDocV3): Promise<Session.Info | "unavailable"> {
    const marker = info.metadata?.["codenomad.mission"]
    if (owner) {
      if (info.id !== sessionID || !ownedByProject(info.projectID, info.location?.directory, owner.projectID, owner.projectCanonical)) {
        return "unavailable"
      }
      if (sessionID === owner.sessionID && owner.adoptedMarkerID) {
        if (coordinatorMarkerID(marker) !== owner.adoptedMarkerID) return "unavailable"
      } else if (marker !== undefined && (!Predicate.isObject(marker) || marker.missionID !== owner.id)) return "unavailable"
    }
    if (owner && info.parentID) {
      // A migrated coordinator may itself be a child of the parent Mission's coordinator.
      const expected = sessionID !== owner.sessionID ? owner.sessionID
        : owner.nativeParentSessionID !== undefined ? owner.nativeParentSessionID
        : owner.parentID && (await this.store.get(owner.parentID))?.sessionID
      if (info.parentID !== expected) return "unavailable"
    }
    return info
  }

  /** An event may be the only delivery to a surviving Location. Retry the
   * session read once, never a failed identity check or the event itself. */
  async ownsEventSession(sessionID: string, owner: MissionDocV3, directory: string) {
    return await this.verifiedSession(sessionID, owner, directory, true) !== "unavailable"
  }

  sameCoordinator(before: MissionDocV3, after: MissionDocV3) {
    return before.sessionID === after.sessionID && before.adoptedMarkerID === after.adoptedMarkerID
      && before.nativeParentSessionID === after.nativeParentSessionID
  }

  /** Whether the session is executing (its latest execution started after the previous one ended), and when it last went idle. */
  async sessionActivity(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string): Promise<{
    busy: boolean; busyAt?: number; idleAt?: number; outcome?: Session.Info["outcome"]
  } | "unavailable"> {
    const info = await this.verifiedSession(sessionID, owner, expectedDirectory)
    if (info === "unavailable") return info
    return this.activity(info)
  }

  private activity(info: Session.Info) {
    const busyAt = info.time.busy === undefined ? undefined : DateTime.toEpochMillis(info.time.busy)
    const idleAt = info.time.idle === undefined ? undefined : DateTime.toEpochMillis(info.time.idle)
    return { busy: busyAt !== undefined && (idleAt === undefined || busyAt > idleAt), busyAt, idleAt, outcome: info.outcome }
  }

  terminalOutcome(doc: MissionDocV3, activity: { idleAt?: number; busyAt?: number; outcome?: Session.Info["outcome"] }) {
    const start = this.openingStart(doc, activity.busyAt)
    // Resume acknowledges any earlier failure or interruption.
    if (activity.idleAt === undefined || activity.idleAt <= Math.max(start, doc.autonomy!.since)
      || (activity.busyAt ?? start) < start || (activity.busyAt ?? start) > activity.idleAt) return
    if (activity.outcome === "failed" || activity.outcome === "interrupted") return activity.outcome
  }

  async interruptAssignedSession(sessionID: string, owner: MissionDocV3, retryBusy = false) {
    const info = await this.verifiedSession(sessionID, owner, undefined, true)
    if (info === "unavailable") return false
    const before = this.activity(info)
    if (sessionID === owner.sessionID) markGoalControl(this.store.projectToken, owner.id, "interrupt")
    if (!retryBusy || !before.busy) return this.interruptSession(sessionID)
    if (await this.interruptSession(sessionID)) return true
    // The failed pass still holds the assignment reservation. Retry only
    // while the same native execution and its parent are both verified.
    const current = await this.sessionActivity(sessionID, owner)
    if (current === "unavailable" || !current.busy || current.busyAt !== before.busyAt) return false
    return this.interruptSession(sessionID)
  }

  async interruptSession(sessionID: string): Promise<boolean> {
    const result = await this.runSafe(this.ctx.session.interrupt({ sessionID: Session.ID.make(sessionID) }), undefined)
    if (!result) return false
    if (result.interrupted) return true
    // A previous attempt can already have interrupted this session.
    const activity = await this.sessionActivity(sessionID)
    return activity !== "unavailable" && !activity.busy
  }

  removeSession(sessionID: string): Promise<void> {
    return this.runSafe(
      this.ctx.session.remove({ sessionID: Session.ID.make(sessionID) }).pipe(Effect.as(undefined)),
      undefined,
    )
  }
}
