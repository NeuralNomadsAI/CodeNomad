import type { Automation } from "@opencode/schema/automation"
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
import { assertProfilesFit } from "./runtime-helpers"
import { MissionStoreV3, hasBlockedByCycle, hasParentCycle, recomputeNodeReadiness, type MissionStorageAdapter } from "./store"

const LEGACY_DOCS_PREFIX = "codenomad-missions/documents-v1"
const LEGACY_JOURNAL_PREFIX = "codenomad-missions/v2"
const LEGACY_CALENDAR_PREFIX = "codenomad-missions/calendar-v1"
const LEGACY_GOAL_PREFIX = "codenomad-missions/coordinator-goal-v1"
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

/**
 * What an earlier converter dropped, taken from a fresh conversion of the same v2 records: missing profiles that fit
 * the current playbook, report artifacts, and the retirement and dependencies of task nodes nothing changed since
 * `migratedBefore` (dependencies only when they form no cycle with the current graph), and the running run of a
 * still-running v2 launch. Undefined when the document needs nothing.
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
  const freshRun = fresh.runs.at(-1)
  const runs = current.status === "running" && current.runs.at(-1)?.status !== "running" && freshRun?.status === "running"
    ? [...current.runs, freshRun].slice(-MISSION_MAX_RUNS) : current.runs
  const freshReports = new Map(fresh.reports.map(r => [r.id, r]))
  const reports = current.reports.map(r => {
    const v2 = freshReports.get(r.id)
    return v2?.artifact !== undefined && r.artifact === undefined ? { ...r, artifact: v2.artifact } : r
  })
  const repaired = { ...current, ...(profiles ? { profiles } : {}), nodes: recomputeNodeReadiness(nodes), reports, runs }
  return JSON.stringify(repaired) === JSON.stringify(current) ? undefined : repaired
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

function mapLegacyTaskStatus(status: unknown): MissionNodeStatus {
  if (status === "completed" || status === "failed" || status === "ready") return status
  if (status === "withdrawn") return "cancelled"
  if (status === "dispatching" || status === "queued") return "running"
  if (status === "blocked" || status === "needs-input") return "blocked"
  return "pending"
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

/** The native Automation owns the recurring rule; a calendar's last launch is a one-time Mission. */
function readLegacyCalendars(
  projectID: string,
  projectCanonical: string,
  automations: readonly LegacyAutomation[],
  slots: ReadonlyMap<string, JsonObj>,
  tombstoned: ReadonlySet<string>,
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
    calendar.schedules.push({
      id: calendar.schedules.length ? `sch_${stableToken(id)}` : `cal:${calendarID}`,
      name: trimText(name, 80),
      kind: "mission",
      enabled: status === "active",
      trigger: { ...trigger, tz: trigger.tz ?? tz },
      ...(conditions.length ? { conditions } : {}),
    })
    calendars.set(missionID, calendar)
  }
  return calendars
}

function extractSchedules(missionID: string, title: string, launch: unknown, enabled: boolean): MissionScheduleV3[] {
  if (!isObj(launch)) return []
  const triggers: MissionTriggerV3[] = []
  const conditions: MissionEventConditionV3[] = []
  if (Array.isArray(launch.when)) {
    for (const item of launch.when) {
      if (!isObj(item)) return []
      if (item.kind === "cron" && str(item.expression)) triggers.push({ type: "cron", cron: str(item.expression)!, tz: str(item.zone) ?? "UTC" })
      else {
        const condition = parseLegacyCondition(item)
        if (!condition) return []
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
    } else if (t.kind === "at" && num(t.at)) {
      triggers.push({ type: "at", at: new Date(num(t.at)!).toISOString(), ...(str(t.zone) ? { tz: str(t.zone) } : {}) })
    } else if (t.kind === "multi" && Array.isArray(t.calendars)) {
      for (const cal of t.calendars) {
        if (isObj(cal) && str(cal.expression)) triggers.push({ type: "cron", cron: str(cal.expression)!, tz: str(cal.zone) ?? "UTC" })
      }
    }
    if (launch.condition != null) {
      const condition = parseLegacyCondition(launch.condition)
      if (!condition) return []
      conditions.push(condition)
    }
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
}

function replayJournalEvents(missionID: string, events: JsonObj[]): ReplayedJournal {
  events.sort((a, b) => (num(a.createdAt) ?? 0) - (num(b.createdAt) ?? 0) || String(a.id ?? "").localeCompare(String(b.id ?? "")))
  const st: ReplayedJournal = { id: missionID, deleted: false, nodes: new Map(), reports: [] }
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
        st.nodes.set(node.key, { ...node, status: "running", ...(sid ? { sessionID: sid } : {}), updatedAt: ts })
      }
    } else if (type === "task.reported" && isObj(evt.report)) {
      const r = evt.report, taskKey = str(r.taskKey)
      const outcome = r.outcome === "completed" || r.outcome === "failed" || r.outcome === "blocked" ? r.outcome : "progress"
      const late = r.late === true || (taskKey ? retired.has(taskKey) : false)
      st.reports.push({
        id: str(r.id) ?? `rpt_${stableToken(`${missionID}\0${ts}\0${st.reports.length}`, 16)}`,
        ...(taskKey ? { nodeKey: taskKey } : {}), sessionID: str(r.sessionId) ?? st.sessionID ?? "unknown",
        outcome, summary: str(r.summary) ?? "",
        evidence: Array.isArray(r.evidence) ? r.evidence.filter((x): x is string => typeof x === "string") : [],
        ...(r.artifact != null ? { artifact: r.artifact } : {}),
        next: Array.isArray(r.next) ? r.next.filter((x): x is string => typeof x === "string") : [],
        createdAt: num(r.createdAt) ?? ts,
        ...(late ? { late: true } : {}),
      })
      // A report arriving after its task's retirement stays in history; the task stays withdrawn.
      const node = taskKey && !retired.has(taskKey) ? st.nodes.get(taskKey) : undefined
      const reportSid = str(r.sessionId)
      const workerSid = reportSid && reportSid !== st.sessionID ? reportSid : undefined
      if (node?.kind === "task") {
        st.nodes.set(node.key, {
          ...node,
          status: mapLegacyTaskStatus(outcome),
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
    // Documents converted before the converter kept profiles, retirements, dependencies and artifacts get them, once.
    const repairedKey = `${missionProjectPrefix(token)}_repaired_v2`
    if ((await storage.get(repairedKey)) === undefined) {
      const missionIDs = await repairMigratedMissions(storage, projectID, projectCanonical, now, listAutomations)
      await storage.set(repairedKey, { version: MISSION_V3_VERSION, repairedAt: now(), missionIDs })
    }
    return { skipped: true, migrated: 0, skippedTombstones: 0, deduplicated: 0, missionIDs: [] }
  }
  const report = await convertLegacy(storage, projectID, projectID, projectCanonical, now, listAutomations)
  // This converter keeps what earlier ones dropped: nothing to repair.
  await storage.set(`${missionProjectPrefix(token)}_repaired_v2`, { version: MISSION_V3_VERSION, repairedAt: now(), missionIDs: [] })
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
): Promise<string[]> {
  const token = projectTokenFor(projectID, projectCanonical)
  const ownMigratedAt = markerTime(await storage.get(missionMigratedKey(token)), "migratedAt")
  const sources: Array<[string, number | undefined]> = [[projectID, ownMigratedAt]]
  if (projectID !== GLOBAL_PROJECT) {
    const globalMigratedAt = markerTime(await storage.get(missionMigratedKey(projectTokenFor(GLOBAL_PROJECT, projectCanonical))), "migratedAt")
    sources.push([GLOBAL_PROJECT, globalMigratedAt ?? markerTime(await storage.get(`${missionProjectPrefix(token)}_recovered_global`), "recoveredAt")])
  }
  const repaired = new Set<string>()
  for (const [legacyID, before] of sources) {
    if (before === undefined) continue
    const report = await convertLegacy(storage, legacyID, projectID, projectCanonical, now, listAutomations, before)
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
  const nativeCalendars = readLegacyCalendars(legacyProjectID, projectCanonical, automations, calendarSlots, tombstoned)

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

  const candidates: Array<{ doc: MissionDocV3; preparedByMissionID?: string; nativeCalendar: boolean; score: number }> = []
  const timestamp = now()
  for (const id of new Set([...legacyDocs.keys(), ...replayed.keys(), ...nativeCalendars.keys()])) {
    if (tombstoned.has(id)) continue
    const rawDoc = legacyDocs.get(id), journal = replayed.get(id)
    const cfg = rawDoc && isObj(rawDoc.configuration) ? rawDoc.configuration : undefined
    const calendar = nativeCalendars.get(id)
    const title = str(calendar?.args.title) ?? str(cfg?.title) ?? journal?.title
      ?? trimText(str(cfg?.objective) ?? journal?.objective ?? id, 80)
    const objective = str(calendar?.args.objective) ?? str(cfg?.objective) ?? journal?.objective ?? title
    const notes = str(calendar?.args.notes) ?? (typeof cfg?.notes === "string" ? cfg.notes : journal?.notes)
    const profiles = toProfiles(calendar?.args.profiles) ?? toProfiles(cfg?.profiles) ?? journal?.profiles
    const oneTime = rawDoc && isObj(rawDoc.oneTime) ? rawDoc.oneTime : undefined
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
    const schedulesEnabled = rawDocState !== "paused" && rawDocState !== "stopped" && rawDocState !== "finished"
    const calendarPaused = calendar?.schedules.every(schedule => !schedule.enabled) ?? false
    // The Mission owns a whole-calendar pause; resuming it re-enables all its rules.
    const schedules = calendar
      ? calendar.schedules.map(schedule => calendarPaused ? { ...schedule, enabled: true } : schedule)
      : extractSchedules(id, title, cfg?.launch, schedulesEnabled)

    const runs: MissionRunV3[] = []
    if (rawDoc && Array.isArray(rawDoc.history) && (!calendar || !Array.isArray(calSlot?.history))) {
      for (const h of rawDoc.history) {
        if (!isObj(h)) continue
        const o = str(h.outcome)
        runs.push({
          id: str(h.id) ?? `run_${stableToken(`${id}\0${runs.length}`, 16)}`, trigger: "schedule",
          status: o === "completed" ? "completed" : o === "failed" ? "failed" : "stopped",
          startedAt: num(h.createdAt) ?? num(h.dueAt) ?? timestamp, endedAt: num(h.settledAt) ?? num(h.createdAt) ?? timestamp,
        })
      }
    } else if (calSlot && Array.isArray(calSlot.history)) {
      for (const h of calSlot.history) {
        if (!isObj(h)) continue
        const at = num(h.at) ?? timestamp, o = str(h.outcome)
        runs.push({
          id: `run_${stableToken(`${id}\0cal\0${at}\0${runs.length}`, 16)}`, trigger: "schedule",
          status: o === "completed" ? "completed" : o === "failed" ? "failed" : "stopped", startedAt: at, endedAt: at,
        })
      }
    }

    let status: MissionStatus
    if (calendar) {
      const launch = isObj(calendar.slot?.launched) ? calendar.slot.launched : undefined
      // A coordinator that reopened the launch after its recorded outcome is still running it.
      const reopened = journal?.reopenedAt !== undefined && journal.reopenedAt > (num(launch?.at) ?? 0)
      const settled = !reopened && (str(launch?.outcome) || journal?.status === "completed" || journal?.status === "failed")
      const activeLaunch = pending || (launch && launch.placeholder !== true && rawDocState === "running"
        && journal?.runState !== "paused" && journal?.runState !== "stopped")
      status = calendarPaused ? "paused" : activeLaunch && !settled ? "running" : "idle"
    } else if (journal?.status === "completed" || journal?.status === "failed") {
      status = schedules.some(s => s.enabled) && journal.status === "completed" ? "idle" : journal.status
    } else if (journal?.runState === "stopped" || rawDocState === "stopped") status = "stopped"
    else if (journal?.runState === "paused" || rawDocState === "paused") status = "paused"
    // An admitted, unsettled launch is running, even once v2 marked its schedule finished for that last launch.
    else if (pending) status = "running"
    else if (rawDocState === "finished") status = "completed"
    else if (schedules.length > 0 && !pending) status = schedulesEnabled ? "idle" : "paused"
    else status = journal?.status ?? (rawDocState === "running" ? "running" : "draft")

    const minCreated = Math.min(num(rawDoc?.createdAt) ?? Number.MAX_SAFE_INTEGER, journal?.createdAt ?? Number.MAX_SAFE_INTEGER)
    const createdAt = minCreated === Number.MAX_SAFE_INTEGER ? timestamp : minCreated
    const updatedAt = Math.max(createdAt, journal?.updatedAt ?? 0, num(rawDoc?.firstPlayedAt) ?? 0)
    if (status === "running" && runs.at(-1)?.status !== "running") {
      // An active v2 launch or one-time Mission keeps its running pass, which then settles like any other.
      const launchedAt = num(pending?.admittedAt) ?? (isObj(calSlot?.launched) ? num(calSlot.launched.at) : undefined)
      runs.push({
        id: `run_${stableToken(`${id}\0active`, 16)}`, trigger: calendar || pending ? "schedule" : "manual", status: "running",
        startedAt: launchedAt ?? updatedAt,
      })
    }
    const goal = goalByMission.get(id)
    const safeTitle = trimText(title, MISSION_TITLE_MAX) || trimText(id, MISSION_TITLE_MAX)
    const safeObjective = trimText(objective, MISSION_OBJECTIVE_MAX) || safeTitle
    const safeNodes = recomputeNodeReadiness(
      breakBlockedByCycles(journal ? [...journal.nodes.values()].slice(0, MISSION_MAX_NODES) : []),
    )
    const doc: MissionDocV3 = {
      version: MISSION_V3_VERSION, id, projectID, projectCanonical, parentID: null, rootID: id,
      title: safeTitle, objective: safeObjective, ...(notes ? { notes } : {}),
      template: toTemplate(calendar?.args.template ?? cfg?.template ?? journal?.template),
      ...(profiles ? { profiles } : {}),
      status, ...(sessionID ? { sessionID } : {}), autoReport: false,
      ...(calendar ? { migrationCalendarDirectory: calendar.directory } : {}),
      nodes: safeNodes,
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
    if (parentEndedBeforeChild) continue
    const child: MissionDocV3 = { ...current, parentID: pId, rootID: parent.rootID, autoReport: true }
    byId.set(child.id, child)
    if (
      parent.nodes.length < MISSION_MAX_NODES &&
      !parent.nodes.some(n => n.kind === "mission" && n.childMissionID === child.id)
    ) {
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
    if (repairBefore !== undefined) {
      const existing = stored === undefined ? undefined : decodeMissionDocOption(stored)
      if (existing?._tag === "Some" && repairMigratedDoc(existing.value, fixed, repairBefore)) {
        // Through the store's project lock, against the latest document, so a concurrent edit is not lost.
        await new MissionStoreV3(storage, projectID, projectCanonical)
          .update(fixed.id, undefined, latest => repairMigratedDoc(latest, fixed, repairBefore) ?? latest)
        writtenIDs.push(fixed.id)
      }
      continue
    }
    if (stored !== undefined) continue
    const validated = decodeMissionDocOption(fixed)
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
