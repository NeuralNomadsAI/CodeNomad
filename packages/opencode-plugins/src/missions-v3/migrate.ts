import { isDeepStrictEqual } from "node:util"
import type { Schema } from "effect"
import {
  MISSION_MAX_NODES, MISSION_MAX_REPORTS, MISSION_MAX_SCHEDULES,
  MISSION_V3_VERSION,
  GLOBAL_PROJECT_ID as GLOBAL_PROJECT, decodeMissionDocOption, missionDocKey, missionMigratedKey, missionProjectPrefix,
  projectTokenFor, stripUndefined, validateMissionDocInvariants,
  type MissionDocV3, type MissionGoalStateV3, type MissionNodeV3,
  type MissionReportV3, type MissionRunV3,
} from "./schema"
import {
  buildLegacyCandidate, deduplicateLegacyCandidates, linkLegacyParents, resolveLegacyRoot,
  type LegacyCandidate, type LegacyReplayedJournal,
} from "./migrate-convert"
import { repairLaunches, type ConvertedCalendar } from "./migrate-launches"
import {
  counter, extractSchedules, fittingProfiles, isObj, journalNodes, legacyCalendarID, num,
  readLegacyCalendars, replayJournalEvents, str, toProfiles, toTemplate,
  type JsonObj, type LegacyAutomation,
} from "./migrate-replay"
import { MissionStoreV3, hasBlockedByCycle, recomputeNodeReadiness, withReportTiming, type MissionStorageAdapter } from "./store"
import { bumpReadEpoch, readSnapshots, withProjectLock } from "./store-ownership"

const LEGACY_DOCS_PREFIX = "codenomad-missions/documents-v1"
const LEGACY_JOURNAL_PREFIX = "codenomad-missions/v2"
const LEGACY_CALENDAR_PREFIX = "codenomad-missions/calendar-v1"
const LEGACY_GOAL_PREFIX = "codenomad-missions/coordinator-goal-v1"
const LAUNCH_REPAIR_VERSION = 3

export interface MigrationReport {
  readonly skipped: boolean
  readonly migrated: number
  readonly skippedTombstones: number
  readonly deduplicated: number
  readonly missionIDs: string[]
}

type ReplayedJournal = LegacyReplayedJournal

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
    const entries = await scanAll(storage, prefix)
    await withProjectLock(`missions-v3:${token}`, async () => {
      let wrote = false
      try {
        for (const entry of entries) {
          const suffix = entry.key.slice(prefix.length)
          if (!suffix || suffix.startsWith("_") || suffix.includes("/")) continue
          const decoded = decodeMissionDocOption(entry.value)
          if (decoded._tag === "None") continue
          const key = missionDocKey(token, decoded.value.id)
          if ((await storage.get(key)) !== undefined) continue
          wrote = true
          readSnapshots.delete(token)
          await storage.set(key, { ...decoded.value, projectID } as unknown as Schema.Json)
          missionIDs.push(decoded.value.id)
        }
      } finally {
        if (wrote) await bumpReadEpoch(storage, token)
      }
    })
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
  const candidates: LegacyCandidate[] = []
  for (const id of new Set([...legacyDocs.keys(), ...replayed.keys(), ...nativeCalendars.keys()])) {
    if (tombstoned.has(id)) continue
    const rawDoc = legacyDocs.get(id), journal = replayed.get(id)
    const calendar = nativeCalendars.get(id)
    const oneTime = rawDoc && isObj(rawDoc.oneTime) ? rawDoc.oneTime : undefined
    const calSlot = calendar?.slot ?? calendarByMission.get(id)
      ?? (str(oneTime?.coordinatorSessionID) ? calendarBySession.get(str(oneTime?.coordinatorSessionID)!) : undefined)
      ?? (journal?.sessionID ? calendarBySession.get(journal.sessionID) : undefined)
    candidates.push(buildLegacyCandidate({
      id, projectID, projectCanonical, timestamp, rawDoc, journal, calendar, calSlot,
      slotForLaunches: calendar?.slot ?? calendarByMission.get(id),
      goal: goalByMission.get(id), repairBefore, prior,
      toTemplate, toProfiles, fittingProfiles, extractSchedules, journalNodes,
      separateSlots, stoppedPasses, convertedCalendars,
    }))
  }

  const { survivors, deduplicated } = deduplicateLegacyCandidates(candidates)
  const byId = linkLegacyParents(survivors)

  const writtenIDs: string[] = []
  if (repairBefore === undefined) {
    await withProjectLock(`missions-v3:${token}`, async () => {
      let wrote = false
      try {
        for (const doc of byId.values()) {
          const fixed: MissionDocV3 = stripUndefined({
            ...doc,
            rootID: resolveLegacyRoot(byId, doc.id),
            nodes: doc.nodes.slice(0, MISSION_MAX_NODES),
            schedules: doc.schedules.slice(0, MISSION_MAX_SCHEDULES),
          })
          const key = missionDocKey(token, fixed.id)
          if ((await storage.get(key)) !== undefined) continue
          const stopped = fixed.status === "stopped" || stoppedPasses.has(fixed.id)
          const validated = decodeMissionDocOption(stopped ? stopPass(fixed, replayed.get(fixed.id)?.lastDispatch) : fixed)
          if (validated._tag !== "Some") continue
          try {
            validateMissionDocInvariants(validated.value)
          } catch {
            continue
          }
          wrote = true
          readSnapshots.delete(token)
          await storage.set(key, validated.value as unknown as Schema.Json)
          writtenIDs.push(validated.value.id)
        }
      } finally {
        if (wrote) await bumpReadEpoch(storage, token)
      }
    })
  } else {
    for (const doc of byId.values()) {
      const fixed: MissionDocV3 = stripUndefined({
        ...doc,
        rootID: resolveLegacyRoot(byId, doc.id),
        nodes: doc.nodes.slice(0, MISSION_MAX_NODES),
        schedules: doc.schedules.slice(0, MISSION_MAX_SCHEDULES),
      })
      const key = missionDocKey(token, fixed.id)
      const stored = await storage.get(key)
      const stopped = fixed.status === "stopped" || stoppedPasses.has(fixed.id)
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
    }
  }

  writtenIDs.sort()
  return { skipped: false, migrated: writtenIDs.length, skippedTombstones, deduplicated, missionIDs: writtenIDs }
}
