import {
  MISSION_MAX_NODES, MISSION_MAX_REPORTS, MISSION_MAX_RUNS, MISSION_MAX_SCHEDULES,
  MISSION_OBJECTIVE_MAX, MISSION_TITLE_MAX, MISSION_V3_VERSION,
  stableToken, trimText,
  type MissionDocV3, type MissionGoalStateV3, type MissionNodeStatus, type MissionNodeV3,
  type MissionProfilesV3, type MissionReportV3, type MissionRunV3, type MissionScheduleV3,
  type MissionStatus, type MissionTemplateId,
} from "./schema"
import type { ConvertedCalendar } from "./migrate-launches"
import { hasParentCycle } from "./store"

export type LegacyJsonObj = Record<string, unknown>

export interface LegacyCalendarEntry {
  directory: string
  args: LegacyJsonObj
  slot?: LegacyJsonObj
  schedules: MissionScheduleV3[]
}

export interface LegacyReplayedJournal {
  id: string
  deleted: boolean
  title?: string
  objective?: string
  notes?: string
  template?: MissionTemplateId
  profiles?: MissionProfilesV3
  reopenedAt?: number
  sessionID?: string
  preparedByMissionID?: string
  status?: MissionStatus
  runState?: string
  summary?: string
  createdAt?: number
  updatedAt?: number
  nodes: Map<string, MissionNodeV3>
  reports: MissionReportV3[]
  lastDispatch: Map<string, string>
}

export interface LegacyCandidate {
  doc: MissionDocV3
  preparedByMissionID?: string
  nativeCalendar: boolean
  score: number
}

const isObj = (v: unknown): v is LegacyJsonObj => typeof v === "object" && v !== null && !Array.isArray(v)
const str = (v: unknown): string | undefined => (typeof v === "string" && v.trim() ? v.trim() : undefined)
const num = (v: unknown): number | undefined => (typeof v === "number" && Number.isFinite(v) ? v : undefined)
const counter = (v: unknown) => typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : undefined

export interface BuildLegacyCandidateInput {
  id: string
  projectID: string
  projectCanonical: string
  timestamp: number
  rawDoc?: LegacyJsonObj
  journal?: LegacyReplayedJournal
  calendar?: LegacyCalendarEntry
  calSlot?: LegacyJsonObj
  slotForLaunches?: LegacyJsonObj
  goal?: MissionGoalStateV3
  repairBefore?: number
  prior?: ReadonlyMap<string, number>
  toTemplate: (v: unknown) => MissionTemplateId
  toProfiles: (v: unknown) => MissionProfilesV3 | undefined
  fittingProfiles: (profiles: MissionProfilesV3 | undefined, template: MissionTemplateId) => MissionProfilesV3 | undefined
  extractSchedules: (id: string, title: string, policy: LegacyJsonObj | undefined, enabled: boolean, oneShotAt?: number) => MissionScheduleV3[] | undefined
  journalNodes: (journal?: LegacyReplayedJournal) => MissionNodeV3[]
  separateSlots: Set<string>
  stoppedPasses: Set<string>
  convertedCalendars: Map<string, ConvertedCalendar>
}

function appendCalendarRun(runs: MissionRunV3[], id: string, at: number, outcome: unknown) {
  runs.push({
    id: `run_${stableToken(`${id}\0cal\0${at}\0${runs.length}`, 16)}`,
    trigger: "schedule",
    status: outcome === "completed" ? "completed" : outcome === "failed" ? "failed" : "stopped",
    startedAt: at,
    endedAt: at,
  })
}

function buildLegacyRuns(
  id: string,
  timestamp: number,
  rawDoc: LegacyJsonObj | undefined,
  calendar: LegacyCalendarEntry | undefined,
  calSlot: LegacyJsonObj | undefined,
): { runs: MissionRunV3[]; notStarted: number } {
  const runs: MissionRunV3[] = []
  let notStarted = 0
  if (rawDoc && Array.isArray(rawDoc.history) && (!calendar || !Array.isArray(calSlot?.history))) {
    for (const h of rawDoc.history) {
      if (!isObj(h)) continue
      if (h.admittedAt === null || h.reason === "not-started") notStarted++
      const o = str(h.outcome)
      runs.push({
        id: str(h.id) ?? `run_${stableToken(`${id}\0${runs.length}`, 16)}`,
        trigger: "schedule",
        status: o === "completed" ? "completed" : o === "failed" ? "failed" : "stopped",
        startedAt: num(h.createdAt) ?? num(h.dueAt) ?? timestamp,
        endedAt: num(h.settledAt) ?? num(h.createdAt) ?? timestamp,
      })
    }
  } else if (calSlot && Array.isArray(calSlot.history)) {
    for (const h of calSlot.history) if (isObj(h)) appendCalendarRun(runs, id, num(h.at) ?? timestamp, str(h.outcome))
  }
  return { runs, notStarted }
}

function resolveLegacyStatus(input: {
  id: string
  calendar?: LegacyCalendarEntry
  calendarPaused: boolean
  calSlot?: LegacyJsonObj
  rawDoc?: LegacyJsonObj
  rawDocState?: string
  oneTime?: LegacyJsonObj
  admittedAt?: number
  pending?: LegacyJsonObj
  journal?: LegacyReplayedJournal
  converted?: MissionScheduleV3[]
  schedules: MissionScheduleV3[]
  unanchored: boolean
  exhausted: boolean
  runs: MissionRunV3[]
  separateSlots: Set<string>
  stoppedPasses: Set<string>
}): { status: MissionStatus; activePass: boolean } {
  const {
    id, calendar, calendarPaused, calSlot, rawDoc, rawDocState, oneTime, admittedAt, pending,
    journal, converted, schedules, unanchored, exhausted, runs, separateSlots, stoppedPasses,
  } = input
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
      appendCalendarRun(runs, id, at, settled)
      separateSlots.add(id)
    }
    // The slot can be recorded before the one-time Mission's first Play was admitted.
    const admitted = !oneTime || !("firstPlay" in oneTime) || admittedAt !== undefined
    activePass = !settled && (!!pending || (!!launch && launch.placeholder !== true && admitted
      && rawDocState === "running" && journal?.runState !== "paused" && journal?.runState !== "stopped"))
    return { status: calendarPaused ? "paused" : activePass ? "running" : "idle", activePass }
  }
  if ((rawDoc?.blocked || unanchored) && schedules.length && rawDocState !== "stopped" && journal?.runState !== "stopped") {
    return { status: "paused", activePass }
  }
  if (journal?.status === "completed" || journal?.status === "failed") {
    const status = schedules.some(s => s.enabled) && journal.status === "completed"
      ? (rawDocState === "paused" ? "paused" : "idle")
      : journal.status
    return { status, activePass: false }
  }
  if (journal?.runState === "stopped" || rawDocState === "stopped") return { status: "stopped", activePass }
  if (journal?.runState === "paused" || rawDocState === "paused") return { status: "paused", activePass }
  // An admitted, unsettled launch is running, even once v2 marked its schedule finished for that last launch.
  if (pending) return { status: "running", activePass }
  if (rawDocState === "finished" || (exhausted && schedules.length)) return { status: "completed", activePass }
  if (!converted) return { status: "draft", activePass }
  if (schedules.length > 0) return { status: "idle", activePass }
  return { status: journal?.status ?? (rawDocState === "running" ? "running" : "draft"), activePass }
}

export function buildLegacyCandidate(input: BuildLegacyCandidateInput): LegacyCandidate {
  const {
    id, projectID, projectCanonical, timestamp, rawDoc, journal, calendar, calSlot, slotForLaunches,
    goal, repairBefore, prior, toTemplate, toProfiles, fittingProfiles, extractSchedules, journalNodes,
    separateSlots, stoppedPasses, convertedCalendars,
  } = input
  const cfg = rawDoc && isObj(rawDoc.configuration) ? rawDoc.configuration : undefined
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

  const { runs, notStarted } = buildLegacyRuns(id, timestamp, rawDoc, calendar, calSlot)
  const { status, activePass } = resolveLegacyStatus({
    id, calendar, calendarPaused, calSlot, rawDoc, rawDocState, oneTime, admittedAt, pending,
    journal, converted, schedules, unanchored, exhausted, runs, separateSlots, stoppedPasses,
  })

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
  const safeTitle = trimText(title, MISSION_TITLE_MAX) || trimText(id, MISSION_TITLE_MAX)
  const safeObjective = trimText(objective, MISSION_OBJECTIVE_MAX) || safeTitle
  const safeNodes = journalNodes(journal)
  // A native calendar owns its total; the underlying one-time document describes only its latest launch.
  const launches = counter(slotForLaunches ? slotForLaunches.launches : rawDoc?.launchedCount) ?? 0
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
    schedules: schedules.slice(0, MISSION_MAX_SCHEDULES), runs: runs.slice(-MISSION_MAX_RUNS),
    reports: (journal?.reports ?? []).slice(-MISSION_MAX_REPORTS),
    ...(goal ? { goal } : {}), ...(journal?.summary ? { summary: journal.summary } : {}),
    revision: Math.max(1, Math.floor(num(rawDoc?.revision) ?? 1)), createdAt, updatedAt,
  }
  // Settled runs only: the running run of an active launch must not change which duplicate survives.
  const settledRuns = runs.filter(r => r.status !== "running").length
  const score = (schedules.length > 0 ? 1_000_000 : 0) + settledRuns * 1000 + doc.revision * 10 + (goal ? 50 : 0)
  return { doc, preparedByMissionID: journal?.preparedByMissionID, nativeCalendar: Boolean(calendar), score }
}

export function deduplicateLegacyCandidates(candidates: readonly LegacyCandidate[]): {
  survivors: LegacyCandidate[]
  deduplicated: number
} {
  const dedupedByKey = new Map<string, LegacyCandidate>()
  const unkeyed: LegacyCandidate[] = []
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
  return { survivors: [...dedupedByKey.values(), ...unkeyed], deduplicated }
}

export function linkLegacyParents(survivors: readonly LegacyCandidate[]): Map<string, MissionDocV3> {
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
  return byId
}

export function resolveLegacyRoot(byId: ReadonlyMap<string, MissionDocV3>, id: string): string {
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
