import type { Schema } from "effect"
import {
  type MissionDocV3, type MissionNodeV3, type MissionReportV3, type MissionTreeRollup,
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

export class MissionAncestorConflict extends MissionStoreError {
  readonly stopping: boolean

  constructor(parent: MissionDocV3) {
    super("conflict", `Parent mission ${parent.id} is ${parent.status}`)
    this.stopping = parent.status === "stopped" || !!parent.pendingStopSessionIDs
  }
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

export function openAssignment(node: MissionNodeV3): boolean {
  return node.status !== "completed" && node.status !== "cancelled" && node.status !== "failed"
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

export function checkChildDependency(link: MissionNodeV3, dependent: MissionNodeV3) {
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

export function parentChain(docs: readonly MissionDocV3[], missionID: string, parentID: string | null) {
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

export function hasParentCycle(docs: readonly MissionDocV3[], missionID: string, candidateParentID: string | null): boolean {
  return parentChain(docs, missionID, candidateParentID) === undefined
}

export function canRun(doc: MissionDocV3) {
  return doc.status === "running" || doc.status === "idle"
}

export function awaitingOpening(doc: MissionDocV3) {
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

// Drafts survive a tree pause. Check the entire ancestry from the same
// project snapshot as the admission, even after the reservation has ended.
export function requireAncestors(docs: readonly MissionDocV3[], doc: MissionDocV3, admitting = canRun(doc)) {
  const chain = parentChain(docs, doc.id, doc.parentID)
  if (!chain) throw new MissionStoreError("cycle", `Parent relationship introduces a cycle for ${doc.id}`)
  const missing = chain.length ? chain.at(-1)!.parentID : doc.parentID
  if (missing !== null) throw new MissionStoreError("not-found", `Parent mission ${missing} not found`)
  if (admitting) chain.forEach(assertChildAdmission)
  return chain
}

// A suspended calendar may explain a delay only when the rest of the path admits work.
export function checkCalendarPath(docs: readonly MissionDocV3[], doc: MissionDocV3) {
  let suspended = false
  for (const parent of requireAncestors(docs, doc, false)) {
    if (suspendedCalendar(parent) || awaitingOpening(parent)) suspended = true
    else assertChildAdmission(parent)
  }
  return suspended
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

export function collectDescendants(missionID: string, docs: readonly MissionDocV3[]): MissionDocV3[] {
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
