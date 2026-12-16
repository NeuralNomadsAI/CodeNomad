import type { Automation } from "@opencode/schema/automation"
import { Option, Schema } from "effect"
import { conditionKey } from "./events"
import type { LegacyReplayedJournal } from "./migrate-convert"
import { getPlaybook } from "./playbooks"
import { assertProfilesFit, mapReportToNodeStatus } from "./runtime-helpers"
import {
  MissionProfilesV3Schema, MISSION_MAX_NODES, MISSION_MAX_SCHEDULES, ownedByProject, stableToken, trimText,
  type MissionEventConditionV3, type MissionNodeV3, type MissionProfilesV3, type MissionScheduleV3,
  type MissionTemplateId, type MissionTriggerV3,
} from "./schema"
import { hasBlockedByCycle, recomputeNodeReadiness } from "./store"

const LEGACY_CALENDAR_CODE = "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }"
const VALID_TEMPLATES = new Set<MissionTemplateId>(["custom", "debug", "wayfinder", "delivery", "compare"])
const decodeProfiles = Schema.decodeUnknownOption(MissionProfilesV3Schema)

export type JsonObj = Record<string, unknown>
export type LegacyAutomation = Pick<Automation.Info,
  "id" | "projectID" | "sessionID" | "directory" | "name" | "trigger" | "tz" | "status" | "action">

export const isObj = (v: unknown): v is JsonObj => typeof v === "object" && v !== null && !Array.isArray(v)
export const str = (v: unknown): string | undefined => (typeof v === "string" && v.trim() ? v.trim() : undefined)
export const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined)
export const counter = (v: unknown) => typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : undefined
export const toTemplate = (v: unknown): MissionTemplateId =>
  typeof v === "string" && VALID_TEMPLATES.has(v as MissionTemplateId) ? (v as MissionTemplateId) : "custom"

/** v2 profiles share the v3 shape; unreadable ones are dropped, leaving OpenCode's defaults. */
export const toProfiles = (v: unknown): MissionProfilesV3 | undefined => (isObj(v) ? Option.getOrUndefined(decodeProfiles(v)) : undefined)

/** The part of v2 profiles that still fits the Mission's current playbook: its roles, else the coordinator alone. */
export function fittingProfiles(profiles: MissionProfilesV3 | undefined, template: MissionTemplateId): MissionProfilesV3 | undefined {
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

export function parseLegacyCondition(raw: unknown): MissionEventConditionV3 | undefined {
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

export function legacyCalendarID(raw: unknown): string | undefined {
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
export function readLegacyCalendars(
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
export function extractSchedules(missionID: string, title: string, launch: unknown, enabled: boolean, oneShotAt?: number): MissionScheduleV3[] | undefined {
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

export function journalNodes(journal?: LegacyReplayedJournal) {
  return recomputeNodeReadiness(breakBlockedByCycles(journal ? [...journal.nodes.values()].slice(0, MISSION_MAX_NODES) : []))
}

export function replayJournalEvents(missionID: string, events: JsonObj[], historical?: "before-retirement" | "before-timing"): LegacyReplayedJournal {
  events.sort((a, b) => (num(a.createdAt) ?? 0) - (num(b.createdAt) ?? 0) || String(a.id ?? "").localeCompare(String(b.id ?? "")))
  const st: LegacyReplayedJournal = { id: missionID, deleted: false, nodes: new Map(), reports: [], lastDispatch: new Map() }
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
