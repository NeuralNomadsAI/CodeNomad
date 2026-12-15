import { randomBytes } from "node:crypto"
import { isDeepStrictEqual } from "node:util"
import { Automation } from "@opencode/schema/automation"
import { DateTime } from "effect"
import type { Registration } from "./registration-batches"
import { MISSION_TICK_CODE, stripScheduleServerFields } from "./runtime-format"
import { hubSlot } from "./runtime-hub"
import { activeShellRuns } from "./runtime-locks"
import {
  beforeFirstPass,
  lastAdmittedRun,
  matchesDeferredTick,
  projectTokenFor,
  type MissionDocV3,
  type MissionScheduleV3,
} from "./schema"
import { MissionStoreError } from "./store"

export function absoluteDueAt(trigger: MissionScheduleV3["trigger"]): number | undefined {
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
export type DueCaller = { project: string; mission: string; session: string; schedule: string; origin?: string; generation?: number; receivedAt: number }
export const dueCallers = hubSlot("helpers.dueCallers", () => new Set<DueCaller>())

export function hasDueCaller(project: string, mission: MissionDocV3, schedule: MissionScheduleV3, due: number) {
  return [...dueCallers].some(call => call.project === project && call.mission === mission.id
    && call.session === mission.sessionID && call.schedule === schedule.id
    && (!call.origin || call.origin === schedule.automationID)
    && (call.generation === undefined || call.generation === (schedule.generation ?? 0))
    && call.receivedAt >= due)
}

export function coordinatorLaunches(child: MissionDocV3, project: string, registered = true) {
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

export function registrationDeadline(schedule: MissionScheduleV3, rule: Automation.Info, createdAt?: number): number | undefined {
  if (schedule.trigger.type !== "at") return
  if (rule.nextDueAt !== undefined) return DateTime.toEpochMillis(rule.nextDueAt)
  if (rule.trigger.type === "at" && rule.trigger.at !== schedule.trigger.at) return absoluteDueAt(rule.trigger)
  if ((!schedule.automationID || rule.id === schedule.automationID) && schedule.oneShotDueAt !== undefined) return schedule.oneShotDueAt
  return countdownDeadline(schedule.trigger.at, rule, createdAt)
}

export function countdownDeadline(value: string, rule: Automation.Info, createdAt?: number) {
  const at = value.trim()
  if (!at.startsWith("in ") || typeof Automation.durationMillis !== "function") return
  const start = rule.time?.created !== undefined ? DateTime.toEpochMillis(rule.time.created) : createdAt
  if (start === undefined) return
  const delay = Automation.durationMillis(at.slice(3).trim())
  if (delay._tag === "Some" && delay.value >= 0 && Number.isSafeInteger(start + delay.value)) return start + delay.value
}

export function ownedScheduleID(mission: MissionDocV3, rule: Automation.Info): string | undefined {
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

export function actionGeneration(rule: Automation.Info) {
  const args = rule.action.type === "code" && rule.action.args
  return args && typeof args === "object" && "generation" in args ? args.generation : undefined
}

export type RegistrationUpdate = Registration & Pick<MissionScheduleV3, "generation">
// An attempted withdrawal needs reconciliation. Only a confirmed one
// can invalidate a stored receipt without a fresh inventory.
export type EditWithdrawal = { rule: Automation.Info; confirmed: boolean }
export type EditWithdrawals = ReadonlyMap<string, EditWithdrawal>
export type CalendarPlan = { remaining?: boolean; settle: (doc: MissionDocV3) => MissionDocV3 }

export function sameGeneration(schedule: MissionScheduleV3, rule: Automation.Info) {
  return (actionGeneration(rule) ?? 0) === (schedule.generation ?? 0)
}

export function matchesRule(schedule: MissionScheduleV3, rule: Automation.Info): boolean {
  return sameGeneration(schedule, rule) && matchesDefinition(schedule, rule)
}

export function matchesDefinition(schedule: MissionScheduleV3, rule: Automation.Info): boolean {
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

export function unconfirmedCountdown(s: MissionScheduleV3) {
  return s.enabled && s.trigger.type === "at" && s.lastTickAt === undefined && !s.automationID && s.lastOutcome === "failed"
}

export function awaitingDeadline(s: MissionScheduleV3) {
  return s.enabled && s.trigger.type === "at" && s.lastTickAt === undefined && !!s.automationID && oneShotDeadline(s) === undefined
}

/** An edit must follow the same countdown across both inventory reads.
 * Without a saved ID only a unique action in this generation can identify it. */
export function countdownRegistration(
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

export function isActiveRegistration(rule: Automation.Info) {
  return rule.status !== "done" && rule.status !== "paused"
}

export function isConsumedOneShot(schedule: MissionScheduleV3) {
  return schedule.trigger.type === "at" && schedule.lastTickAt !== undefined
}

export function hasPendingDeferredTick(doc: MissionDocV3, schedule: MissionScheduleV3) {
  return !!doc.deferredTicks?.some(tick => matchesDeferredTick(doc, schedule, tick))
}

/** Preserve an intact action, including a native countdown normalized to UTC. */
export function reactivatedSchedules(doc: MissionDocV3, live: readonly Automation.Info[]) {
  return doc.schedules.map(s => {
    if (!s.enabled || awaitingDeadline(s)) return s
    if (isConsumedOneShot(s)) return s.automationID ? { ...s, automationID: undefined } : s
    const retained = live.some(rule => ownedScheduleID(doc, rule) === s.id && isActiveRegistration(rule) && matchesRule(s, rule))
    return retained ? s : { ...s, generation: newScheduleGeneration(), automationID: undefined }
  })
}

// Independent plugin instances must keep the same registration regardless
// of inventory order. Preserve the earliest active countdown.
export function registrationOrder(a: Automation.Info, b: Automation.Info) {
  const created = (rule: Automation.Info) => rule.time?.created ? DateTime.toEpochMillis(rule.time.created) : Infinity
  return Number(b.status === "active") - Number(a.status === "active")
    || created(a) - created(b) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
}

export function schedulesActive(doc: MissionDocV3) {
  return doc.status === "running" || doc.status === "idle"
}

export function sameCalendar(a: MissionDocV3, b: MissionDocV3) {
  return a.sessionID === b.sessionID && schedulesActive(a) === schedulesActive(b) && isDeepStrictEqual(a.schedules, b.schedules)
}

export function sameSchedule(a: MissionScheduleV3, b: MissionScheduleV3) {
  return a.generation === b.generation && a.lastTickAt === b.lastTickAt
    && isDeepStrictEqual(stripScheduleServerFields(a), stripScheduleServerFields(b))
}

