import { isDeepStrictEqual } from "node:util"
import type { Schema } from "effect"
import { hubSlot } from "./runtime-hub"
import { commitMissionWrites, repairTerminalDocs, type MissionWrite } from "./store-commit"
import {
  MISSION_MAX_REPORTS, MISSION_MAX_RUNS, activeRun, decodeMissionDoc, decodeMissionDocOption, lastAdmittedRun, passID,
  isLiveMissionStatus, isTerminalMissionStatus, missionDocKey, missionProjectPrefix, projectTokenFor, stableToken, stripUndefined, validateMissionDocInvariants,
  beforeFirstPass, pruneDeferredTicks, type MissionDocV3, type MissionNodeV3, type MissionReportV3, type MissionTreeRollup,
} from "./schema"

export type MissionStoreErrorCode = "not-found" | "conflict" | "cycle" | "invalid" | "already-exists"

export class MissionStoreError extends Error {
  constructor(readonly code: MissionStoreErrorCode, message: string) {
    super(message)
    this.name = "MissionStoreError"
  }
}

export class MissionRevisionConflict extends MissionStoreError {
  constructor(readonly missionID: string, readonly expectedRevision: number, actual: number) {
    super("conflict", `Mission ${missionID} revision conflict: expected ${expectedRevision}, got ${actual}`)
  }
}

export function requireRevision(missionID: string, doc: MissionDocV3 | undefined, expectedRevision?: number): MissionDocV3 {
  if (!doc) throw new MissionStoreError("not-found", `Mission ${missionID} not found`)
  if (expectedRevision !== undefined && doc.revision !== expectedRevision) {
    throw new MissionRevisionConflict(missionID, expectedRevision, doc.revision)
  }
  return doc
}

// Preserve the reader's legacy classification before an edit or archival loses the cancellation time.
export function withReportTiming(report: MissionReportV3, node: MissionNodeV3): MissionReportV3 {
  return report.late === undefined && node.status === "cancelled"
    ? { ...report, late: report.createdAt > node.updatedAt } : report
}

export interface MissionStorageAdapter {
  get(key: string): Promise<Schema.Json | undefined>
  set(key: string, value: Schema.Json): Promise<void>
  remove(key: string): Promise<void>
  scan(options: { prefix: string; after?: string; limit?: number }): Promise<{
    readonly entries: readonly { readonly key: string; readonly value: Schema.Json }[]
    readonly next?: string
  }>
}

// Independently loaded plugin copies write the same project KV documents.
type OpeningDispatch = {
  at?: number; monotonicAt?: number; created?: number; idle?: boolean; refused?: boolean; confirmed?: boolean
  background?: { busyAt: number; at?: number }; inherited?: string | null
}
const projectLocks = hubSlot("store.projectLocks", () => new Map<string, Promise<void>>())
const wakePaths = hubSlot("store.wakePaths", () => new Set<Set<string>>())
const openingPaths = hubSlot("store.openingPaths", () => new Map<AbortController, string[]>())
export const openingDispatches = hubSlot("store.openingDispatches", () => new Map<string, OpeningDispatch>())

function invalidateWakePaths(project: string, id: string) {
  if (!wakePaths.size) return
  const key = missionDocKey(project, id)
  for (const path of wakePaths) if (path.has(key)) wakePaths.delete(path)
}
// A reserved worker can still report to its owner. Deletion reserves without an owner.
type SessionReservation = { owner: string; promotions: Map<string, () => Promise<void>> }
const { reservedSessions, removingMissions } = hubSlot("store.reservations", () => ({
  reservedSessions: new Map<string, SessionReservation | null>(),
  removingMissions: new Map<string, Set<string>>(),
}))

async function withProjectLock<T>(lockKey: string, task: () => Promise<T>): Promise<T> {
  const previous = projectLocks.get(lockKey) ?? Promise.resolve()
  let release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  const tail = previous.then(() => gate, () => gate)
  projectLocks.set(lockKey, tail)
  await previous.catch(() => undefined)
  try {
    return await task()
  } finally {
    release()
    if (projectLocks.get(lockKey) === tail) projectLocks.delete(lockKey)
  }
}

function openAssignment(node: MissionNodeV3) {
  return node.status !== "completed" && node.status !== "cancelled" && node.status !== "failed"
}

function checkChildDependency(link: MissionNodeV3, dependent: MissionNodeV3) {
  if (link.status !== "completed" && openAssignment(dependent)) {
    throw new MissionStoreError("invalid", `Resolve ${dependent.key}'s dependency on ${link.key} before removing this Mission`)
  }
}

/** Moves and deletions retire the link's key together with its satisfied edges. */
export function unlinkChild(parent: MissionDocV3, childID: string, updatedAt: number, outcome?: "completed" | "failed") {
  const link = parent.nodes.find(n => n.kind === "mission" && n.childMissionID === childID)
  if (!link) return parent.nodes
  return parent.nodes.filter(n => n !== link).map(n => {
    if (!n.blockedBy.includes(link.key)) return n
    checkChildDependency(outcome ? { ...link, status: outcome } : link, n)
    return { ...n, blockedBy: n.blockedBy.filter(key => key !== link.key), updatedAt }
  })
}

function eligibleAssignment(doc: MissionDocV3, node: MissionNodeV3) {
  if (node.status === "pending" || doc.pendingStopSessionIDs || doc.status === "stopped") return false
  // A settled pass can still have executing workers, but cannot claim future work.
  return isTerminalMissionStatus(doc.status) ? node.status === "running" : openAssignment(node)
}

function activeAssignment(doc: MissionDocV3, node: MissionNodeV3) {
  return typeof doc.workerOrder?.[node.id] !== "object" && eligibleAssignment(doc, node)
}

export function reportOrder(doc: MissionDocV3, id: string) {
  const binding = doc.workerOrder?.[id] ?? 0
  return typeof binding === "object" && "history" in binding ? binding.history : binding
}

function deferredAssignment(doc: MissionDocV3, node: MissionNodeV3) {
  const order = doc.workerOrder?.[node.id]
  return typeof order === "object" && "reserved" in order && eligibleAssignment(doc, node)
}

function hasDeferredAssignments(doc: MissionDocV3) {
  return doc.workerOrder && doc.nodes.some(node => deferredAssignment(doc, node))
}

function preassigned(doc: MissionDocV3, node: MissionNodeV3) {
  return node.status === "pending" && doc.workerExecution?.[node.id] === undefined
}

export function hasBlockedByCycle(nodes: readonly MissionNodeV3[]): boolean {
  const edges = new Map(nodes.map(n => [n.key, n.blockedBy] as const))
  const state = new Map<string, 0 | 1 | 2>()
  const visit = (key: string): boolean => {
    const cur = state.get(key) ?? 0
    if (cur === 1) return true
    if (cur === 2) return false
    state.set(key, 1)
    for (const dep of edges.get(key) ?? []) {
      if (edges.has(dep) && visit(dep)) return true
    }
    state.set(key, 2)
    return false
  }
  return nodes.some(n => visit(n.key))
}

export function hasParentCycle(docs: readonly MissionDocV3[], missionID: string, candidateParentID: string | null): boolean {
  return parentChain(docs, missionID, candidateParentID) === undefined
}

function parentChain(docs: readonly MissionDocV3[], missionID: string, parentID: string | null) {
  const chain: MissionDocV3[] = []
  if (parentID === null) return chain
  const byId = new Map(docs.map(d => [d.id, d]))
  const visited = new Set<string>([missionID])
  let cursor: string | null = parentID
  while (cursor !== null) {
    if (visited.has(cursor)) return
    visited.add(cursor)
    const parent = byId.get(cursor)
    if (!parent) break
    chain.push(parent)
    cursor = parent.parentID
  }
  return chain
}

function canRun(doc: MissionDocV3) {
  return doc.status === "running" || doc.status === "idle"
}

function awaitingOpening(doc: MissionDocV3) {
  return doc.status === "running" && doc.autonomy && doc.pendingInstruction
}

// Parent-first snapshots include intermediate drafts. Defer the whole path
// behind an unresolved opening, not just descendants with their own receipt.
export function releasedWork(docs: readonly MissionDocV3[], resumedOpenings?: ReadonlySet<string>) {
  const held = new Set<string>()
  return docs.filter(doc => {
    if (doc.parentID && held.has(doc.parentID)) {
      held.add(doc.id)
      return false
    }
    if (resumedOpenings?.has(doc.id)) return false
    if (awaitingOpening(doc)) held.add(doc.id)
    // Resume walks its pre-control snapshot. A paused native Goal may
    // already be active by the time the reservation drains the receipt.
    if (resumedOpenings) return true
    return doc.deferredTicks?.length || (doc.status === "running"
      && (doc.autonomy || doc.pendingInstruction || doc.goal?.childWait || doc.goal?.childResult || doc.goal?.blockedRestart))
  })
}

export class MissionAncestorConflict extends MissionStoreError {
  readonly stopping: boolean

  constructor(parent: MissionDocV3) {
    super("conflict", `Parent mission ${parent.id} is ${parent.status}`)
    this.stopping = parent.status === "stopped" || !!parent.pendingStopSessionIDs
  }
}

export function allowsChildAdmission(parent: MissionDocV3) {
  return parent.status !== "paused" && parent.status !== "stopped" && !parent.pendingStopSessionIDs && !awaitingOpening(parent)
}

export function assertChildAdmission(parent: MissionDocV3) {
  if (!allowsChildAdmission(parent)) throw new MissionAncestorConflict(parent)
}

export function suspendedCalendar(parent: MissionDocV3) {
  return parent.status === "paused" && !parent.pendingStopSessionIDs && !parent.gracefulPause
    && !parent.runs.some(run => run.status === "running")
    && (parent.calendarSuspended === true || parent.schedules.some(s => s.enabled && !s.automationID && s.lastOutcome === "failed"))
}

// A suspended calendar may explain a delay only when the rest of the path admits work.
function checkCalendarPath(docs: readonly MissionDocV3[], doc: MissionDocV3) {
  let suspended = false
  for (const parent of requireAncestors(docs, doc, false)) {
    if (suspendedCalendar(parent) || awaitingOpening(parent)) suspended = true
    else assertChildAdmission(parent)
  }
  return suspended
}

// Drafts survive a tree pause. Check the entire ancestry from the same
// project snapshot as the admission, even after the reservation has ended.
function requireAncestors(docs: readonly MissionDocV3[], doc: MissionDocV3, admitting = canRun(doc)) {
  const chain = parentChain(docs, doc.id, doc.parentID)
  if (!chain) throw new MissionStoreError("cycle", `Parent relationship introduces a cycle for ${doc.id}`)
  const missing = chain.length ? chain.at(-1)!.parentID : doc.parentID
  if (missing !== null) throw new MissionStoreError("not-found", `Parent mission ${missing} not found`)
  if (admitting) chain.forEach(assertChildAdmission)
  return chain
}

export function recomputeNodeReadiness(nodes: readonly MissionNodeV3[]): MissionNodeV3[] {
  const statusByKey = new Map(nodes.map(n => [n.key, n.status]))
  return nodes.map(node => {
    if (node.status !== "pending" && node.status !== "ready") return node
    const depsDone = node.blockedBy.every(dep => statusByKey.get(dep) === "completed")
    const nextStatus = node.blockedBy.length === 0 || depsDone ? "ready" : "pending"
    return node.status === nextStatus ? node : { ...node, status: nextStatus }
  })
}

export function computeRollup(rootID: string, docs: readonly MissionDocV3[]): MissionTreeRollup {
  const byId = new Map(docs.map(d => [d.id, d]))
  const byParent = new Map<string, MissionDocV3[]>()
  for (const doc of docs) {
    if (doc.parentID !== null) {
      const list = byParent.get(doc.parentID) ?? []
      list.push(doc)
      byParent.set(doc.parentID, list)
    }
  }
  const subtree: MissionDocV3[] = []
  const visited = new Set<string>()
  const queue = byId.has(rootID) ? [rootID] : []
  while (queue.length > 0) {
    const id = queue.shift()!
    if (visited.has(id)) continue
    visited.add(id)
    const doc = byId.get(id)
    if (!doc) continue
    subtree.push(doc)
    for (const child of byParent.get(id) ?? []) {
      if (!visited.has(child.id)) queue.push(child.id)
    }
  }

  let activeMissions = 0, idleMissions = 0, pausedMissions = 0, completedMissions = 0, failedMissions = 0
  let totalTasks = 0, runningTasks = 0, blockedTasks = 0, completedTasks = 0, failedTasks = 0, scheduledCount = 0

  for (const doc of subtree) {
    if (doc.status === "running") activeMissions++
    else if (doc.status === "idle") idleMissions++
    else if (doc.status === "paused") pausedMissions++
    else if (doc.status === "completed") completedMissions++
    else if (doc.status === "failed") failedMissions++
    scheduledCount += doc.schedules.filter(s => s.enabled).length
    for (const node of doc.nodes) {
      if (node.kind !== "task") continue
      totalTasks++
      if (node.status === "running") runningTasks++
      else if (node.status === "blocked") blockedTasks++
      else if (node.status === "completed") completedTasks++
      else if (node.status === "failed") failedTasks++
    }
  }

  return {
    missionID: rootID, totalMissions: subtree.length, activeMissions, idleMissions, pausedMissions,
    completedMissions, failedMissions, totalTasks, runningTasks, blockedTasks, completedTasks, failedTasks, scheduledCount,
  }
}

export function uniqueSubMissionNodeKey(nodes: readonly MissionNodeV3[], childMissionID: string): string {
  const used = new Set(nodes.map(n => n.key))
  const preferred = `sub_${childMissionID.slice(-8)}`
  if (!used.has(preferred)) return preferred
  const full = `sub_${childMissionID}`
  if (!used.has(full)) return full
  for (let n = 2; ; n += 1) {
    const candidate = `${preferred}_${n}`
    if (!used.has(candidate)) return candidate
  }
}

type Assignment = { mission: MissionDocV3; node: MissionNodeV3; order: number; rank: number }
type WorkerOrder = NonNullable<MissionDocV3["workerOrder"]>[string]
type TaskAssignment = { readonly key: string; readonly sessionID?: string }
type ReportWorker = { id: string; sessionID: string; order: number; byCoordinator: boolean }
type WorkerChange = { worker?: ReportWorker; assignment?: TaskAssignment; replay?: boolean }
type SessionOwner = { mission: MissionDocV3; node?: MissionNodeV3; order?: number }

// Closing a Mission preserves its local task selection without keeping the
// worker claimed across Missions. Stop and cancellation use execution history.
function taskPriority({ mission, node }: Assignment) {
  if (typeof mission.workerOrder?.[node.id] !== "object" && !mission.pendingStopSessionIDs && mission.status !== "stopped"
    && openAssignment(node) && node.status !== "pending") {
    return node.status === "running" ? 4 : 3
  }
  return mission.workerExecution?.[node.id] !== undefined ? 2 : 1
}

/** One ownership decision for routing, report admission and interruption.
 * A conversation can serve successive tasks within one Mission, but two
 * concurrent Missions claiming it as a worker are ambiguous. */
function sessionOwners(docs: readonly MissionDocV3[], only?: string) {
  const coordinators = new Map<string, MissionDocV3 | null>()
  const active = new Map<string, Assignment | null>()
  const history = new Map<string, Assignment>()
  const tied = new Set<string>()
  const local = new Map<string, Assignment>()
  for (const mission of docs) {
    const coordinator = mission.sessionID
    if (coordinator && (only === undefined || coordinator === only)) {
      // Migrated launches share a coordinator. Only a sole live owner can control it.
      const prior = coordinators.get(coordinator)
      if (prior === undefined || (prior && !isLiveMissionStatus(prior.status))) coordinators.set(coordinator, mission)
      else if (isLiveMissionStatus(mission.status)) coordinators.set(coordinator, null)
    }
    local.clear()
    for (const node of mission.nodes) {
      const sid = node.sessionID
      if (node.kind !== "task" || !sid || (only !== undefined && sid !== only)) continue
      const order = reportOrder(mission, node.id)
      if (typeof order !== "number" || preassigned(mission, node)) continue
      // Stop cancels only running tasks. A sibling left blocked cannot take over its retry.
      if (mission.pendingStopSessionIDs?.includes(sid) && node.status !== "cancelled") continue
      const candidate = { mission, node, order, rank: mission.workerExecution?.[node.id] ?? order }
      const prior = local.get(sid)
      // Unranked history follows the last open task, then document order.
      const difference = prior && (taskPriority(candidate) - taskPriority(prior)
        || candidate.rank - prior.rank || Number(openAssignment(node)) - Number(openAssignment(prior.node)))
      if (difference === undefined || difference >= 0) local.set(sid, candidate)
    }
    for (const [sid, candidate] of local) {
      if (activeAssignment(mission, candidate.node)) {
        active.set(sid, active.has(sid) ? null : candidate)
      } else {
        const prior = history.get(sid)
        if (!prior || candidate.rank > prior.rank) {
          history.set(sid, candidate)
          const binding = mission.workerOrder?.[candidate.node.id]
          if (typeof binding === "object" && "history" in binding && binding.tied) tied.add(sid)
          else tied.delete(sid)
        } else if (candidate.rank === prior.rank) tied.add(sid)
      }
    }
  }
  return (sid: string): SessionOwner | null | undefined => {
    const coordinator = coordinators.get(sid)
    if (coordinator !== undefined) return coordinator && { mission: coordinator }
    return active.has(sid) ? active.get(sid) : tied.has(sid) ? null : history.get(sid)
  }
}

/** A migration may leave several tasks tied at zero. Only dispatch or the
 * current owner's own result can advance the execution rank. */
function executionOrder(docs: readonly MissionDocV3[]) {
  const owners = sessionOwners(docs)
  const highest = new Map<string, number>()
  const tied = new Set<string>()
  for (const doc of docs) for (const node of doc.nodes) {
    const sid = node.sessionID
    if (node.kind !== "task" || !sid) continue
    const binding = reportOrder(doc, node.id)
    if (typeof binding !== "number") continue
    const rank = doc.workerExecution?.[node.id] ?? binding
    const previous = highest.get(sid) ?? -1
    if (rank > previous) {
      highest.set(sid, rank)
      tied.delete(sid)
    } else if (rank === previous) tied.add(sid)
  }
  return (missionID: string, nodeID: string, sid: string, order: number, dispatch: boolean) => {
    const owner = owners(sid)
    if (!dispatch && (owner?.mission.id !== missionID || owner.node?.id !== nodeID)) return
    const rank = highest.get(sid) ?? 0
    return order < rank || tied.has(sid) ? rank + 1 : order
  }
}

// Retaining a dependency keeps its result, not a fallback route to its former worker.
// Use the same local selection as report admission before the plan loses the last task.
function retireArchivedPredecessors(
  current: MissionDocV3, next: MissionDocV3, orders: Map<string, WorkerOrder>, execution: Map<string, number>,
) {
  const owner = sessionOwners([current])
  const kept = new Set(next.nodes.map(n => n.id))
  for (const node of next.nodes) {
    if (node.kind !== "task" || !node.sessionID || activeAssignment(next, node) || preassigned(next, node)) continue
    const last = owner(node.sessionID)?.node
    if (!last || kept.has(last.id)) continue
    const order = reportOrder(current, node.id)
    if (typeof order !== "number") continue
    const rank = Math.max(execution.get(node.id) ?? 0, order)
    // Requeued work can reclaim the worker when ready. Evidence-only history cannot.
    const waiting = node.status === "pending" && typeof current.workerOrder?.[node.id] !== "object"
    orders.set(node.id, waiting ? { reserved: rank } : { retired: rank })
    execution.delete(node.id)
  }
}

// Archiving a stopped calendar or deleting it cannot decide a tie between
// histories. Keep the remaining unranked claims ambiguous until a real handoff.
async function retainHistoryTies(
  current: MissionDocV3, remaining: ReadonlyMap<string, WorkerOrder>, list: () => Promise<MissionDocV3[]>,
  changes: Map<MissionDocV3, MissionDocV3>,
) {
  if (!current.workerOrder) return
  const dropped = new Set<string>()
  for (const n of current.nodes) {
    const binding = current.workerOrder[n.id]
    if (n.sessionID && typeof binding === "object" && "history" in binding) dropped.add(n.sessionID)
  }
  for (const n of current.nodes) {
    const binding = remaining.get(n.id)
    if (n.sessionID && typeof binding === "object" && "history" in binding) dropped.delete(n.sessionID)
  }
  if (!dropped.size) return
  const docs = await list()
  const owner = sessionOwners(docs)
  for (const sid of dropped) if (owner(sid) !== null) dropped.delete(sid)
  if (!dropped.size) return
  for (const doc of docs) {
    if (doc.id === current.id || doc.pendingStopSessionIDs) continue
    const source = changes.get(doc) ?? doc
    let orders: Record<string, WorkerOrder> | undefined
    for (const n of doc.nodes) {
      if (n.kind !== "task" || !n.sessionID || !dropped.has(n.sessionID) || activeAssignment(doc, n) || preassigned(doc, n)
        || reportOrder(source, n.id) !== 0 || doc.workerExecution?.[n.id]) continue
      orders ??= { ...source.workerOrder }
      orders[n.id] = { history: 0, tied: true }
    }
    if (orders) changes.set(doc, { ...source, workerOrder: orders })
  }
}

/** Revoke the predecessor on its own document before publishing the handoff.
 * The private marks live exactly as long as the tasks they protect. */
async function workerBindings(
  projectToken: string, current: MissionDocV3, next: MissionDocV3, list: () => Promise<MissionDocV3[]>,
  retired: Map<MissionDocV3, MissionDocV3>, postpone: (reservation: SessionReservation, old: MissionNodeV3) => boolean,
  { worker: report, assignment }: WorkerChange,
) {
  const prior = new Map(current.nodes.map(n => [n.id, n]))
  const orders = new Map<string, WorkerOrder>()
  const execution = new Map<string, number>()
  let docs: MissionDocV3[] | undefined
  let rank: ReturnType<typeof executionOrder> | undefined
  for (const n of next.nodes) {
    if (n.kind !== "task" || !n.sessionID) continue
    const previousNode = prior.get(n.id)
    const old = previousNode?.sessionID === n.sessionID ? previousNode : undefined
    let binding = old && current.workerOrder?.[n.id]
    // Migration can close an unranked binding without revoking its evidence route.
    const proposed = old && next.workerOrder?.[n.id]
    if (binding === undefined && typeof proposed === "object" && "history" in proposed) binding = proposed
    // Naming the same worker on open work requests a new assignment. A retained
    // sessionID alone must never reactivate history or a revoked binding.
    if (typeof binding === "object" && !("reserved" in binding) && openAssignment(n)
      && assignment?.key === n.key && assignment.sessionID === n.sessionID) {
      binding = { reserved: "history" in binding ? binding.history : binding.retired }
    }
    let priority = old && typeof binding !== "object" ? current.workerExecution?.[n.id] : undefined
    // A replayed last dispatch can break a local tie without closing a V3 assignment.
    if (old && binding === undefined && next.workerExecution?.[n.id] === 0) priority ??= 0
    // Restarting a Mission preserves revocations. Dispatching the retired task again is a new binding.
    const dispatched = n.status === "running" && old?.status !== "running"
    if (typeof binding === "object" && !("reserved" in binding) && !dispatched) {
      orders.set(n.id, binding)
      const rank = next.workerExecution?.[n.id]
      if ("history" in binding && rank !== undefined) execution.set(n.id, rank)
      continue
    }
    // A new association outside an eligible task is neither an execution
    // nor unranked legacy history. Keep it inert until actual admission.
    const eligible = eligibleAssignment(next, n)
    if (!eligible && (!old || typeof binding === "object" || preassigned(current, old))) {
      orders.set(n.id, typeof binding === "object" ? binding : { reserved: binding ?? 0 })
      continue
    }
    const promoted = old && eligible && !activeAssignment(current, old)
    if (old && !promoted && typeof binding !== "object") {
      // Only a dispatch or a result from the current assignment proves work.
      // Preserve that fact even at rank zero and after a return to pending.
      const written = n.summaryStatus !== undefined && old.summary !== n.summary
      const blocked = n.status === "blocked" && (old.status !== n.status || written || report?.id === n.id)
      const result = openAssignment(old) && old.status !== "pending" && (blocked || n.status === "completed" || n.status === "failed")
      const wasRunning = old.status === "running" && n.status !== "running"
      if (dispatched || wasRunning || result) {
        docs ??= await list()
        rank ??= executionOrder(docs)
        priority = rank(current.id, n.id, n.sessionID, priority ?? binding ?? 0, dispatched) ?? priority
      }
      if (priority !== undefined) execution.set(n.id, priority)
      if (binding) orders.set(n.id, binding)
      continue
    }
    // The interrupt may itself await this report. Commit its effect now,
    // keeping only the successor binding reserved until the interrupt returns.
    const reservation = reservedSessions.get(`${projectToken}:${n.sessionID}`)
    if (promoted && reservation && n.status === "ready" && postpone(reservation, old)) {
      orders.set(n.id, typeof binding === "object" ? binding : { reserved: binding ?? 0 })
      continue
    }
    if (!promoted && reservation !== undefined) throw new MissionStoreError("conflict", "Mission session cleanup in progress")
    docs ??= await list()
    let order = 0
    for (const doc of docs) for (const node of doc.nodes) {
      if (node.kind !== "task" || node.sessionID !== n.sessionID) continue
      const previous = reportOrder(doc, node.id)
      const executed = doc.workerExecution?.[node.id]
      const last = typeof previous === "number" ? previous : "reserved" in previous ? previous.reserved : previous.retired
      order = Math.max(order, (executed ?? 0) + 1, last + 1)
      if (typeof previous !== "number" || activeAssignment(doc, node) || preassigned(doc, node)) continue
      if (doc.id !== current.id) {
        const source = retired.get(doc) ?? doc
        retired.set(doc, { ...source, workerOrder: { ...source.workerOrder, [node.id]: { retired: previous } } })
      }
    }
    // Reports already admitted for this binding must survive its own
    // progress update. A dependency released by that report binds separately.
    const assigned = report?.id === n.id ? report.order : order
    if (assigned) orders.set(n.id, assigned)
    if (n.status === "running" || report?.id === n.id) execution.set(n.id, order)
    else if (priority !== undefined) execution.set(n.id, priority)
  }
  if (next.nodes.length < current.nodes.length) retireArchivedPredecessors(current, next, orders, execution)
  if (current.workerOrder) await retainHistoryTies(current, orders, async () => docs ?? await list(), retired)
  return {
    workerOrder: orders.size ? Object.fromEntries(orders) : undefined,
    workerExecution: execution.size ? Object.fromEntries(execution) : undefined,
  }
}

export function findOwnerInDocs(
  docs: readonly MissionDocV3[],
  sessionID: string,
): SessionOwner | undefined {
  const assignment = sessionOwners(docs, sessionID)(sessionID)
  if (assignment === null) throw new MissionStoreError("conflict", "Ambiguous Mission assignment")
  return assignment
}

// Converted Missions can share a conversation across successive launches.
// Only a live claim excludes another coordinator, regardless of record order.
function requireExclusiveCoordinator(docs: readonly MissionDocV3[], mission: MissionDocV3) {
  if (mission.sessionID && docs.some(other => other.id !== mission.id && other.sessionID === mission.sessionID
    && isLiveMissionStatus(other.status))) {
    throw new MissionStoreError("conflict", "Mission coordinator already in use")
  }
}

type BuildParentNode = (
  child: MissionDocV3, existing: MissionNodeV3 | undefined, parent: MissionDocV3, updatedAt: number,
) => MissionNodeV3

export class MissionStoreV3 {
  readonly projectToken: string

  constructor(
    private readonly storage: MissionStorageAdapter,
    readonly projectID: string,
    readonly projectCanonical: string,
    private readonly now: () => number = Date.now,
    private readonly pointRetries: 0 | 1 | 2 = 0,
  ) {
    this.projectToken = projectTokenFor(projectID, projectCanonical)
  }

  /** Retry reads, never the surrounding mutation or native effect. A child
   * result can be the last event; give its parent a second point-read retry. */
  withReadRetry(pointRetries: 1 | 2 = 1) {
    return this.pointRetries >= pointRetries ? this : new MissionStoreV3(this.storage, this.projectID, this.projectCanonical, this.now, pointRetries)
  }

  private async sampleExact(key: string) {
    const [row] = (await this.storage.scan({ prefix: key, limit: 1 })).entries
    return row?.key === key ? row.value : undefined
  }

  /** After both point reads failed, a single exact-key sample can still
   * fence settlement. Never use this path to authorize a new delivery. */
  forFailedDelivery(missionID: string) {
    const target = missionDocKey(this.projectToken, missionID)
    const storage = this.storage
    return new MissionStoreV3({
      get: key => key === target ? this.sampleExact(key) : storage.get(key),
      set: (key, value) => storage.set(key, value),
      scan: options => storage.scan(options),
      remove: key => storage.remove(key),
    }, this.projectID, this.projectCanonical, this.now)
  }

  private lock<T>(task: () => Promise<T>): Promise<T> {
    return withProjectLock(`missions-v3:${this.projectToken}`, task)
  }

  private async listUnlocked(requireComplete = false, replay = false): Promise<MissionDocV3[]> {
    const prefix = missionProjectPrefix(this.projectToken)
    const docs: MissionDocV3[] = []
    let after: string | undefined
    do {
      const scan = () => this.storage.scan({ prefix, after, limit: 100 })
      const page = replay || this.pointRetries ? await scan().catch(scan) : await scan()
      for (const entry of page.entries) {
        const suffix = entry.key.slice(prefix.length)
        if (!suffix || suffix.startsWith("_") || suffix.includes("/")) continue
        const decoded = decodeMissionDocOption(entry.value)
        if (requireComplete && (decoded._tag === "None" || decoded.value.id !== suffix
          || decoded.value.projectID !== this.projectID || decoded.value.projectCanonical !== this.projectCanonical)) {
          throw new MissionStoreError("invalid", "Incomplete Mission ownership inventory")
        }
        if (decoded._tag === "Some") docs.push(decoded.value)
      }
      after = page.next
    } while (after)
    return docs.sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id))
  }

  private async getUnlocked(missionID: string, replay = false): Promise<MissionDocV3 | undefined> {
    if (!missionID || missionID.startsWith("_") || missionID.includes("/")) return undefined
    const key = missionDocKey(this.projectToken, missionID)
    const read = () => this.storage.get(key)
    const raw = this.pointRetries === 2 ? await read().catch(read).catch(read)
      : replay || this.pointRetries ? await read().catch(read) : await read()
    if (raw === undefined) return undefined
    const decoded = decodeMissionDocOption(raw)
    return decoded._tag === "Some" ? decoded.value : undefined
  }

  list(): Promise<MissionDocV3[]> { return this.lock(() => this.listUnlocked()) }
  get(missionID: string, replay = false): Promise<MissionDocV3 | undefined> { return this.lock(() => this.getUnlocked(missionID, replay)) }

  /** Validate the entire subtree against one complete project snapshot before any native effect. */
  controlTree(missionID: string, expectedRevision?: number) {
    return this.lock(async () => {
      const docs = await this.listUnlocked(true)
      const root = requireRevision(missionID, docs.find(doc => doc.id === missionID), expectedRevision)
      const tree = [root, ...this.collectDescendants(missionID, docs)]
      const owner = sessionOwners(docs)
      for (const doc of tree) {
        if (doc.sessionID && isLiveMissionStatus(doc.status) && owner(doc.sessionID)?.mission !== doc) {
          throw new MissionStoreError("conflict", "Mission coordinator already in use")
        }
      }
      return tree
    })
  }

  /** Publish the reservation before a queued task report can change the checked revision. */
  reserveControl(missionID: string, expectedRevision: number | undefined, reserve: () => void): Promise<void> {
    return this.lock(async () => {
      requireRevision(missionID, await this.getUnlocked(missionID), expectedRevision)
      reserve()
    })
  }

  async findBySessionID(sessionID: string): Promise<MissionDocV3 | undefined> {
    return (await this.findOwnerBySessionID(sessionID))?.mission
  }

  findOwnerBySessionID(sessionID: string, replay = false): Promise<{ mission: MissionDocV3; node?: MissionNodeV3 } | undefined> {
    return this.lock(async () => findOwnerInDocs(await this.listUnlocked(false, replay), sessionID))
  }

  /** Resolve the native parent in the same snapshot as the coordinator.
   * A first move can pin that identity and delete the old parent while a
   * native read is in flight. Never reconstruct the old proof afterwards. */
  eventCoordinator(
    ref: { sessionID: string } | { id: string },
    select: (owner: MissionDocV3, stored: MissionDocV3) => MissionDocV3 | undefined = owner => owner,
  ) {
    return this.lock(async () => {
      const docs = "sessionID" in ref ? await this.listUnlocked(false, true) : undefined
      const doc = "id" in ref ? await this.getUnlocked(ref.id, true) : findOwnerInDocs(docs!, ref.sessionID)?.mission
      if (!doc || ("sessionID" in ref && doc.sessionID !== ref.sessionID)) return
      if (doc.nativeParentSessionID !== undefined) return select(doc, doc)
      const parent = doc.parentID ? (docs ? docs.find(d => d.id === doc.parentID) : await this.getUnlocked(doc.parentID, true)) : undefined
      return select({ ...doc, nativeParentSessionID: parent?.sessionID ?? null }, doc)
    })
  }

  /** Track only the revocable send. Admission and moves already read its
   * ancestry under this lock, so suspension needs no further storage reads. */
  watchOpening(id: string, controller: AbortController) {
    openingPaths.set(controller, [missionDocKey(this.projectToken, id)])
    return () => openingPaths.delete(controller)
  }

  isOpening(controller: AbortController) {
    return openingPaths.has(controller)
  }

  assertCoordinator(mission: MissionDocV3, intent?: "activate" | "notify", opening?: AbortController) {
    return this.lock(async () => {
      const docs = await this.listUnlocked(true, true)
      const current = docs.find(doc => doc.id === mission.id)
      if (!current || current.sessionID !== mission.sessionID || passID(current) !== passID(mission)) {
        throw new MissionStoreError("conflict", "Mission pass changed")
      }
      // Activation can precede status publication or wake an already running pass.
      const suspendedCalendar = intent === "notify" && checkCalendarPath(docs, current)
      if (current.parentID && intent === "activate") {
        const ancestors = requireAncestors(docs, current, true)
        if (opening && openingPaths.has(opening)) {
          openingPaths.set(opening, [current, ...ancestors].map(d => missionDocKey(this.projectToken, d.id)))
        }
      }
      requireExclusiveCoordinator(docs, current)
      const inherited = current.nativeParentSessionID === undefined && current.parentID
        ? docs.find(d => d.id === current.parentID)?.sessionID : undefined
      return { current, suspendedCalendar, inherited }
    })
  }

  /** Watch only this ancestry while native verification runs outside the
   * lock. A move or suspension invalidates the sample before dispatch. */
  async verifyWakePath<T>(
    mission: MissionDocV3, verify: () => Promise<T>, mode?: "launch",
  ): Promise<T | "changed" | "blocked" | "unavailable"> {
    if (!mission.parentID) return verify()
    const path = new Set<string>()
    const admission = (watch: boolean) => this.lock(async () => {
      path.clear()
      path.add(missionDocKey(this.projectToken, mission.id))
      let id = mission.parentID
      while (id) {
        const key = missionDocKey(this.projectToken, id)
        if (path.has(key)) return "changed" as const
        path.add(key)
        const parent = await this.getUnlocked(id, true)
        if (!parent || parent.status === "stopped" || parent.pendingStopSessionIDs) return "changed" as const
        if (parent.status === "paused" || awaitingOpening(parent)) return "blocked" as const
        id = parent.parentID
      }
      if (watch) wakePaths.add(path)
    }).catch(() => "unavailable" as const)
    // A launch has no later wake event. After a move, watch the new path
    // and repeat the native read once, before issuing any command.
    try {
      const attempts = mode === "launch" ? 2 : 1
      for (let attempt = 0; attempt < attempts; attempt++) {
        const denied = await admission(true)
        if (denied) return denied
        if (!wakePaths.has(path)) continue
        const sample = await verify()
        if (wakePaths.has(path)) return sample
      }
      // Invalidation precedes commit. Distinguish suspension from rollback.
      return (await admission(false)) ?? "unavailable"
    } finally { wakePaths.delete(path) }
  }

  private retainedKey(sessionID: string) { return `${missionProjectPrefix(this.projectToken)}_retained/${stableToken(sessionID)}` }

  private async prepare(
    current: MissionDocV3, candidate: MissionDocV3, list: () => Promise<MissionDocV3[]>,
    retired: Map<MissionDocV3, MissionDocV3>, change: WorkerChange = {},
  ) {
    // Native cleanup releases the project lock. Keep the parent editable,
    // but never accept a new edge to a link reserved for deletion.
    if (removingMissions.size) for (const link of candidate.nodes) {
      if (link.kind !== "mission" || !removingMissions.has(missionDocKey(this.projectToken, link.childMissionID))) continue
      for (const node of candidate.nodes) {
        if (!node.blockedBy.includes(link.key)) continue
        if (!current.nodes.some(old => old.id === node.id && old.blockedBy.includes(link.key))) {
          throw new MissionStoreError("conflict", `Mission ${link.childMissionID} is being deleted`)
        }
        checkChildDependency(link, node)
      }
    }
    const run = activeRun(candidate)
    // For a stored pass without a marker, capture the policy before this edit.
    let calendarPass: boolean | undefined
    if (!candidate.autonomy && run?.status === "running" && !run.shell && run.trigger !== "schedule") {
      calendarPass = activeRun(current)?.id === run.id
        ? current.calendarPass ?? current.schedules.some(s => s.enabled)
        : candidate.schedules.some(s => s.enabled)
    }
    const next = { ...candidate, calendarPass, nodes: recomputeNodeReadiness(candidate.nodes) }
    if (candidate.nodes !== current.nodes && candidate.reports.some(r => r.nodeKey && r.late === undefined)) {
      const edited = new Map(current.nodes.filter(n => n.status === "cancelled").map(n => [n.key, n]))
      for (const n of candidate.nodes) {
        if (edited.get(n.key)?.updatedAt === n.updatedAt) edited.delete(n.key)
      }
      if (edited.size) next.reports = candidate.reports.map(r => {
        const node = r.nodeKey && edited.get(r.nodeKey)
        return node ? withReportTiming(r, node) : r
      })
    }
    const bindings = await workerBindings(this.projectToken, current, next, list, retired, (reservation, old) => {
      // Independent edits carry a deferred binding forward. Only a committed
      // effect may initiate a new deferral.
      if (!change.replay && !deferredAssignment(current, old)) return false
      const { id } = current
      const key = missionDocKey(this.projectToken, id)
      if (reservation.owner === key) return false
      reservation.promotions.set(key, () => this.lock(() => this.promoteUnlocked(id)))
      return true
    }, change)
    return this.normalizeAndValidate({ ...next, ...bindings })
  }

  /** Re-evaluate only still-eligible bindings. Public task state and its
   * revision were already committed with the report. */
  private async promoteUnlocked(id: string) {
    const deleting = removingMissions.get(missionDocKey(this.projectToken, id))
    if (deleting) { deleting.add(id); return }
    const current = await this.getUnlocked(id, true)
    if (!current || !hasDeferredAssignments(current)) return
    const retired = new Map<MissionDocV3, MissionDocV3>()
    const next = await this.prepare(current, current, () => this.listUnlocked(true, true), retired, { replay: true })
    if (!isDeepStrictEqual(current, next)) await this.commit(retired, [{ before: current, after: next }], "retry")
  }

  /** Restore handoffs in the startup scan, before an unrelated native goal
   * can delay reconciliation. Earlier promotions may have retired other tasks. */
  startupInventory(only?: readonly string[]) {
    return this.lock(async () => {
      const docs = only ? [] : await this.listUnlocked()
      const pending = only ?? docs.filter(hasDeferredAssignments).map(doc => doc.id)
      for (const id of pending) {
        // Isolate failures just as for per-Mission goal reconciliation.
        await this.promoteUnlocked(id).catch(() => undefined)
      }
      return { ids: only ?? docs.map(doc => doc.id), waiting: docs.filter(doc => doc.goal?.childWait || doc.autonomy?.phase === "children"), docs }
    })
  }

  repairTerminal(missionID: string, expectedRevision: number, repairLink: boolean) {
    return this.lock(() => repairTerminalDocs(missionID, expectedRevision, repairLink, {
      get: id => this.getUnlocked(id, true),
      prepare: (cur, next, retired) => this.prepare(cur, next, () => this.listUnlocked(true, true), retired, { replay: true }),
      commit: (retired, changes) => this.commit(retired, changes, "retry"),
      now: this.now,
    }))
  }

  private commit(retired: Map<MissionDocV3, MissionDocV3>, changes: MissionWrite[], policy?: "confirm" | "retry") {
    const writes: MissionWrite[] = []
    for (const [before, after] of retired) {
      writes.push({ before, after })
      // The former owner may itself be moved or have its tree links edited.
      const edit = changes.find(change => change.after.id === before.id)
      if (!edit) continue
      const workerOrder = { ...edit.after.workerOrder }
      for (const [id, order] of Object.entries(after.workerOrder ?? {})) {
        if (typeof order === "object" && order !== before.workerOrder?.[id] && typeof reportOrder(before, id) === "number") workerOrder[id] = order
      }
      edit.before = after
      edit.after = { ...edit.after, workerOrder }
    }
    for (const { before, after } of changes) {
      if (before && (before.parentID !== after.parentID || (!awaitingOpening(before) && awaitingOpening(after)) || (before.status !== after.status
        && (after.status === "paused" || after.status === "stopped")))) invalidateWakePaths(this.projectToken, after.id)
    }
    const batch = [...writes, ...changes]
    const commit = commitMissionWrites(this.storage, this.projectToken, batch, policy ?? (retired.size ? "confirm" : undefined))
    // The opening gate may already have been lifted despite losing the
    // write reply and both verification reads. Confirm only the entire
    // proposed revision under the project lock, before publishing its wakes.
    const [change] = batch
    if (!policy || batch.length !== 1 || !change?.before || awaitingOpening(change.after)) return commit
    const opening = awaitingOpening(change.before)
    if (!opening || (policy === "confirm" && change.after.reportedRunID !== opening.runID)) return commit
    return commit.catch(async error => {
      const stored = await this.sampleExact(missionDocKey(this.projectToken, change.after.id)).catch(() => undefined)
      if (!isDeepStrictEqual(stored, change.after)) throw error
    })
  }

  create(input: MissionDocV3): Promise<MissionDocV3> {
    return this.lock(async () => {
      if (await this.getUnlocked(input.id)) {
        throw new MissionStoreError("already-exists", `Mission ${input.id} already exists`)
      }
      const docs = await this.listUnlocked(!!input.sessionID || input.nodes.some(n => n.kind === "task" && !!n.sessionID))
      if (input.sessionID) {
        if (input.adoptedMarkerID && (docs.some(doc => doc.id === input.adoptedMarkerID)
          || await this.storage.get(this.retainedKey(input.sessionID)) !== input.adoptedMarkerID)) {
          throw new MissionStoreError("conflict", "Mission coordinator marker does not match a retained session")
        }
        const existingOwner = findOwnerInDocs(docs, input.sessionID)
        if (existingOwner) {
          throw new MissionStoreError(
            "conflict",
            existingOwner.node
              ? `Session ${input.sessionID} is already owned by ${existingOwner.node.kind} ${existingOwner.node.key} in mission ${existingOwner.mission.id}`
              : `Session ${input.sessionID} is already owned by mission ${existingOwner.mission.id}`,
          )
        }
      }
      let rootID = input.id
      if (input.parentID !== null) {
        rootID = requireAncestors(docs, input)[0]!.rootID
      }
      if (hasBlockedByCycle(input.nodes)) {
        throw new MissionStoreError("cycle", `Task dependency graph contains a cycle in ${input.id}`)
      }
      // Completed tasks supplied in a whole document are existing history.
      const history = input.nodes.filter(n => !openAssignment(n))
      const retired = new Map<MissionDocV3, MissionDocV3>()
      const normalized = await this.prepare({ ...input, nodes: history }, {
        ...input, projectID: this.projectID, projectCanonical: this.projectCanonical, rootID, revision: 1,
      }, async () => docs, retired)
      await this.commit(retired, [{ after: normalized }])
      return normalized
    })
  }

  async update(
    missionID: string,
    expectedRevision: number | undefined,
    mutate: (current: MissionDocV3) => MissionDocV3,
    policy?: "confirm" | "retry",
    worker?: ReportWorker,
  ): Promise<MissionDocV3> {
    return (await this.updateLocked(missionID, expectedRevision, mutate, { policy, worker })).doc
  }

  async updateTask(
    missionID: string, expectedRevision: number, assignment: TaskAssignment, mutate: (current: MissionDocV3) => MissionDocV3,
  ) {
    return (await this.updateLocked(missionID, expectedRevision, mutate, { assignment })).doc
  }

  updateForStart(
    missionID: string, expectedRevision: number, mutate: (current: MissionDocV3) => MissionDocV3,
  ) {
    return this.updateLocked(missionID, expectedRevision, mutate)
  }

  async confirmOpening(
    id: string, confirm: (current: MissionDocV3) => MissionDocV3, interrupted: (current: MissionDocV3) => boolean,
  ) {
    return (await this.updateLocked(id, undefined, confirm, { policy: "retry", interrupted })).doc
  }

  async updateForTick(
    id: string, admit: (doc: MissionDocV3) => MissionDocV3, suspended: (doc: MissionDocV3) => MissionDocV3,
  ) {
    return (await this.updateLocked(id, undefined, admit, { suspended })).doc
  }

  updateWithReparent(
    missionID: string,
    expectedRevision: number | undefined,
    mutate: (current: MissionDocV3) => MissionDocV3,
    buildParentNode: BuildParentNode,
    resuming?: (id: string) => boolean,
    validateOnly = false,
    settleCalendar?: (doc: MissionDocV3) => MissionDocV3,
  ) {
    return this.updateLocked(missionID, expectedRevision, mutate, { reparent: { buildParentNode, resuming, validateOnly }, settleCalendar })
  }

  private updateLocked(
    missionID: string,
    expectedRevision: number | undefined,
    mutate: (current: MissionDocV3) => MissionDocV3,
    { reparent, policy, worker, suspended, settleCalendar, assignment, interrupted }: {
      reparent?: { buildParentNode: BuildParentNode; resuming?: (id: string) => boolean; validateOnly: boolean }
      settleCalendar?: (doc: MissionDocV3) => MissionDocV3
      assignment?: TaskAssignment
      policy?: "confirm" | "retry"
      worker?: ReportWorker
      suspended?: (doc: MissionDocV3) => MissionDocV3
      interrupted?: (current: MissionDocV3) => boolean
    } = {},
  ): Promise<{ doc: MissionDocV3; changedDocs: MissionDocV3[]; waiting: MissionDocV3[] }> {
    return this.lock(async () => {
      const current = requireRevision(missionID, await this.getUnlocked(missionID, policy === "retry"), expectedRevision)
      const reportDocs = worker && await this.listUnlocked(true, policy === "retry")
      if (worker && reportDocs) {
        const owner = sessionOwners(reportDocs, worker.sessionID)(worker.sessionID)
        // The coordinator names the task. Only the worker must follow the
        // implicit route among assignments within the same Mission.
        if (owner?.mission.id !== missionID || !owner.node || (!worker.byCoordinator && owner.node.id !== worker.id)
          || reportOrder(owner.mission, worker.id) !== worker.order) {
          if (policy === "retry") return { doc: current, changedDocs: [], waiting: [] }
          throw new MissionStoreError("conflict", "Mission task changed during reporting")
        }
      }
      let candidate = mutate(current)
      const state = candidate.autonomy
      if (state && candidate.status === "stopped" && current.status !== "stopped") {
        candidate = { ...candidate, autonomy: { ...state, phase: "finished" } }
      } else if (state && candidate.status === "paused" && current.status === "running" &&
        (state.phase === "working" || state.phase === "children" || state.phase === "quota")) {
        candidate = { ...candidate, autonomy: { ...state, phase: "interrupted" } }
      }
      // Keep the execution fence and positive receipt on every pause path; skip no-op updates.
      if (candidate.status === "paused" && candidate.autonomy && candidate.pendingInstruction
        && isDeepStrictEqual(candidate.pendingInstruction, current.pendingInstruction)) {
        const { messageID } = candidate.pendingInstruction
        const dispatch = openingDispatches.get(messageID)
        const at = dispatch?.created ?? dispatch?.at
        if (at !== undefined && candidate.autonomy.openingSince !== at) candidate = { ...candidate, autonomy: { ...candidate.autonomy, openingSince: at } }
        if (dispatch?.confirmed && candidate.acknowledgedOpeningID !== messageID) candidate = { ...candidate, acknowledgedOpeningID: messageID }
      }
      if (!reparent && !settleCalendar && !worker && !assignment && candidate === current) return { doc: current, changedDocs: [], waiting: [] }
      if (candidate.id !== current.id) throw new MissionStoreError("invalid", "Cannot change mission id")
      let rootID = current.rootID
      let docsSnapshot: MissionDocV3[] | undefined
      let oldParent: MissionDocV3 | undefined
      let ancestors: MissionDocV3[] = []
      const parentChanged = candidate.parentID !== current.parentID
      const replacingCoordinator = current.sessionID !== undefined && current.sessionID !== candidate.sessionID
      const admission = isLiveMissionStatus(candidate.status) && (!isLiveMissionStatus(current.status)
        || candidate.sessionID !== current.sessionID || (candidate.status === "running" && current.status !== "running"))
      const settling = current.status === "running" && ["completed", "failed", "idle"].includes(candidate.status)
      // Check under the same project lock as the write, including scheduled
      // launches and closures arriving from another plugin instance.
      let ownershipDocs = reportDocs
      const launching = candidate.parentID && !parentChanged && canRun(candidate)
        && current.status !== "running" && current.status !== candidate.status
      if (((admission || settling) && candidate.sessionID) || launching) {
        ownershipDocs ??= await this.listUnlocked(true, true)
        if (launching) {
          if (suspended && current.status === "idle" && candidate.status === "running") {
            if (checkCalendarPath(ownershipDocs, candidate)) candidate = suspended(current)
          } else requireAncestors(ownershipDocs, candidate)
        }
        requireExclusiveCoordinator(ownershipDocs, candidate)
      }
      if (parentChanged || replacingCoordinator) docsSnapshot = ownershipDocs ?? await this.listUnlocked(true)
      const released = parentChanged || ((current.status === "paused" || current.status === "stopped")
        && (candidate.runs.length > current.runs.length || (reparent && candidate.status !== "paused" && candidate.status !== "stopped")))
      const snapshot = docsSnapshot ?? ownershipDocs ?? (released ? await this.listUnlocked(true) : undefined)
      const branch = released && snapshot ? this.collectDescendants(candidate.id, snapshot) : []
      if (parentChanged && docsSnapshot) {
        if (current.parentID !== null) {
          oldParent = docsSnapshot.find(doc => doc.id === current.parentID)
        }
        if (candidate.parentID === null) {
          rootID = candidate.id
        } else {
          // A reserved descendant can be waking natively while still stored as paused.
          const active = canRun(candidate) || branch.some(d => canRun(d) || (d.status === "paused" && reparent?.resuming?.(d.id)))
          ancestors = requireAncestors(docsSnapshot, candidate, active)
          rootID = ancestors[0]!.rootID
        }
      }
      if (hasBlockedByCycle(candidate.nodes)) {
        throw new MissionStoreError("cycle", `Task dependency graph contains a cycle in ${candidate.id}`)
      }
      // Check admission as an active move before a missed launch can make
      // the child terminal. Settle the receipt in the same write as its link.
      if (settleCalendar) candidate = settleCalendar(candidate)
      const updatedAt = Math.max(this.now(), current.updatedAt)
      // Launches append receipts; settlement edits them in place. Count before trimming the history.
      const added = candidate.runs.slice(current.runs.length).filter(run => run.status !== "skipped").length
      const retired = new Map<MissionDocV3, MissionDocV3>()
      const list = async () => docsSnapshot ?? ownershipDocs ?? this.listUnlocked(true, policy === "retry")
      const next = await this.prepare(current, {
        ...candidate, projectID: this.projectID, projectCanonical: this.projectCanonical, rootID,
        nativeParentSessionID: candidate.sessionID !== current.sessionID ? undefined
          : parentChanged && current.nativeParentSessionID === undefined ? oldParent?.sessionID ?? null : current.nativeParentSessionID,
        adoptedMarkerID: candidate.sessionID === current.sessionID ? current.adoptedMarkerID : undefined,
        launches: current.launches === undefined ? undefined : Math.min(Number.MAX_SAFE_INTEGER, current.launches + added),
        revision: current.revision + 1, updatedAt,
      }, list, retired, { worker, assignment, replay: policy === "retry" })
      const changes: MissionWrite[] = []
      const updateParent = async (parent: MissionDocV3, nodes: readonly MissionNodeV3[]) => {
        const after = await this.prepare(parent, {
          ...parent, nodes, revision: parent.revision + 1, updatedAt: Math.max(updatedAt, parent.updatedAt),
        }, list, retired)
        changes.push({ before: parent, after })
      }
      const linkChanged = next.title !== current.title || next.objective !== current.objective
        || next.status !== current.status || next.sessionID !== current.sessionID
      // Before a pass exists, the link follows the current assignment. A
      // provisional failure or cancellation is not a result to carry forward.
      const firstLaunch = beforeFirstPass(next)
      // A calendar may already have been removed or expired. Preserve its
      // terminal status and take text only from a matching admission.
      const last = reparent && !firstLaunch && !activeRun(next) ? lastAdmittedRun(next) : undefined
      const outcome = next.status === "idle" || next.status === "paused" ? last?.status : next.status
      const result = last && (outcome === "completed" || outcome === "failed")
        ? { status: outcome, summary: next.autoReport && last.status === outcome ? last.summary : undefined } : undefined
      const calendarChanged = reparent && next.parentID && firstLaunch
        && (next.status !== current.status || !isDeepStrictEqual(current.schedules, next.schedules))
      if (!parentChanged && reparent && next.parentID && (linkChanged || calendarChanged)) {
        const parent = await this.getUnlocked(next.parentID)
        const existing = parent?.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
        if (parent && existing) {
          const node = reparent.buildParentNode(next, existing, parent, updatedAt)
          const status = calendarChanged || (next.status !== current.status && openAssignment(existing)) ? node.status : existing.status
          if (linkChanged || (status !== existing.status && !(existing.status === "pending" && status === "ready"))) {
            await updateParent(parent, parent.nodes.map(n => n !== existing ? n : {
              ...n, title: node.title, brief: node.brief, updatedAt, sessionID: next.sessionID, status,
              ...(next.status === "completed" || next.status === "failed" ? result : undefined),
            }))
          }
        }
      }
      if (parentChanged && reparent) {
        const previous = oldParent?.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
        if (oldParent && previous) await updateParent(oldParent, unlinkChild(oldParent, next.id, updatedAt, result?.status))
        const newParent = ancestors[0]
        if (newParent) {
          const existing = newParent.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
          const node = reparent.buildParentNode(next, existing, newParent, updatedAt)
          const nextNode: MissionNodeV3 = result ? { ...node, ...result }
            : !firstLaunch && (next.status === "idle" || next.status === "paused") && (previous?.status === "completed" || previous?.status === "failed")
              ? { ...node, status: previous.status } : node
          const nextNodes = existing
            ? newParent.nodes.map(n => (n.kind === "mission" && n.childMissionID === next.id ? nextNode : n))
            : [...newParent.nodes, nextNode]
          if (hasBlockedByCycle(nextNodes)) {
            throw new MissionStoreError("cycle", `Task dependency graph contains a cycle in ${newParent.id}`)
          }
          await updateParent(newParent, nextNodes)
        }
      }
      if (docsSnapshot && (rootID !== current.rootID || replacingCoordinator)) {
        const moved = rootID !== current.rootID
        const descendants = moved ? branch : docsSnapshot
        for (const desc of descendants) {
          // Pin the original parent for native verification before publishing its replacement.
          const pin = replacingCoordinator && desc.parentID === current.id && desc.sessionID && desc.nativeParentSessionID === undefined
          const child = pin ? { ...desc, nativeParentSessionID: current.sessionID } : desc
          if (moved && desc.rootID !== rootID) {
            changes.push({ before: desc, after: this.normalizeAndValidate({
              ...child, rootID, revision: desc.revision + 1, updatedAt: Math.max(updatedAt, desc.updatedAt),
            }) })
          } else if (pin) changes.push({ before: desc, after: child })
        }
      }
      // Calendar edits validate the whole tree before touching native rules.
      // Recompute the same plan under the project lock when publishing.
      if (reparent?.validateOnly) return { doc: next, changedDocs: [], waiting: [] }
      const primary = { before: current, after: next }
      // A rolled-back restoration revokes its own send. A newly pending
      // opening revokes descendants already admitted on the same path.
      const suspending = current.status !== "paused" && next.status === "paused"
        && (current.status === "idle" || next.calendarSuspended || awaitingOpening(current))
      const holdingChildren = allowsChildAdmission(current) && awaitingOpening(next)
      const key = openingPaths.size && (suspending || holdingChildren || parentChanged) ? missionDocKey(this.projectToken, next.id) : undefined
      // An idle child's calendar can release its parent without changing
      // status. Confirm the primary write before returning either wake.
      const childCalendar = current.parentID && current.status === "idle" && !isDeepStrictEqual(current.schedules, next.schedules)
      const confirm = (reparent && (released || childCalendar)) || (key && suspending && !changes.length && !retired.size
        && [...openingPaths.values()].some(path => path.includes(key)))
      await this.commit(retired, [...changes, primary], policy ?? (confirm ? "confirm" : undefined))
      // An interrupt can reserve the session while set is in flight. Keep
      // the child gate closed under the same lock, without losing delivery.
      if (interrupted && current.autonomy && current.pendingInstruction && !next.pendingInstruction && interrupted(current)) {
        const held = this.normalizeAndValidate({
          ...next, revision: next.revision + 1, updatedAt: Math.max(next.updatedAt, this.now()),
          pendingInstruction: current.pendingInstruction, acknowledgedOpeningID: current.pendingInstruction.messageID,
          autonomy: { ...current.autonomy, ...(next.autonomy?.openingSince !== undefined ? { openingSince: next.autonomy.openingSince } : {}) },
        })
        await this.commit(new Map(), [{ before: next, after: held }], "retry")
        return { doc: held, changedDocs: [held], waiting: [] }
      }
      if (key) {
        for (const [controller, path] of openingPaths) {
          const index = path.indexOf(key)
          if (index < 0) continue
          if (parentChanged) path.splice(index + 1, path.length, ...ancestors.map(d => missionDocKey(this.projectToken, d.id)))
          if (suspending || (holdingChildren && index > 0)) controller.abort("pause")
        }
      }
      // Even an initial attachment invalidates a descendant's in-flight path.
      const waiting = released ? releasedWork([next, ...branch]) : []
      return { doc: primary.after, changedDocs: changes.map(change => change.after), waiting }
    })
  }

  private collectDescendants(missionID: string, docs: readonly MissionDocV3[]): MissionDocV3[] {
    const byParent = new Map<string, MissionDocV3[]>()
    for (const doc of docs) {
      if (doc.parentID !== null) {
        const list = byParent.get(doc.parentID) ?? []
        list.push(doc)
        byParent.set(doc.parentID, list)
      }
    }
    const result: MissionDocV3[] = []
    const visited = new Set<string>([missionID])
    const queue = [...(byParent.get(missionID) ?? [])]
    while (queue.length > 0) {
      const next = queue.shift()!
      if (visited.has(next.id)) continue
      visited.add(next.id)
      result.push(next)
      for (const child of byParent.get(next.id) ?? []) {
        if (!visited.has(child.id)) queue.push(child)
      }
    }
    return result
  }

  async remove(missionID: string): Promise<boolean> { return !!await this.take(missionID) }

  /** Drain earlier writes, then refuse all new writes to the subtree while native removal can re-enter. */
  async withDeletionFence<T>(ids: readonly string[], expectedRevision: number | undefined, remove: () => Promise<T>): Promise<T> {
    const keys = ids.map(id => missionDocKey(this.projectToken, id))
    const deferred = new Set<string>()
    await this.lock(async () => {
      const root = ids[0]!
      const target = requireRevision(root, await this.getUnlocked(root), expectedRevision)
      // Re-read the surviving parent after draining the subtree, before any
      // registration, session or document can be removed.
      if (target.parentID) {
        const parent = await this.getUnlocked(target.parentID, true)
        if (parent) unlinkChild(parent, root, parent.updatedAt)
      }
      for (const key of keys) removingMissions.set(key, deferred)
    })
    try {
      return await remove()
    } finally {
      for (const key of keys) removingMissions.delete(key)
      // Partial deletion can leave a successor alive. Re-read only the
      // affected documents, preserving the original removal result.
      for (const id of deferred) await this.lock(() => this.promoteUnlocked(id)).catch(() => undefined)
    }
  }

  take(missionID: string, retainCoordinator = false): Promise<MissionDocV3 | undefined> {
    return this.lock(async () => {
      const current = await this.getUnlocked(missionID)
      if (!current) return
      const ties = new Map<MissionDocV3, MissionDocV3>()
      await retainHistoryTies(current, new Map(), () => this.listUnlocked(true), ties)
      if (ties.size) await this.commit(ties, [], "confirm")
      // Record the exact session/marker pair before deletion. A surviving
      // document still prevents adoption if deletion fails.
      if (retainCoordinator && current.sessionID) {
        await this.storage.set(this.retainedKey(current.sessionID), current.adoptedMarkerID ?? current.id)
      }
      invalidateWakePaths(this.projectToken, missionID)
      const key = missionDocKey(this.projectToken, missionID)
      try {
        await this.storage.remove(key)
      } catch (error) {
        // A lost acknowledgement permits unlinking only on confirmed absence.
        const saved = await this.storage.get(key).catch(() => this.storage.get(key))
        if (saved !== undefined) throw error
      }
      return current
    })
  }

  /** Reserve only unclaimed conversations. Native removal can re-enter the plugin, so release the store lock first. */
  async cleanupUnclaimedSessions(ids: Iterable<string>, remove: (id: string) => Promise<void>): Promise<void> {
    const reserved = await this.lock(async () => {
      const free = new Set(ids)
      for (const doc of await this.listUnlocked(true)) {
        if (doc.sessionID) free.delete(doc.sessionID)
        for (const node of doc.nodes) if (node.sessionID) free.delete(node.sessionID)
        for (const report of doc.reports) free.delete(report.sessionID)
      }
      for (const id of free) {
        const key = `${this.projectToken}:${id}`
        if (reservedSessions.has(key)) free.delete(id)
        else reservedSessions.set(key, null)
      }
      return free
    })
    try {
      for (const id of reserved) await remove(id)
    } finally {
      for (const id of reserved) reservedSessions.delete(`${this.projectToken}:${id}`)
    }
  }

  /** One complete ownership snapshot for the tree. A retained interruption is
   * an intent, not authority to interrupt a conversation reassigned since then. */
  async withControlSessions<T>(
    tree: readonly MissionDocV3[],
    visit: (owns: (mission: MissionDocV3, sessionID: string) => boolean, current: MissionDocV3[]) => Promise<T>,
    task?: MissionNodeV3,
  ): Promise<T> {
    const promotions = new Map<string, () => Promise<void>>()
    const { reserved, snapshot } = await this.lock(async () => {
      const docs = await this.listUnlocked(true)
      const byID = new Map(docs.map(doc => [doc.id, doc]))
      const ownerFor = sessionOwners(docs)
      const owned = new Map<string, string>()
      const snapshot: MissionDocV3[] = []
      for (const mission of tree) {
        const current = requireRevision(mission.id, byID.get(mission.id))
        if (current.sessionID !== mission.sessionID || passID(current) !== passID(mission)
          || current.status !== mission.status) throw new MissionStoreError("conflict", "Mission pass changed")
        snapshot.push(current)
        if (!task && current.sessionID && ownerFor(current.sessionID)?.mission === current) owned.set(current.sessionID, current.id)
        for (const node of current.nodes) {
          if (node.kind !== "task" || !node.sessionID || node.sessionID === current.sessionID) continue
          if (typeof current.workerOrder?.[node.id] === "object") continue
          if (ownerFor(node.sessionID)?.node !== node) continue
          if (task) {
            if (node.id === task.id && node.sessionID === task.sessionID && node.status === task.status
              && current.workerOrder?.[node.id] === mission.workerOrder?.[node.id]) owned.set(node.sessionID, current.id)
            continue
          }
          const pending = current.pendingStopSessionIDs?.includes(node.sessionID)
          if (pending ? node.status === "cancelled" : node.status === "running") owned.set(node.sessionID, current.id)
        }
      }
      for (const doc of docs) {
        for (const n of doc.nodes) {
          if (!n.sessionID) continue
          const owner = owned.get(n.sessionID)
          if (!owner) continue
          if (n.kind === "task" && !activeAssignment(doc, n)) continue
          if (n.kind === "mission" && !openAssignment(n) && byID.get(n.childMissionID)?.sessionID === n.sessionID) continue
          if (n.kind === "mission" ? n.childMissionID !== owner : owner !== doc.id) {
            owned.delete(n.sessionID)
          }
        }
      }
      for (const [sid, owner] of owned) {
        const key = `${this.projectToken}:${sid}`
        if (reservedSessions.has(key)) owned.delete(sid)
        else reservedSessions.set(key, { owner: missionDocKey(this.projectToken, owner), promotions })
      }
      return { reserved: owned, snapshot }
    })
    try { return await visit((doc, sid) => reserved.get(sid) === doc.id, snapshot) }
    finally {
      for (const sid of reserved.keys()) reservedSessions.delete(`${this.projectToken}:${sid}`)
      // A successor's storage failure cannot undo a native interruption.
      if (promotions.size) await Promise.allSettled(Array.from(promotions.values(), promote => promote()))
    }
  }

  async descendantsOf(missionID: string, prefetched?: readonly MissionDocV3[]): Promise<MissionDocV3[]> {
    const docs = prefetched ?? (await this.list())
    return this.collectDescendants(missionID, docs)
  }

  async treeOf(missionID: string): Promise<{ root: MissionDocV3; docs: MissionDocV3[]; rollup: MissionTreeRollup } | undefined> {
    const all = await this.list()
    const target = all.find(doc => doc.id === missionID)
    if (!target) return undefined
    const docs = [target, ...(await this.descendantsOf(target.id, all))]
    return { root: target, docs, rollup: computeRollup(target.id, docs) }
  }

  private normalizeAndValidate(candidate: MissionDocV3): MissionDocV3 {
    if (removingMissions.has(missionDocKey(this.projectToken, candidate.id))) {
      throw new MissionStoreError("conflict", `Mission ${candidate.id} is being deleted`)
    }
    const reserved = (id: string, owner = candidate.id, historical = false) => {
      const reservation = reservedSessions.get(`${this.projectToken}:${id}`)
      return reservation === null || (!historical && reservation !== undefined && reservation.owner !== missionDocKey(this.projectToken, owner))
    }
    if (reservedSessions.size && ((candidate.sessionID && reserved(candidate.sessionID, candidate.id, isTerminalMissionStatus(candidate.status)))
      || candidate.nodes.some(n => n.sessionID && reserved(n.sessionID,
        n.kind === "mission" ? n.childMissionID : candidate.id, n.kind === "task" ? !activeAssignment(candidate, n) : !openAssignment(n))))) {
      throw new MissionStoreError("conflict", "Mission session cleanup in progress")
    }
    const instruction = candidate.pendingInstruction
    const run = activeRun(candidate)
    const pendingInstruction = instruction && !candidate.pendingStopSessionIDs && run && !run.shell
      && instruction.runID === run.id && instruction.sessionID === candidate.sessionID ? instruction : undefined
    const cleaned = stripUndefined({
      ...candidate,
      pendingInstruction,
      acknowledgedOpeningID: candidate.acknowledgedOpeningID === pendingInstruction?.messageID ? candidate.acknowledgedOpeningID : undefined,
      gracefulPause: candidate.status === "paused" ? candidate.gracefulPause : undefined,
      calendarSuspended: candidate.status === "paused" && !candidate.pendingStopSessionIDs ? candidate.calendarSuspended : undefined,
      launches: candidate.launches ?? candidate.runs.filter(run => run.status !== "skipped").length,
      uncountedPassTasks: run ? undefined : candidate.uncountedPassTasks,
      runs: candidate.runs.slice(-MISSION_MAX_RUNS),
      reports: candidate.reports.slice(-MISSION_MAX_REPORTS),
    })
    try {
      const decoded = decodeMissionDoc(cleaned)
      validateMissionDocInvariants(decoded)
      return pruneDeferredTicks(decoded)
    } catch (error) {
      throw new MissionStoreError("invalid", error instanceof Error ? error.message : String(error))
    }
  }
}
