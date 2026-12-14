import type { Automation } from "@opencode/schema/automation"
import { isDeepStrictEqual } from "node:util"
import { Option, Schema } from "effect"
import {
  MissionProfilesV3Schema, type MissionProfilesV3,
  MISSION_MAX_NODES, MISSION_MAX_REPORTS, MISSION_MAX_RUNS, MISSION_MAX_SCHEDULES,
  MISSION_OBJECTIVE_MAX, MISSION_TITLE_MAX, MISSION_V3_VERSION,
  GLOBAL_PROJECT_ID as GLOBAL_PROJECT, decodeMissionDocOption, missionDocKey, missionMigratedKey, missionProjectPrefix,
  ownedByProject, projectTokenFor, stableToken, stripUndefined,
  trimText, validateMissionDocInvariants,
  type MissionDocV3, type MissionEventConditionV3, type MissionGoalStateV3, type MissionNodeStatus, type MissionNodeV3,
  type MissionReportV3, type MissionRunV3, type MissionScheduleV3, type MissionStatus, type MissionTemplateId, type MissionTriggerV3,
} from "./schema"
import { getPlaybook } from "./playbooks"
import { conditionKey } from "./events"
import { repairLaunches, type ConvertedCalendar } from "./migrate-launches"
import { assertProfilesFit, mapReportToNodeStatus } from "./runtime-helpers"
import { MissionStoreV3, hasBlockedByCycle, hasParentCycle, recomputeNodeReadiness, withReportTiming, type MissionStorageAdapter } from "./store"

const LEGACY_DOCS_PREFIX = "codenomad-missions/documents-v1"
const LEGACY_JOURNAL_PREFIX = "codenomad-missions/v2"
const LEGACY_CALENDAR_PREFIX = "codenomad-missions/calendar-v1"
const LEGACY_GOAL_PREFIX = "codenomad-missions/coordinator-goal-v1"
const LAUNCH_REPAIR_VERSION = 3
const LEGACY_CALENDAR_CODE = "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }"
const VALID_TEMPLATES = new Set<MissionTemplateId>(["custom", "debug", "wayfinder", "delivery", "compare"])

export interface MigrationReport {
  readonly skipped: boolean
  readonly migrated: number
  readonly skippedTombstones: number
  readonly deduplicated: number
  readonly missionIDs: string[]
}

type JsonObj = Record<string, unknown>
type LegacyAutomation = Pick<Automation.Info,
  "id" | "projectID" | "sessionID" | "directory" | "name" | "trigger" | "tz" | "status" | "action">
const isObj = (v: unknown): v is JsonObj => typeof v === "object" && v !== null && !Array.isArray(v)
const str = (v: unknown): string | undefined => (typeof v === "string" && v.trim() ? v.trim() : undefined)
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined)
const counter = (v: unknown) => typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : undefined
const toTemplate = (v: unknown): MissionTemplateId =>
  typeof v === "string" && VALID_TEMPLATES.has(v as MissionTemplateId) ? (v as MissionTemplateId) : "custom"
const decodeProfiles = Schema.decodeUnknownOption(MissionProfilesV3Schema)
/** The part of v2 profiles that still fits the Mission's current playbook: its roles, else the coordinator alone. */
function fittingProfiles(profiles: MissionProfilesV3 | undefined, template: MissionTemplateId): MissionProfilesV3 | undefined {
  if (!profiles) return undefined
  const allowed = new Set(getPlaybook(template).roles)
  const roles = Object.fromEntries(Object.entries(profiles.roles ?? {}).filter(([role]) => allowed.has(role)))
  const candidates: MissionProfilesV3[] = [
    { ...(profiles.coordinator ? { coordinator: profiles.coordinator } : {}), ...(Object.keys(roles).length ? { roles } : {}) },
    ...(profiles.coordinator ? [{ coordinator: profiles.coordinator }] : []),
  ]
  return candidates.find(candidate => {
    try { assertProfilesFit(candidate, template); return candidate.coordinator || candidate.roles } catch { return false }
  })
}

function repairReports(current: MissionDocV3, fresh: MissionDocV3, timingOnly: boolean) {
  if (current.id !== fresh.id || current.projectID !== fresh.projectID || current.projectCanonical !== fresh.projectCanonical) return
  if (timingOnly && !current.reports.some(r => r.late === undefined)) return
  const freshReports = new Map(fresh.reports.map(r => [r.id, r]))
  const reports = current.reports.map(r => {
    const v2 = freshReports.get(r.id)
    if (!v2) return r
    const restored = !timingOnly && v2.artifact !== undefined && r.artifact === undefined
      ? { ...r, artifact: v2.artifact } : r
    if (restored.late !== undefined || v2.late === undefined) return restored
    const timed = { ...restored, late: v2.late }
    return isDeepStrictEqual(timed, v2) ? timed : restored
  })
  return reports.some((r, i) => r !== current.reports[i]) ? { ...current, reports } : undefined
}

// A rename or direct result advances updatedAt without changing the historical assignment.
function sameWorker(node: MissionNodeV3, source: MissionNodeV3) {
  return node.kind === "task" && source.kind === "task" && node.key === source.key && node.id === source.id
    && node.createdAt === source.createdAt && node.sessionID === source.sessionID
}

// Restarting a stopped pass keeps its workers as evidence sources until reassigned.
function stopPass(
  doc: MissionDocV3, lastDispatch: ReadonlyMap<string, string> | undefined,
  original?: ReadonlyMap<string, MissionNodeV3>, restore?: (node: MissionNodeV3, source: MissionNodeV3) => MissionNodeV3 | "history" | undefined,
) {
  const orders = { ...doc.workerOrder }
  const uncounted: string[] = []
  const groups = new Map<string, Set<string>>()
  const nodes = doc.nodes.map(node => {
    const source = original ? original.get(node.key) : node
    if (!source || !sameWorker(node, source) || orders[node.id] !== undefined || doc.workerExecution?.[node.id] !== undefined) return node
    const task = restore ? restore(node, source) : node
    // The last dispatch can still route reports without proving authority to cancel V3 work.
    if (node.sessionID && (task || (node.status !== "pending" && lastDispatch?.get(node.sessionID) === node.id))) {
      const group = groups.get(node.sessionID) ?? new Set<string>()
      group.add(node.id)
      groups.set(node.sessionID, group)
    }
    if (!task) return node
    if (node.sessionID) orders[node.id] = { history: 0 }
    if (task === "history") return node
    if (doc.status !== "stopped" && !doc.runs.length) uncounted.push(task.id)
    return ["pending", "ready", "running"].includes(task.status) ? { ...task, status: "cancelled" as const } : task
  })
  // A missing or rebound last dispatch cannot hand its worker back to a predecessor.
  const execution = { ...doc.workerExecution }
  for (const [sid, group] of groups) {
    const id = lastDispatch?.get(sid)
    if (id && group.has(id)) {
      // Even a sole dispatch must outrank a later withdrawn preassignment.
      execution[id] = 0
    } else if (id || group.size > 1) {
      for (const member of group) orders[member] = { history: 0, tied: true }
    }
  }
  return { ...doc, nodes, ...(Object.keys(execution).length ? { workerExecution: execution } : {}),
    ...(Object.keys(orders).length ? { workerOrder: orders } : {}),
    ...(uncounted.length ? { uncountedPassTasks: uncounted } : {}) }
}

// A conversion that already honored retirements wrote an empty repair receipt
// before its migration receipt. A later repair lists the documents it changed.
type RetirementOrigin = (id: string) => "legacy" | "excluded" | "unknown"

function retirementOrigin(migrated: Schema.Json | undefined, repaired: Schema.Json | undefined): RetirementOrigin {
  const at = markerTime(migrated, "migratedAt")
  if (at === undefined || !isObj(migrated) || !Array.isArray(migrated.missionIDs)) return () => "unknown"
  const converted = new Set(migrated.missionIDs)
  const ids = isObj(repaired) && repaired.launches === undefined && Array.isArray(repaired.missionIDs)
    ? new Set(repaired.missionIDs) : undefined
  const fixedAt = markerTime(repaired, "repairedAt")
  return (id: string) => {
    if (!converted.has(id)) return "unknown"
    if (repaired === undefined || (ids?.has(id) && fixedAt !== undefined && fixedAt >= at)) return "legacy"
    return ids?.size === 0 && fixedAt !== undefined && fixedAt <= at ? "excluded" : "unknown"
  }
}

// The journal proves which result the old converter copied. Only the retained
// suffix can be compared with storage, and V3 appends may have shifted it.
function copiedResults(
  fresh: MissionDocV3, doc: MissionDocV3, journal: readonly MissionReportV3[], migratedBefore: number, copiedRetirements: boolean,
) {
  const copies = new Map<string, MissionNodeV3>()
  if (doc.id !== fresh.id || doc.projectID !== fresh.projectID || doc.projectCanonical !== fresh.projectCanonical
    || !journal.some(r => r.late)) return copies
  const latest = new Map<string, MissionReportV3>()
  const ids = new Set<string>()
  for (const report of journal) {
    if (report.nodeKey) latest.set(report.nodeKey, report)
    ids.add(report.id)
  }
  if (ids.size !== journal.length || new Set(doc.reports.map(r => r.id)).size !== doc.reports.length) return copies
  const offset = doc.reports.length === MISSION_MAX_REPORTS ? fresh.reports.findIndex(r => r.id === doc.reports[0]?.id) : -1
  const overlap = offset < 0 ? [] : fresh.reports.slice(offset)
  const aligned = overlap.length > 0 && isDeepStrictEqual(doc.reports.slice(0, overlap.length), overlap)
    && doc.reports.slice(overlap.length).every(r => r.createdAt >= migratedBefore && !ids.has(r.id))
  const retained = aligned ? overlap : fresh.reports
  const tasks = new Map(fresh.nodes.map(n => [n.key, n]))
  for (const node of doc.nodes) {
    const task = tasks.get(node.key)
    if (node.kind !== "task" || node.summaryStatus !== undefined || !node.summary || !task || !sameWorker(node, task)) continue
    if (task.status === "cancelled" && !copiedRetirements) continue
    // A later metadata edit and a direct rewrite of the same text can be identical on disk.
    const last = latest.get(node.key)
    if (!last?.late || last.sessionID !== task.sessionID || last.summary !== node.summary
      || last.createdAt > migratedBefore || last.createdAt !== node.updatedAt) continue
    const history = retained.filter(r => r.nodeKey === node.key)
    // A missing report is only explained by eviction when a full window still overlaps V2.
    if (!history.length && !aligned) continue
    const saved = doc.reports.filter(r => r.nodeKey === node.key)
    if (!isDeepStrictEqual(saved.slice(0, history.length), history)
      || saved.slice(history.length).some(r => ids.has(r.id) || !withReportTiming(r, node).late)) continue
    copies.set(node.key, task)
  }
  return copies
}

// A newer pass owns its plan. Repair only the inherited text, keeping its current actor, state and timestamps.
function repairCopiedSummaries(doc: MissionDocV3, copies: ReturnType<typeof copiedResults>) {
  if (!copies.size) return
  const nodes = doc.nodes.map(node => {
    const task = copies.get(node.key)
    if (!task || !node.summary || node.summary === task.summary) return node
    return { ...node, summary: task.summary }
  })
  return nodes.some((n, i) => n !== doc.nodes[i]) ? { ...doc, nodes } : undefined
}

// Reclassifying the only matching report would synthesize another result under
// the current actor. Keep the existing attribution when the unmarked text is ambiguous.
function preserveAttribution(current: MissionDocV3, repaired: MissionDocV3, fresh: MissionDocV3, excludedRetirements: boolean) {
  const reports = repaired.reports.map((report, i) => {
    const old = current.reports[i]!
    if (!report.late || old.late !== undefined || !report.nodeKey) return report
    const node = repaired.nodes.find(n => n.key === report.nodeKey)
    if (node?.kind !== "task" || node.summaryStatus !== undefined || !node.summary || node.summary !== report.summary
      || withReportTiming(old, node).late) return report
    const task = fresh.nodes.find(n => n.key === node.key)
    if (task?.id !== node.id || task.createdAt !== node.createdAt || (excludedRetirements && task.status === "cancelled")) return report
    const latest = repaired.reports.filter(r => r.nodeKey === node.key && !withReportTiming(r, node).late).at(-1)
    if (latest && (latest.summary === node.summary || latest.createdAt > node.updatedAt)) return report
    const { late: _, ...untimed } = report
    return untimed
  })
  if (reports.every((r, i) => r === repaired.reports[i])) return repaired
  const result = { ...repaired, reports }
  return isDeepStrictEqual(result, current) ? undefined : result
}

// A revision could retire a task without stopping the Mission. The first repair
// restored its status and dependencies, but left the late result on the node.
function repairRetiredResults(
  fresh: MissionDocV3, doc: MissionDocV3, migratedBefore: number, events: JsonObj[], copiedLateResult: (node: MissionNodeV3) => boolean,
) {
  if (doc.id !== fresh.id || doc.projectID !== fresh.projectID || doc.projectCanonical !== fresh.projectCanonical
    || doc.sessionID !== fresh.sessionID) return
  const retired = new Map(fresh.nodes.filter(n => n.kind === "task" && n.status === "cancelled").map(n => [n.key, n]))
  if (!retired.size) return
  let original: ReplayedJournal | undefined
  const nodes = doc.nodes.map(node => {
    const task = retired.get(node.key)
    if (!task || node.status !== "cancelled" || node.updatedAt > migratedBefore || node.sessionID !== task.sessionID
      || !node.summary || isDeepStrictEqual(task, node) || !copiedLateResult(node)) return node
    original ??= replayJournalEvents(fresh.id, events, "before-retirement")
    const old = original.nodes.get(node.key)
    return old && isDeepStrictEqual(node, { ...old, status: "cancelled", blockedBy: task.blockedBy }) ? task : node
  })
  return nodes.some((n, i) => n !== doc.nodes[i]) ? { ...doc, nodes } : undefined
}

function repairStoppedPass(
  fresh: MissionDocV3, doc: MissionDocV3, migratedBefore: number, events: JsonObj[], runs: readonly MissionRunV3[],
  copiedLateResult: (node: MissionNodeV3) => boolean,
) {
  const samePass = fresh.status === "stopped" ? doc.status === "stopped" : doc.status === "idle" || doc.status === "paused"
  if (!samePass || doc.pendingStopSessionIDs || doc.runs.some(run => run.status === "running")
    || doc.id !== fresh.id || doc.projectID !== fresh.projectID || doc.projectCanonical !== fresh.projectCanonical
    || doc.sessionID !== fresh.sessionID || !isDeepStrictEqual(runs, fresh.runs)) return
  const byKey = new Map(fresh.nodes.map(n => [n.key, n]))
  // Replay the original writer, including the dependencies released by a late completion.
  const original = replayJournalEvents(fresh.id, events, "before-timing")
  const previous = new Map(journalNodes(original).map(n => [n.key, n]))
  const repaired = stopPass(doc, original.lastDispatch, byKey, (node, task) => {
    if (node.updatedAt <= migratedBefore && isDeepStrictEqual(node, task)) return task
    const old = previous.get(node.key)
    if (!old) return
    if (node.updatedAt > migratedBefore || !isDeepStrictEqual(node, old)) {
      // V3 can reassign work without a new launch or a different session.
      // Only a closed result or a superseded binding is still proven history.
      if (!node.sessionID || node.status !== old.status || !isDeepStrictEqual(node.blockedBy, old.blockedBy)) return
      const last = original.lastDispatch.get(node.sessionID)
      if (node.status === "blocked" && last && last !== node.id) return "history"
      return ["completed", "failed", "cancelled"].includes(node.status) ? "history" : undefined
    }
    // Readiness alone may have changed on a dependent without reports of its own.
    if (["ready", "pending"].includes(task.status)) {
      const history = fresh.reports.filter(r => r.nodeKey === task.key)
      return isDeepStrictEqual(doc.reports.filter(r => r.nodeKey === task.key), history) ? task : undefined
    }
    return copiedLateResult(node) ? task : undefined
  })
  return isDeepStrictEqual(repaired, doc) ? undefined : repaired
}

/**
 * What an earlier converter dropped, taken from a fresh conversion of the same v2 records: missing profiles that fit
 * the current playbook, report artifacts and timing, and the retirement and dependencies of task nodes nothing changed since
 * `migratedBefore` (dependencies only when they form no cycle with the current graph).
 */
function repairMigratedDoc(current: MissionDocV3, fresh: MissionDocV3, migratedBefore: number): MissionDocV3 | undefined {
  const profiles = current.profiles ? undefined : fittingProfiles(fresh.profiles, current.template)
  const freshNodes = new Map(fresh.nodes.map(n => [n.key, n]))
  const untouchedV2 = (node: MissionNodeV3) => {
    const v2 = freshNodes.get(node.key)
    return v2 && node.kind === "task" && node.updatedAt <= migratedBefore ? v2 : undefined
  }
  // All v2 dependencies together (a revision can reverse an edge); on a cycle with v3 edges, node by node, skipping
  // only those that close one.
  const allDeps = current.nodes.map(node => { const v2 = untouchedV2(node); return v2 ? { ...node, blockedBy: v2.blockedBy } : node })
  let withDeps = hasBlockedByCycle(allDeps) ? current.nodes : allDeps
  if (withDeps === current.nodes) {
    for (const [index, node] of allDeps.entries()) {
      const candidate = withDeps.map((n, i) => (i === index ? node : n))
      if (!hasBlockedByCycle(candidate)) withDeps = candidate
    }
  }
  const nodes = withDeps.map(node =>
    untouchedV2(node)?.status === "cancelled" ? { ...node, status: "cancelled" as const } : node)
  const doc = repairReports(current, fresh, false) ?? current
  const repaired = { ...doc, ...(profiles ? { profiles } : {}), nodes: recomputeNodeReadiness(nodes) }
  return isDeepStrictEqual(repaired, current) ? undefined : repaired
}

/** v2 profiles share the v3 shape; unreadable ones are dropped, leaving OpenCode's defaults. */
const toProfiles = (v: unknown): MissionProfilesV3 | undefined => (isObj(v) ? Option.getOrUndefined(decodeProfiles(v)) : undefined)

async function scanAll(storage: MissionStorageAdapter, prefix: string): Promise<Array<{ key: string; value: Schema.Json }>> {
  const entries: Array<{ key: string; value: Schema.Json }> = []
  let after: string | undefined
  do {
    const page = await storage.scan({ prefix, after, limit: 100 })
    entries.push(...page.entries)
    after = page.next
  } while (after)
  return entries
}

function parseLegacyCondition(raw: unknown): MissionEventConditionV3 | undefined {
  if (!isObj(raw)) return undefined
  const kind = str(raw.kind)
  if (kind === "files-changed" && Array.isArray(raw.paths)) {
    const paths = raw.paths.filter((p): p is string => typeof p === "string" && p.length > 0)
    return paths.length ? { kind: "files-changed", paths } : undefined
  }
  if (kind === "branch-commits" && str(raw.ref)) {
    return { kind: "branch-commits", ref: str(raw.ref)!, ...(str(raw.directory) ? { directory: str(raw.directory) } : {}) }
  }
  if (kind === "remote-branch-commits" && str(raw.host) && str(raw.repository) && str(raw.ref)) {
    const provider = raw.provider === "gitlab" || raw.provider === "gitea" ? raw.provider : "github"
    return { kind: "remote-branch-commits", provider, host: str(raw.host)!, repository: str(raw.repository)!, ref: str(raw.ref)! }
  }
  if (kind === "repository-activity" && str(raw.host) && str(raw.repository)) {
    const provider = raw.provider === "gitlab" || raw.provider === "gitea" ? raw.provider : "github"
    const identity = { kind, provider, host: str(raw.host)!, repository: str(raw.repository)!, ...(str(raw.author) ? { author: str(raw.author)!.toLowerCase() } : {}) } as const
    const event = raw.event === "pull-request-created" ? "pull-request-opened" : raw.event
    if (event === "issue-created" || event === "pull-request-opened" || event === "pull-request-merged") return { ...identity, event }
    if (raw.event !== undefined) return undefined
    if (raw.activity === "issues" || raw.activity === "pull-requests" || raw.activity === "releases" || raw.activity === "all") {
      return { ...identity, activity: raw.activity }
    }
  }
  if (kind === "github-issue" || kind === "github-pull-request" || kind === "github-security-alert" || kind === "github-notification") {
    return { kind, ...(str(raw.repository) ? { repository: str(raw.repository) } : {}), ...(str(raw.author) ? { author: str(raw.author) } : {}) }
  }
  return undefined
}

function legacyCalendarID(raw: unknown): string | undefined {
  return typeof raw === "string" && /^[A-Za-z0-9_-]{3,100}$/.test(raw) ? raw : undefined
}

function branchCheckpoints(conditions: readonly MissionEventConditionV3[], stored: unknown, directory: string, updatedAt: number) {
  if (!Array.isArray(stored)) return []
  return conditions.flatMap(condition => {
    if (condition.kind !== "branch-commits" || condition.directory !== directory) return []
    // v2 hashed sorted source fields; v3 keys follow the decoded condition's field order.
    const key = stableToken(JSON.stringify({ directory, kind: condition.kind, ref: condition.ref }), 64)
    const matches = stored.filter(item => isObj(item) && item.key === key)
    const checkpoint = matches.length === 1 ? matches[0] : undefined
    if (!isObj(checkpoint) || checkpoint.kind !== condition.kind || !isObj(checkpoint.value)
      || typeof checkpoint.placementDigest !== "string" || !/^[a-f0-9]{64}$/.test(checkpoint.placementDigest)) return []
    const oid = checkpoint.value.oid
    if (typeof oid !== "string" || !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(oid)) return []
    return [{ key: conditionKey(condition), kind: condition.kind, fingerprint: oid, updatedAt }]
  })
}

/** The native Automation owns the recurring rule; a calendar's last launch is a one-time Mission. */
function readLegacyCalendars(
  projectID: string,
  projectCanonical: string,
  automations: readonly LegacyAutomation[],
  slots: ReadonlyMap<string, JsonObj>,
  tombstoned: ReadonlySet<string>,
  timestamp: number,
) {
  const calendars = new Map<string, { directory: string; args: JsonObj; slot?: JsonObj; schedules: MissionScheduleV3[] }>()
  for (const { id, projectID: owner, sessionID, directory, name, trigger, tz, status, action } of automations) {
    if (owner !== projectID || !ownedByProject(owner, directory, projectID, projectCanonical) || status === "done" || action.type !== "code"
      || action.code !== LEGACY_CALENDAR_CODE || !isObj(action.args)) continue
    if (trigger.type !== "cron" && trigger.type !== "every") continue
    // v2 reserved a calendar carrier per project and directory.
    if (sessionID !== `ses_cn_schedule_calendar_${stableToken(`${projectID}\0${directory}`)}`) continue

    const args = action.args
    const calendarID = legacyCalendarID(args.calendar) ?? id
    const slot = slots.get(calendarID)
    const launched = isObj(slot?.launched) ? legacyCalendarID(slot.launched.missionID) : undefined
    const linked = launched ?? legacyCalendarID(args.prepared)
    const missionID = linked && !tombstoned.has(linked) ? linked : `msn_cal_${stableToken(calendarID)}`
    const conditions = Array.isArray(args.when)
      ? args.when.map(parseLegacyCondition).filter(condition => condition !== undefined)
      : []
    // An unsupported condition must never turn a conditional launch into an unconditional one.
    if (Array.isArray(args.when) && conditions.length !== args.when.length) continue

    const calendar = calendars.get(missionID) ?? { directory, args, ...(slot ? { slot } : {}), schedules: [] }
    if (calendar.schedules.length >= MISSION_MAX_SCHEDULES) continue
    const checkpoints = branchCheckpoints(conditions, slot?.checkpoints, directory, timestamp)
    calendar.schedules.push({
      id: calendar.schedules.length ? `sch_${stableToken(id)}` : `cal:${calendarID}`,
      name: trimText(name, 80),
      kind: "mission",
      enabled: status === "active",
      trigger: { ...trigger, tz: trigger.tz ?? tz },
      ...(conditions.length ? { conditions } : {}),
      ...(checkpoints.length ? { checkpoints } : {}),
    })
    calendars.set(missionID, calendar)
  }
  return calendars
}

/** An empty list means immediate; undefined means the launch policy cannot be represented. */
function extractSchedules(missionID: string, title: string, launch: unknown, enabled: boolean, oneShotAt?: number): MissionScheduleV3[] | undefined {
  if (!isObj(launch)) return []
  const triggers: MissionTriggerV3[] = []
  const conditions: MissionEventConditionV3[] = []
  if (Array.isArray(launch.when)) {
    if (launch.when.length === 1 && launch.when[0]?.kind === "now") return []
    for (const item of launch.when) {
      if (!isObj(item)) return undefined
      if (item.kind === "cron" && str(item.expression)) triggers.push({ type: "cron", cron: str(item.expression)!, tz: str(item.zone) ?? "UTC" })
      else {
        const condition = parseLegacyCondition(item)
        if (!condition) return undefined
        conditions.push(condition)
      }
    }
    if (triggers.length === 0 && conditions.length > 0) triggers.push({ type: "every", every: "15 minutes" })
  } else if (isObj(launch.timing)) {
    const t = launch.timing
    if (t.kind === "cron" && str(t.expression)) triggers.push({ type: "cron", cron: str(t.expression)!, tz: str(t.zone) ?? "UTC" })
    else if (t.kind === "every" && num(t.intervalMs)) {
      const ms = Math.max(60_000, Math.floor(num(t.intervalMs)!))
      triggers.push({ type: "every", every: ms % 60_000 === 0 ? `${ms / 60_000} minutes` : `${ms} millis` })
    } else if (t.kind === "at" || t.kind === "in") {
      // Editing a delay re-anchors the slot. Only the stored instant survives that edit.
      const at = t.kind === "in" ? oneShotAt : num(t.at)
      if (at === undefined || at < 0) return undefined
      const date = new Date(at)
      if (!Number.isFinite(date.getTime())) return undefined
      triggers.push({ type: "at", at: date.toISOString(), ...(str(t.zone) ? { tz: str(t.zone) } : {}) })
    } else if (t.kind === "multi" && Array.isArray(t.calendars)) {
      for (const cal of t.calendars) {
        if (isObj(cal) && str(cal.expression)) triggers.push({ type: "cron", cron: str(cal.expression)!, tz: str(cal.zone) ?? "UTC" })
      }
    }
    if (launch.condition != null) {
      const condition = parseLegacyCondition(launch.condition)
      if (!condition) return undefined
      conditions.push(condition)
    }
    if (!triggers.length && (t.kind !== "immediate" || conditions.length)) return undefined
  }
  return triggers.slice(0, MISSION_MAX_SCHEDULES).map((trigger, i) => ({
    id: `sch_${stableToken(`${missionID}\0${i}\0${JSON.stringify(trigger)}`, 16)}`,
    name: triggers.length > 1 ? `${trimText(title, 60)} #${i + 1}` : trimText(title, 80),
    kind: "mission", enabled, trigger, ...(conditions.length > 0 ? { conditions } : {}),
  }))
}

function breakBlockedByCycles(nodes: readonly MissionNodeV3[]): MissionNodeV3[] {
  if (!hasBlockedByCycle(nodes)) return [...nodes]
  const byKey = new Map(nodes.map(n => [n.key, [...n.blockedBy]]))
  const state = new Map<string, 0 | 1 | 2>()
  const visit = (key: string) => {
    state.set(key, 1)
    const kept: string[] = []
    for (const dep of byKey.get(key) ?? []) {
      if (!byKey.has(dep)) { kept.push(dep); continue }
      const depState = state.get(dep) ?? 0
      if (depState === 1) continue
      kept.push(dep)
      if (depState === 0) visit(dep)
    }
    byKey.set(key, kept)
    state.set(key, 2)
  }
  for (const node of nodes) if ((state.get(node.key) ?? 0) === 0) visit(node.key)
  return nodes.map(node => ({ ...node, blockedBy: byKey.get(node.key) ?? [] }))
}

interface ReplayedJournal {
  id: string; deleted: boolean; title?: string; objective?: string; notes?: string; template?: MissionTemplateId
  profiles?: MissionProfilesV3; reopenedAt?: number; sessionID?: string; preparedByMissionID?: string; status?: MissionStatus; runState?: string; summary?: string
  createdAt?: number; updatedAt?: number; nodes: Map<string, MissionNodeV3>; reports: MissionReportV3[]
  lastDispatch: Map<string, string>
}

function journalNodes(journal?: ReplayedJournal) {
  return recomputeNodeReadiness(breakBlockedByCycles(journal ? [...journal.nodes.values()].slice(0, MISSION_MAX_NODES) : []))
}

function replayJournalEvents(missionID: string, events: JsonObj[], historical?: "before-retirement" | "before-timing"): ReplayedJournal {
  events.sort((a, b) => (num(a.createdAt) ?? 0) - (num(b.createdAt) ?? 0) || String(a.id ?? "").localeCompare(String(b.id ?? "")))
  const st: ReplayedJournal = { id: missionID, deleted: false, nodes: new Map(), reports: [], lastDispatch: new Map() }
  const retired = new Set<string>()
  const upsertTask = (task: JsonObj, ts: number) => {
    const key = str(task.key)
    if (!key) return
    retired.delete(key)
    st.nodes.set(key, {
      id: str(task.id) ?? `nod_${stableToken(`${missionID}\0${key}`, 16)}`, key, kind: "task",
      title: str(task.title) ?? key, brief: str(task.brief) ?? "", role: str(task.role) ?? "specialist",
      status: "pending", blockedBy: Array.isArray(task.blockedBy) ? task.blockedBy.filter((x): x is string => typeof x === "string") : [],
      createdAt: ts, updatedAt: ts,
    })
  }
  for (const evt of events) {
    const type = str(evt.type), ts = num(evt.createdAt) ?? 0
    if (ts > 0) { st.createdAt = st.createdAt === undefined ? ts : Math.min(st.createdAt, ts); st.updatedAt = Math.max(st.updatedAt ?? 0, ts) }
    if (type === "mission.deleted" || num(evt.deletedAt) !== undefined) { st.deleted = true; continue }
    if (type === "mission.created" || type === "mission.prepared") {
      st.title = str(evt.title) ?? st.title; st.objective = str(evt.objective) ?? st.objective
      if (typeof evt.notes === "string") st.notes = evt.notes
      st.template = toTemplate(evt.template)
      st.profiles = toProfiles(evt.profiles) ?? st.profiles
      if (isObj(evt.coordinator) && str(evt.coordinator.sessionID)) st.sessionID = str(evt.coordinator.sessionID)
      if (isObj(evt.preparedBy) && str(evt.preparedBy.missionID)) st.preparedByMissionID = str(evt.preparedBy.missionID)
      st.status = st.status ?? (evt.prepared === true ? "draft" : "running")
    } else if (type === "mission.updated" || type === "mission.revised") {
      if (str(evt.objective)) st.objective = str(evt.objective)
      if (evt.notesSpecified === true) st.notes = typeof evt.notes === "string" ? evt.notes : undefined
      if (Array.isArray(evt.addedTasks)) for (const t of evt.addedTasks) if (isObj(t)) upsertTask(t, ts)
      if (historical === "before-retirement") continue
      for (const entry of Array.isArray(evt.retiredTasks) ? evt.retiredTasks : []) {
        const node = isObj(entry) && str(entry.taskKey) ? st.nodes.get(str(entry.taskKey)!) : undefined
        if (node) { retired.add(node.key); st.nodes.set(node.key, { ...node, status: "cancelled", updatedAt: ts }) }
      }
      for (const update of Array.isArray(evt.dependencyUpdates) ? evt.dependencyUpdates : []) {
        const node = isObj(update) && str(update.taskKey) ? st.nodes.get(str(update.taskKey)!) : undefined
        if (node && Array.isArray(update.blockedBy)) {
          st.nodes.set(node.key, { ...node, blockedBy: update.blockedBy.filter((x: unknown): x is string => typeof x === "string"), updatedAt: ts })
        }
      }
    } else if (type === "task.created" && isObj(evt.task)) {
      upsertTask(evt.task, ts)
    } else if ((type === "task.dispatching" || type === "task.native-bound") && str(evt.taskKey)) {
      const node = st.nodes.get(str(evt.taskKey)!)
      if (node?.kind === "task" && !retired.has(node.key)) {
        const sid = isObj(evt.actor) ? str(evt.actor.sessionID) : undefined
        if (sid) st.lastDispatch.set(sid, node.id)
        st.nodes.set(node.key, { ...node, status: "running", ...(sid ? { sessionID: sid } : {}), updatedAt: ts })
      }
    } else if (type === "task.reported" && isObj(evt.report)) {
      const r = evt.report, taskKey = str(r.taskKey)
      const outcome = r.outcome === "completed" || r.outcome === "failed" || r.outcome === "blocked" ? r.outcome : "progress"
      const late = r.late === true || (taskKey ? retired.has(taskKey) : false)
      const node = taskKey ? st.nodes.get(taskKey) : undefined
      st.reports.push({
        id: str(r.id) ?? `rpt_${stableToken(`${missionID}\0${ts}\0${st.reports.length}`, 16)}`,
        ...(taskKey ? { nodeKey: taskKey } : {}), sessionID: str(r.sessionId) ?? st.sessionID ?? "unknown",
        outcome, summary: str(r.summary) ?? "",
        evidence: Array.isArray(r.evidence) ? r.evidence.filter((x): x is string => typeof x === "string") : [],
        ...(r.artifact != null ? { artifact: r.artifact } : {}),
        next: Array.isArray(r.next) ? r.next.filter((x): x is string => typeof x === "string") : [],
        createdAt: num(r.createdAt) ?? ts,
        ...(late || node?.kind === "task" ? { late } : {}),
      })
      if (historical ? taskKey && retired.has(taskKey) : late) continue
      const reportSid = str(r.sessionId)
      const workerSid = reportSid && reportSid !== st.sessionID ? reportSid : undefined
      if (node?.kind === "task") {
        st.nodes.set(node.key, {
          ...node,
          status: historical && outcome === "progress" ? "pending" : mapReportToNodeStatus(outcome),
          ...(workerSid && !node.sessionID ? { sessionID: workerSid } : {}),
          ...(str(r.summary) ? { summary: str(r.summary) } : {}),
          updatedAt: num(r.createdAt) ?? ts,
        })
      }
    } else if (type === "mission.control-requested") {
      const action = str(evt.action)
      if (action === "pause") st.runState = "paused"
      else if (action === "stop") st.runState = "stopped"
      else if (action === "resume" || action === "start") st.runState = "running"
    } else if (type === "mission.finished") {
      st.status = evt.outcome === "failed" ? "failed" : "completed"
      st.reopenedAt = undefined
      if (str(evt.summary)) st.summary = str(evt.summary)
    } else if (type === "mission.reopened") {
      st.status = "running"; st.runState = "running"; st.reopenedAt = ts
    }
  }
  return st
}

export async function migrateLegacyMissionsV2ToV3(
  storage: MissionStorageAdapter,
  projectID: string,
  projectCanonical: string,
  now: () => number = Date.now,
  listAutomations?: () => Promise<readonly LegacyAutomation[]>,
): Promise<MigrationReport> {
  const token = projectTokenFor(projectID, projectCanonical)
  const migratedKey = missionMigratedKey(token)
  const migrated = await storage.get(migratedKey)
  if (migrated !== undefined) {
    const repairedKey = `${missionProjectPrefix(token)}_repaired_v2`
    const repaired = await storage.get(repairedKey)
    if (!isObj(repaired) || (counter(repaired.launches) ?? 0) < LAUNCH_REPAIR_VERSION) {
      const missionIDs = await repairMigratedMissions(storage, projectID, projectCanonical, now, listAutomations, repaired)
      await storage.set(repairedKey, { version: MISSION_V3_VERSION, repairedAt: now(), missionIDs, launches: LAUNCH_REPAIR_VERSION })
    }
    return { skipped: true, migrated: 0, skippedTombstones: 0, deduplicated: 0, missionIDs: [] }
  }
  const report = await convertLegacy(storage, projectID, projectID, projectCanonical, now, listAutomations)
  // This converter keeps what earlier ones dropped: nothing to repair.
  await storage.set(`${missionProjectPrefix(token)}_repaired_v2`, { version: MISSION_V3_VERSION, repairedAt: now(), missionIDs: [], launches: LAUNCH_REPAIR_VERSION })
  await storage.set(migratedKey, {
    version: MISSION_V3_VERSION, migratedAt: now(), count: report.missionIDs.length,
    skippedTombstones: report.skippedTombstones, deduplicated: report.deduplicated, missionIDs: report.missionIDs,
  })
  return report
}

const markerTime = (marker: Schema.Json | undefined, field: string) => (isObj(marker) ? num(marker[field]) : undefined)

/**
 * Repairs this project's migrated documents (`repairMigratedDoc`) from its own v2 records and the folder's `global`
 * ones. Each source's documents were written when that source was converted: its own `_migrated` time, or for
 * `global` its `_migrated` time else this project's `_recovered_global` time; a source never converted is skipped.
 */
async function repairMigratedMissions(
  storage: MissionStorageAdapter, projectID: string, projectCanonical: string, now: () => number,
  listAutomations?: () => Promise<readonly LegacyAutomation[]>,
  previous?: Schema.Json,
): Promise<string[]> {
  const token = projectTokenFor(projectID, projectCanonical)
  const own = await storage.get(missionMigratedKey(token))
  const sources: Array<[string, number, RetirementOrigin]> = []
  const ownAt = markerTime(own, "migratedAt")
  if (ownAt !== undefined) {
    const marker = previous ?? await storage.get(`${missionProjectPrefix(token)}_repaired_v2`)
    sources.push([projectID, ownAt, retirementOrigin(own, marker)])
  }
  if (projectID !== GLOBAL_PROJECT) {
    const globalToken = projectTokenFor(GLOBAL_PROJECT, projectCanonical)
    const global = await storage.get(missionMigratedKey(globalToken))
    const before = markerTime(global, "migratedAt") ?? markerTime(await storage.get(`${missionProjectPrefix(token)}_recovered_global`), "recoveredAt")
    if (before !== undefined) {
      const marker = global === undefined ? undefined : await storage.get(`${missionProjectPrefix(globalToken)}_repaired_v2`)
      sources.push([GLOBAL_PROJECT, before, retirementOrigin(global, marker)])
    }
  }
  const repaired = new Set<string>()
  const prior = previous === undefined ? undefined : new Map<string, number>()
  if (isObj(previous) && previous.launches === 2 && Array.isArray(previous.missionIDs)) {
    const at = counter(previous.repairedAt)
    if (at !== undefined) for (const id of previous.missionIDs) if (typeof id === "string") prior?.set(id, at)
  }
  for (const [legacyID, before, origin] of sources) {
    const report = await convertLegacy(storage, legacyID, projectID, projectCanonical, now, listAutomations, before, prior, origin)
    report.missionIDs.forEach(id => repaired.add(id))
  }
  return [...repaired].sort()
}

/**
 * OpenCode up to 2.4 gave folders without a Git commit the project ID `global`; later versions give
 * them their own ID, which moves the Mission store key. Brings that folder's `global` Missions
 * (already migrated v3 documents, else their v2 history) under the current ID, once.
 */
export async function recoverGlobalProjectMissions(
  storage: MissionStorageAdapter,
  projectID: string,
  projectCanonical: string,
  now: () => number = Date.now,
  listAutomations?: () => Promise<readonly LegacyAutomation[]>,
): Promise<MigrationReport> {
  const token = projectTokenFor(projectID, projectCanonical)
  const recoveredKey = `${missionProjectPrefix(token)}_recovered_global`
  if (projectID === GLOBAL_PROJECT || (await storage.get(recoveredKey)) !== undefined) {
    return { skipped: true, migrated: 0, skippedTombstones: 0, deduplicated: 0, missionIDs: [] }
  }
  const globalToken = projectTokenFor(GLOBAL_PROJECT, projectCanonical)
  let report: MigrationReport
  if ((await storage.get(missionMigratedKey(globalToken))) === undefined) {
    report = await convertLegacy(storage, GLOBAL_PROJECT, projectID, projectCanonical, now, listAutomations)
  } else {
    const prefix = missionProjectPrefix(globalToken), missionIDs: string[] = []
    for (const entry of await scanAll(storage, prefix)) {
      const suffix = entry.key.slice(prefix.length)
      if (!suffix || suffix.startsWith("_") || suffix.includes("/")) continue
      const decoded = decodeMissionDocOption(entry.value)
      if (decoded._tag === "None") continue
      const key = missionDocKey(token, decoded.value.id)
      if ((await storage.get(key)) !== undefined) continue
      await storage.set(key, { ...decoded.value, projectID } as unknown as Schema.Json)
      missionIDs.push(decoded.value.id)
    }
    report = { skipped: false, migrated: missionIDs.length, skippedTombstones: 0, deduplicated: 0, missionIDs: missionIDs.sort() }
    // `global` documents may come from an earlier converter; the copies are repaired from the folder's v2 records.
    await repairMigratedMissions(storage, projectID, projectCanonical, now, listAutomations)
  }
  await storage.set(recoveredKey, { version: MISSION_V3_VERSION, recoveredAt: now(), missionIDs: report.missionIDs })
  return report
}

/**
 * Converts the v2 records stored under `legacyProjectID` into v3 documents owned by `projectID`.
 * With `repairBefore`, it writes no document and repairs existing ones instead (`repairMigratedDoc`).
 */
async function convertLegacy(
  storage: MissionStorageAdapter,
  legacyProjectID: string,
  projectID: string,
  projectCanonical: string,
  now: () => number,
  listAutomations?: () => Promise<readonly LegacyAutomation[]>,
  repairBefore?: number,
  prior?: ReadonlyMap<string, number>,
  origin?: RetirementOrigin,
): Promise<MigrationReport> {
  const token = projectTokenFor(projectID, projectCanonical)
  const legacyToken = projectTokenFor(legacyProjectID, projectCanonical)
  const docsBase = `${LEGACY_DOCS_PREFIX}/project/${legacyToken}`
  const [tombstonesRaw, docEntries, journalEntries, calendarEntries, goalEntries, automations] = await Promise.all([
    storage.get(`${docsBase}/tombstones`),
    scanAll(storage, `${docsBase}/missions/`),
    scanAll(storage, `${LEGACY_JOURNAL_PREFIX}/${legacyToken}/`),
    scanAll(storage, `${LEGACY_CALENDAR_PREFIX}/${legacyToken}/`),
    scanAll(storage, `${LEGACY_GOAL_PREFIX}/${legacyToken}/`),
    listAutomations?.() ?? [],
  ])

  const tombstoned = new Set<string>()
  if (isObj(tombstonesRaw) && Array.isArray(tombstonesRaw.entries)) {
    for (const e of tombstonesRaw.entries) if (isObj(e) && str(e.id)) tombstoned.add(str(e.id)!)
  }

  const journalPrefix = `${LEGACY_JOURNAL_PREFIX}/${legacyToken}/`
  const eventsByMission = new Map<string, JsonObj[]>()
  for (const entry of journalEntries) {
    const rel = entry.key.slice(journalPrefix.length), slash = rel.indexOf("/")
    if (slash <= 0 || !isObj(entry.value)) continue
    const id = rel.slice(0, slash)
    const list = eventsByMission.get(id) ?? []
    list.push(entry.value)
    eventsByMission.set(id, list)
  }

  const replayed = new Map<string, ReplayedJournal>()
  for (const [id, evts] of eventsByMission) {
    const view = replayJournalEvents(id, evts)
    if (view.deleted) tombstoned.add(id)
    replayed.set(id, view)
  }

  const legacyDocs = new Map<string, JsonObj>()
  let skippedTombstones = tombstoned.size
  for (const entry of docEntries) {
    if (!isObj(entry.value)) continue
    const id = str(entry.value.id) ?? entry.key.slice(`${docsBase}/missions/`.length)
    if (!id) continue
    if (num(entry.value.deletedAt) !== undefined || (entry.value.deletion !== null && entry.value.deletion !== undefined)) {
      if (!tombstoned.has(id)) { tombstoned.add(id); skippedTombstones++ }
      continue
    }
    if (!tombstoned.has(id)) legacyDocs.set(id, entry.value)
  }

  const calendarByMission = new Map<string, JsonObj>()
  const calendarBySession = new Map<string, JsonObj>()
  const calendarSlots = new Map<string, JsonObj>()
  for (const entry of calendarEntries) {
    if (!isObj(entry.value)) continue
    calendarSlots.set(entry.key.slice(`${LEGACY_CALENDAR_PREFIX}/${legacyToken}/`.length), entry.value)
    const launched = isObj(entry.value.launched) ? entry.value.launched : undefined
    if (launched && str(launched.missionID)) calendarByMission.set(str(launched.missionID)!, entry.value)
    if (str(entry.value.coordinatorSessionID)) calendarBySession.set(str(entry.value.coordinatorSessionID)!, entry.value)
  }
  const timestamp = now()
  const nativeCalendars = readLegacyCalendars(legacyProjectID, projectCanonical, automations, calendarSlots, tombstoned, timestamp)
  // Once v3 takes over, only the slot and the converted calendar ID may remain.
  if (repairBefore !== undefined) for (const [calendarID, slot] of calendarSlots) {
    const id = isObj(slot.launched) && legacyCalendarID(slot.launched.missionID)
    if (!id || nativeCalendars.has(id) || tombstoned.has(id)) continue
    const stored = decodeMissionDocOption(await storage.get(missionDocKey(token, id)))
    if (stored._tag === "Some" && stored.value.schedules.some(s => s.id === `cal:${calendarID}`)) {
      nativeCalendars.set(id, { slot, directory: projectCanonical, args: {}, schedules: [...stored.value.schedules] })
    }
  }

  const goalByMission = new Map<string, MissionGoalStateV3>()
  for (const entry of goalEntries) {
    if (!isObj(entry.value) || !str(entry.value.missionID)) continue
    const g = entry.value
    goalByMission.set(str(g.missionID)!, {
      ...(str(g.goalID) ? { goalID: str(g.goalID) } : {}),
      restartResumes: num(g.restartResumes) ?? 0,
      ...(str(g.lastResumedBoot) ? { lastResumedBoot: str(g.lastResumedBoot) } : {}),
      updatedAt: num(g.updatedAt) ?? now(),
    })
  }

  const separateSlots = new Set<string>()
  const stoppedPasses = new Set<string>()
  const convertedCalendars = new Map<string, ConvertedCalendar>()
  const candidates: Array<{ doc: MissionDocV3; preparedByMissionID?: string; nativeCalendar: boolean; score: number }> = []
  for (const id of new Set([...legacyDocs.keys(), ...replayed.keys(), ...nativeCalendars.keys()])) {
    if (tombstoned.has(id)) continue
    const rawDoc = legacyDocs.get(id), journal = replayed.get(id)
    const cfg = rawDoc && isObj(rawDoc.configuration) ? rawDoc.configuration : undefined
    const calendar = nativeCalendars.get(id)
    const title = str(calendar?.args.title) ?? str(cfg?.title) ?? journal?.title
      ?? trimText(str(cfg?.objective) ?? journal?.objective ?? id, 80)
    const objective = str(calendar?.args.objective) ?? str(cfg?.objective) ?? journal?.objective ?? title
    const notes = str(calendar?.args.notes) ?? (typeof cfg?.notes === "string" ? cfg.notes : journal?.notes)
    const template = toTemplate(calendar?.args.template ?? cfg?.template ?? journal?.template)
    const profiles = fittingProfiles(toProfiles(calendar?.args.profiles) ?? toProfiles(cfg?.profiles) ?? journal?.profiles, template)
    const oneTime = rawDoc && isObj(rawDoc.oneTime) ? rawDoc.oneTime : undefined
    const admittedAt = isObj(oneTime?.firstPlay) ? counter(oneTime.firstPlay.admittedAt) : undefined
    // A pending passage is a running launch once admitted; before that it is only a reservation.
    const rawPending = rawDoc && isObj(rawDoc.pending) ? rawDoc.pending : undefined
    const pending = num(rawPending?.admittedAt) !== undefined ? rawPending : undefined
    const calSlot = calendar?.slot ?? calendarByMission.get(id)
      ?? (str(oneTime?.coordinatorSessionID) ? calendarBySession.get(str(oneTime?.coordinatorSessionID)!) : undefined)
      ?? (journal?.sessionID ? calendarBySession.get(journal.sessionID) : undefined)
    const sessionID = str(rawPending?.coordinatorSessionID) ?? str(oneTime?.coordinatorSessionID)
      ?? journal?.sessionID ?? str(cfg?.coordinatorSessionID) ?? str(calSlot?.coordinatorSessionID)
      ?? str(calendar?.args.coordinatorSessionID)

    const rawDocState = rawDoc ? str(rawDoc.state) : undefined
    const policy = isObj(cfg?.launch) ? cfg.launch : undefined
    const ends = isObj(policy?.ends) ? policy.ends : undefined
    const timing = isObj(policy?.timing) ? policy.timing.kind : undefined
    const recurring = !calendar && (timing === "cron" || timing === "every" || timing === "multi")
    const limit = timing === "in" || timing === "at" ? 1 : counter(ends?.maxLaunches)
    const first = counter(rawDoc?.firstPlayedAt), duration = counter(ends?.afterMs)
    const relative = first !== undefined && duration !== undefined ? counter(first + duration) : undefined
    const end = [counter(rawDoc?.slotEndsAt), counter(ends?.at), relative]
      .filter(value => value !== undefined).sort((a, b) => a - b)[0]
    const unanchored = recurring && duration !== undefined && relative === undefined && counter(rawDoc?.slotEndsAt) === undefined
    const exhausted = (end !== undefined && end <= timestamp)
      || (limit !== undefined && (num(rawDoc?.launchedCount) ?? 0) >= limit)
    const schedulesEnabled = rawDocState !== "stopped" && rawDocState !== "finished" && !exhausted && !unanchored
    const calendarPaused = calendar?.schedules.every(schedule => !schedule.enabled) ?? false
    // A whole-calendar pause belongs to the Mission. Its rules stay enabled for resume.
    const converted = calendar
      ? calendar.schedules.map(schedule => calendarPaused ? { ...schedule, enabled: true } : schedule)
      : extractSchedules(id, title, policy, schedulesEnabled, num(rawDoc?.oneShotAt))
    const schedules = converted ?? []

    const runs: MissionRunV3[] = []
    let notStarted = 0
    const appendCalendarRun = (at: number, outcome: unknown) => {
      runs.push({
        id: `run_${stableToken(`${id}\0cal\0${at}\0${runs.length}`, 16)}`, trigger: "schedule",
        status: outcome === "completed" ? "completed" : outcome === "failed" ? "failed" : "stopped",
        startedAt: at, endedAt: at,
      })
    }
    if (rawDoc && Array.isArray(rawDoc.history) && (!calendar || !Array.isArray(calSlot?.history))) {
      for (const h of rawDoc.history) {
        if (!isObj(h)) continue
        if (h.admittedAt === null || h.reason === "not-started") notStarted++
        const o = str(h.outcome)
        runs.push({
          id: str(h.id) ?? `run_${stableToken(`${id}\0${runs.length}`, 16)}`, trigger: "schedule",
          status: o === "completed" ? "completed" : o === "failed" ? "failed" : "stopped",
          startedAt: num(h.createdAt) ?? num(h.dueAt) ?? timestamp, endedAt: num(h.settledAt) ?? num(h.createdAt) ?? timestamp,
        })
      }
    } else if (calSlot && Array.isArray(calSlot.history)) {
      for (const h of calSlot.history) if (isObj(h)) appendCalendarRun(num(h.at) ?? timestamp, str(h.outcome))
    }

    let status: MissionStatus
    let activePass = !!pending || (admittedAt !== undefined && converted?.length === 0)
    if (calendar) {
      const launch = isObj(calendar.slot?.launched) ? calendar.slot.launched : undefined
      // Stop after recovery supersedes both the reopening and the slot's cached failure.
      const reopened = journal?.reopenedAt !== undefined && journal.reopenedAt > (num(launch?.at) ?? 0)
      const finished = journal?.status === "completed" || journal?.status === "failed" ? journal.status : undefined
      const settled = journal?.runState === "stopped" ? finished ?? "stopped"
        : reopened ? undefined : str(launch?.outcome) ?? finished
      const at = num(launch?.at)
      // Manual Play can stop the prepared Mission before the calendar counts its first launch.
      if (settled === "stopped" && (journal?.runState === "stopped"
        || (launch?.missionID === id && launch.placeholder !== true))) stoppedPasses.add(id)
      if (settled && at !== undefined && launch?.placeholder !== true && launch?.missionID === id
        && !(Array.isArray(calSlot?.history) && calSlot.history.some(h => isObj(h) && h.missionID === id && h.at === at))) {
        appendCalendarRun(at, settled)
        separateSlots.add(id)
      }
      // The slot can be recorded before the one-time Mission's first Play was admitted.
      const admitted = !oneTime || !("firstPlay" in oneTime) || admittedAt !== undefined
      activePass = !settled && (!!pending || (!!launch && launch.placeholder !== true && admitted
        && rawDocState === "running" && journal?.runState !== "paused" && journal?.runState !== "stopped"))
      status = calendarPaused ? "paused" : activePass ? "running" : "idle"
    } else if ((rawDoc?.blocked || unanchored) && schedules.length && rawDocState !== "stopped" && journal?.runState !== "stopped") {
      status = "paused"
    } else if (journal?.status === "completed" || journal?.status === "failed") {
      activePass = false
      status = journal.status
      if (schedules.some(s => s.enabled) && status === "completed") status = rawDocState === "paused" ? "paused" : "idle"
    } else if (journal?.runState === "stopped" || rawDocState === "stopped") status = "stopped"
    else if (journal?.runState === "paused" || rawDocState === "paused") status = "paused"
    // An admitted, unsettled launch is running, even once v2 marked its schedule finished for that last launch.
    else if (pending) status = "running"
    else if (rawDocState === "finished" || (exhausted && schedules.length)) status = "completed"
    else if (!converted) status = "draft"
    else if (schedules.length > 0) status = "idle"
    else status = journal?.status ?? (rawDocState === "running" ? "running" : "draft")

    const minCreated = Math.min(num(rawDoc?.createdAt) ?? Number.MAX_SAFE_INTEGER, journal?.createdAt ?? Number.MAX_SAFE_INTEGER)
    const createdAt = minCreated === Number.MAX_SAFE_INTEGER ? timestamp : minCreated
    const updatedAt = Math.max(createdAt, journal?.updatedAt ?? 0, num(rawDoc?.firstPlayedAt) ?? 0)
    if (repairBefore !== undefined && !calendar && schedules.length && (rawDocState === "paused" || rawDocState === "running")) {
      convertedCalendars.set(id, {
        paused: rawDocState === "paused", delayed: timing === "in", history: runs.slice(-MISSION_MAX_RUNS), repairedAt: prior?.get(id),
      })
    }
    if (status === "running" || (status === "paused" && activePass)) {
      // An active v2 launch or one-time Mission keeps its running pass, which then settles like any other.
      const launchedAt = num(pending?.admittedAt) ?? (calendar && isObj(calSlot?.launched) ? num(calSlot.launched.at) : undefined)
      runs.push({
        id: `run_${stableToken(`${id}\0active`, 16)}`, trigger: calendar || pending ? "schedule" : "manual", status: "running",
        startedAt: launchedAt ?? admittedAt ?? updatedAt,
      })
    }
    const goal = goalByMission.get(id)
    const safeTitle = trimText(title, MISSION_TITLE_MAX) || trimText(id, MISSION_TITLE_MAX)
    const safeObjective = trimText(objective, MISSION_OBJECTIVE_MAX) || safeTitle
    const safeNodes = journalNodes(journal)
    // A native calendar owns its total; the underlying one-time document describes only its latest launch.
    const slot = calendar?.slot ?? calendarByMission.get(id)
    const launches = counter(slot ? slot.launches : rawDoc?.launchedCount) ?? 0
    const doc: MissionDocV3 = {
      version: MISSION_V3_VERSION, id, projectID, projectCanonical, parentID: null, rootID: id,
      title: safeTitle, objective: safeObjective, ...(notes ? { notes } : {}),
      template,
      ...(profiles ? { profiles } : {}),
      status, ...(sessionID ? { sessionID } : {}), autoReport: false,
      ...(calendar || (!sessionID && schedules.some(s => s.enabled))
        ? { migrationCalendarDirectory: calendar?.directory ?? projectCanonical } : {}),
      nodes: safeNodes,
      launches: Math.max(launches, runs.length - notStarted),
      ...(recurring && limit !== undefined ? { launchLimit: limit } : {}),
      ...(recurring && end !== undefined ? { launchEndsAt: end } : {}),
      schedules: schedules.slice(0, MISSION_MAX_SCHEDULES), runs: runs.slice(-MISSION_MAX_RUNS), reports: (journal?.reports ?? []).slice(-MISSION_MAX_REPORTS),
      ...(goal ? { goal } : {}), ...(journal?.summary ? { summary: journal.summary } : {}),
      revision: Math.max(1, Math.floor(num(rawDoc?.revision) ?? 1)), createdAt, updatedAt,
    }
    // Settled runs only: the running run of an active launch must not change which duplicate survives.
    const settledRuns = runs.filter(r => r.status !== "running").length
    const score = (schedules.length > 0 ? 1_000_000 : 0) + settledRuns * 1000 + doc.revision * 10 + (goal ? 50 : 0)
    candidates.push({ doc, preparedByMissionID: journal?.preparedByMissionID, nativeCalendar: Boolean(calendar), score })
  }

  const dedupedByKey = new Map<string, typeof candidates[number]>()
  const unkeyed: typeof candidates = []
  let deduplicated = 0
  for (const item of candidates) {
    if (!item.doc.sessionID) { unkeyed.push(item); continue }
    const dedupKey = `${item.doc.title.trim().toLowerCase()}\0${item.doc.sessionID}`
    const existing = dedupedByKey.get(dedupKey)
    if (!existing) { dedupedByKey.set(dedupKey, item); continue }
    if (existing.nativeCalendar && item.nativeCalendar) { unkeyed.push(item); continue }
    deduplicated++
    const pickNew = item.nativeCalendar !== existing.nativeCalendar ? item.nativeCalendar
      : item.score !== existing.score ? item.score > existing.score
      : item.doc.updatedAt !== existing.doc.updatedAt ? item.doc.updatedAt > existing.doc.updatedAt : item.doc.id < existing.doc.id
    if (pickNew) dedupedByKey.set(dedupKey, item)
  }

  const survivors = [...dedupedByKey.values(), ...unkeyed]
  const byId = new Map(survivors.map(item => [item.doc.id, item.doc]))
  for (const item of survivors) {
    const pId = item.preparedByMissionID
    if (!pId || !byId.has(pId) || hasParentCycle([...byId.values()], item.doc.id, pId)) continue
    const parent = byId.get(pId)!
    const current = byId.get(item.doc.id)!
    const parentEndedBeforeChild =
      (parent.status === "completed" || parent.status === "failed" || parent.status === "stopped")
      && parent.updatedAt <= current.createdAt
    if (parentEndedBeforeChild || parent.nodes.length >= MISSION_MAX_NODES) continue
    const child: MissionDocV3 = { ...current, parentID: pId, rootID: parent.rootID, autoReport: true }
    byId.set(child.id, child)
    const nodeStatus: MissionNodeStatus = child.status === "completed" ? "completed"
      : child.status === "failed" ? "failed" : child.status === "running" ? "running" : "pending"
    byId.set(parent.id, {
      ...parent,
      nodes: [...parent.nodes, {
        id: `nod_${stableToken(`${parent.id}\0${child.id}`, 16)}`, key: `sub_${stableToken(child.id, 10)}`,
        kind: "mission", title: child.title, brief: trimText(child.objective, 240), status: nodeStatus,
        blockedBy: [], childMissionID: child.id, ...(child.sessionID ? { sessionID: child.sessionID } : {}),
        createdAt: child.createdAt, updatedAt: child.updatedAt,
      }],
    })
  }

  const resolveRoot = (id: string): string => {
    let cursor = byId.get(id)
    const seen = new Set<string>()
    while (cursor && cursor.parentID && !seen.has(cursor.id)) {
      seen.add(cursor.id)
      const next = byId.get(cursor.parentID)
      if (!next) break
      cursor = next
    }
    return cursor?.id ?? id
  }

  const writtenIDs: string[] = []
  for (const doc of byId.values()) {
    const fixed: MissionDocV3 = stripUndefined({
      ...doc,
      rootID: resolveRoot(doc.id),
      nodes: doc.nodes.slice(0, MISSION_MAX_NODES),
      schedules: doc.schedules.slice(0, MISSION_MAX_SCHEDULES),
    })
    const key = missionDocKey(token, fixed.id)
    const stored = await storage.get(key)
    const stopped = fixed.status === "stopped" || stoppedPasses.has(fixed.id)
    if (repairBefore !== undefined) {
      const existing = stored === undefined ? undefined : decodeMissionDocOption(stored)
      if (existing?._tag !== "Some") continue
      const current = existing.value
      const launch = repairLaunches(current, fixed, repairBefore, separateSlots.has(fixed.id), convertedCalendars.get(fixed.id))
      // The launch upgrade already reads the journal. Keep earlier document repairs settled.
      const restored = prior ? repairReports(current, fixed, true) : repairMigratedDoc(current, fixed, repairBefore)
      const events = eventsByMission.get(fixed.id) ?? []
      const retirement = origin?.(fixed.id)
      const copies = copiedResults(fixed, restored ?? current, replayed.get(fixed.id)?.reports ?? [], repairBefore, retirement === "legacy")
      const copiedLateResult = (node: MissionNodeV3) => copies.has(node.key)
      const retired = repairRetiredResults(fixed, restored ?? current, repairBefore, events, copiedLateResult) ?? restored
      const pass = stopped
        ? repairStoppedPass(fixed, retired ?? current, repairBefore, events, launch?.runs ?? current.runs, copiedLateResult)
        : undefined
      const candidate = repairCopiedSummaries(pass ?? retired ?? current, copies) ?? pass ?? retired
      const repair = candidate && preserveAttribution(current, candidate, fixed, retirement === "excluded")
      if (!launch && !repair) continue
      // Restored receipts are already in the historical total. Bypass the store's append increment for this write.
      const source: MissionStorageAdapter = !launch ? storage : {
        ...storage,
        get: k => storage.get(k),
        set: (k, value) => storage.set(k, k === key && isObj(value) ? { ...value, launches: launch.launches } as Schema.Json : value),
      }
      await new MissionStoreV3(source, projectID, projectCanonical, now)
        .update(fixed.id, current.revision, latest => ({ ...(repair ?? latest), ...launch }))
      writtenIDs.push(fixed.id)
      continue
    }
    if (stored !== undefined) continue
    const validated = decodeMissionDocOption(stopped ? stopPass(fixed, replayed.get(fixed.id)?.lastDispatch) : fixed)
    if (validated._tag === "Some") {
      try {
        validateMissionDocInvariants(validated.value)
      } catch {
        continue
      }
      await storage.set(key, validated.value as unknown as Schema.Json)
      writtenIDs.push(validated.value.id)
    }
  }

  writtenIDs.sort()
  return { skipped: false, migrated: writtenIDs.length, skippedTombstones, deduplicated, missionIDs: writtenIDs }
}
