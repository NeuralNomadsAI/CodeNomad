import { randomUUID } from "node:crypto"
import { hubSlot } from "./runtime-hub"
import {
  MISSION_MAX_REPORTS, MISSION_MAX_RUNS, activeRun, decodeMissionDoc, isLiveMissionStatus,
  isTerminalMissionStatus, missionDocKey, missionEpochKey, passID, pruneDeferredTicks, stripUndefined,
  validateMissionDocInvariants, type MissionDocV3, type MissionNodeV3,
} from "./schema"
import {
  MissionStoreError, checkChildDependency, openAssignment, recomputeNodeReadiness,
  requireRevision, withReportTiming, type MissionStorageAdapter,
} from "./store-graph"

// Independently loaded plugin copies write the same project KV documents.
export type OpeningDispatch = {
  at?: number; monotonicAt?: number; created?: number; idle?: boolean; refused?: boolean; confirmed?: boolean
  background?: { busyAt: number; at?: number }; inherited?: string | null
}

// A reserved worker can still report to its owner. Deletion reserves without an owner.
export type SessionReservation = { owner: string; promotions: Map<string, () => Promise<void>> }

export type Assignment = { mission: MissionDocV3; node: MissionNodeV3; order: number; rank: number }
export type WorkerOrder = NonNullable<MissionDocV3["workerOrder"]>[string]
export type TaskAssignment = { readonly key: string; readonly sessionID?: string }
export type ReportWorker = { id: string; sessionID: string; order: number; byCoordinator: boolean }
export type WorkerChange = { worker?: ReportWorker; assignment?: TaskAssignment; replay?: boolean }
export type SessionOwner = { mission: MissionDocV3; node?: MissionNodeV3; order?: number }
export interface MissionReadSnapshot {
  readonly epoch: string
  readonly docs: readonly MissionDocV3[]
  readonly byId: ReadonlyMap<string, MissionDocV3>
  readonly ownerOf: (sessionID: string) => SessionOwner | null | undefined
}
export type BuildParentNode = (
  child: MissionDocV3, existing: MissionNodeV3 | undefined, parent: MissionDocV3, updatedAt: number,
) => MissionNodeV3

export const projectLocks = hubSlot("store.projectLocks", () => new Map<string, Promise<void>>())
export const wakePaths = hubSlot("store.wakePaths", () => new Set<Set<string>>())
export const openingPaths = hubSlot("store.openingPaths", () => new Map<AbortController, string[]>())
export const openingDispatches = hubSlot("store.openingDispatches", () => new Map<string, OpeningDispatch>())
export const readSnapshots = new Map<string, MissionReadSnapshot>()

export async function bumpReadEpoch(storage: MissionStorageAdapter, projectToken: string): Promise<void> {
  readSnapshots.delete(projectToken)
  const epochKey = missionEpochKey(projectToken)
  try {
    await storage.set(epochKey, randomUUID())
  } catch {
    await storage.remove(epochKey).catch(() => undefined)
  }
}

export const { reservedSessions, removingMissions } = hubSlot("store.reservations", () => ({
  reservedSessions: new Map<string, SessionReservation | null>(),
  removingMissions: new Map<string, Set<string>>(),
}))

export function invalidateWakePaths(project: string, id: string) {
  if (!wakePaths.size) return
  const key = missionDocKey(project, id)
  for (const path of wakePaths) if (path.has(key)) wakePaths.delete(path)
}

export async function withProjectLock<T>(lockKey: string, task: () => Promise<T>): Promise<T> {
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

export function eligibleAssignment(doc: MissionDocV3, node: MissionNodeV3) {
  if (node.status === "pending" || doc.pendingStopSessionIDs || doc.status === "stopped") return false
  // A settled pass can still have executing workers, but cannot claim future work.
  return isTerminalMissionStatus(doc.status) ? node.status === "running" : openAssignment(node)
}

export function activeAssignment(doc: MissionDocV3, node: MissionNodeV3) {
  return typeof doc.workerOrder?.[node.id] !== "object" && eligibleAssignment(doc, node)
}

export function reportOrder(doc: MissionDocV3, id: string) {
  const binding = doc.workerOrder?.[id] ?? 0
  return typeof binding === "object" && "history" in binding ? binding.history : binding
}

export function deferredAssignment(doc: MissionDocV3, node: MissionNodeV3) {
  const order = doc.workerOrder?.[node.id]
  return typeof order === "object" && "reserved" in order && eligibleAssignment(doc, node)
}

export function hasDeferredAssignments(doc: MissionDocV3) {
  return doc.workerOrder && doc.nodes.some(node => deferredAssignment(doc, node))
}

export function preassigned(doc: MissionDocV3, node: MissionNodeV3) {
  return node.status === "pending" && doc.workerExecution?.[node.id] === undefined
}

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
export function sessionOwners(docs: readonly MissionDocV3[], only?: string) {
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
export async function retainHistoryTies(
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

export function snapshotOwner(
  snapshot: MissionReadSnapshot,
  sessionID: string,
): SessionOwner | undefined {
  const assignment = snapshot.ownerOf(sessionID)
  if (assignment === null) throw new MissionStoreError("conflict", "Ambiguous Mission assignment")
  return assignment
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
export function requireExclusiveCoordinator(docs: readonly MissionDocV3[], mission: MissionDocV3) {
  if (mission.sessionID && docs.some(other => other.id !== mission.id && other.sessionID === mission.sessionID
    && isLiveMissionStatus(other.status))) {
    throw new MissionStoreError("conflict", "Mission coordinator already in use")
  }
}

export function normalizeAndValidateDoc(projectToken: string, candidate: MissionDocV3): MissionDocV3 {
  if (removingMissions.has(missionDocKey(projectToken, candidate.id))) {
    throw new MissionStoreError("conflict", `Mission ${candidate.id} is being deleted`)
  }
  const reserved = (id: string, owner = candidate.id, historical = false) => {
    const reservation = reservedSessions.get(`${projectToken}:${id}`)
    return reservation === null || (!historical && reservation !== undefined && reservation.owner !== missionDocKey(projectToken, owner))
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

export async function prepareMissionDoc(
  projectToken: string,
  current: MissionDocV3,
  candidate: MissionDocV3,
  list: () => Promise<MissionDocV3[]>,
  retired: Map<MissionDocV3, MissionDocV3>,
  promote: (id: string) => () => Promise<void>,
  change: WorkerChange = {},
): Promise<MissionDocV3> {
  // Native cleanup releases the project lock. Keep the parent editable,
  // but never accept a new edge to a link reserved for deletion.
  if (removingMissions.size) for (const link of candidate.nodes) {
    if (link.kind !== "mission" || !removingMissions.has(missionDocKey(projectToken, link.childMissionID))) continue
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
  const bindings = await workerBindings(projectToken, current, next, list, retired, (reservation, old) => {
    // Independent edits carry a deferred binding forward. Only a committed
    // effect may initiate a new deferral.
    if (!change.replay && !deferredAssignment(current, old)) return false
    const { id } = current
    const key = missionDocKey(projectToken, id)
    if (reservation.owner === key) return false
    reservation.promotions.set(key, promote(id))
    return true
  }, change)
  return normalizeAndValidateDoc(projectToken, { ...next, ...bindings })
}

export function reserveUnclaimedSessions(
  projectToken: string, ids: Iterable<string>, docs: readonly MissionDocV3[],
): Set<string> {
  const free = new Set(ids)
  for (const doc of docs) {
    if (doc.sessionID) free.delete(doc.sessionID)
    for (const node of doc.nodes) if (node.sessionID) free.delete(node.sessionID)
    for (const report of doc.reports) free.delete(report.sessionID)
  }
  for (const id of free) {
    const key = `${projectToken}:${id}`
    if (reservedSessions.has(key)) free.delete(id)
    else reservedSessions.set(key, null)
  }
  return free
}

export function reserveControlSessions(
  projectToken: string,
  tree: readonly MissionDocV3[],
  docs: readonly MissionDocV3[],
  promotions: Map<string, () => Promise<void>>,
  task?: MissionNodeV3,
): { reserved: Map<string, string>; snapshot: MissionDocV3[] } {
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
    const key = `${projectToken}:${sid}`
    if (reservedSessions.has(key)) owned.delete(sid)
    else reservedSessions.set(key, { owner: missionDocKey(projectToken, owner), promotions })
  }
  return { reserved: owned, snapshot }
}
