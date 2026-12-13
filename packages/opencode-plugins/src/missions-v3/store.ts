import type { Schema } from "effect"
import {
  MISSION_MAX_REPORTS, MISSION_MAX_RUNS, decodeMissionDoc, decodeMissionDocOption,
  missionDocKey, missionProjectPrefix, projectTokenFor, stripUndefined, validateMissionDocInvariants,
  type MissionDocV3, type MissionNodeV3, type MissionTreeRollup,
} from "./schema"

export type MissionStoreErrorCode = "not-found" | "conflict" | "cycle" | "invalid" | "already-exists"

export class MissionStoreError extends Error {
  constructor(readonly code: MissionStoreErrorCode, message: string) {
    super(message)
    this.name = "MissionStoreError"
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

const projectLocks = new Map<string, Promise<void>>()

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

/**
 * The node a session works for. A session can serve several tasks in turn (a resolver continuing its implementer's
 * conversation): the latest open one wins, else the latest.
 */
export function nodeForSession(nodes: readonly MissionNodeV3[], sessionID: string, kind?: MissionNodeV3["kind"]): MissionNodeV3 | undefined {
  const matching = nodes.filter(n => n.sessionID === sessionID && (kind === undefined || n.kind === kind))
  const open = matching.filter(n => n.status !== "completed" && n.status !== "cancelled" && n.status !== "failed")
  return open.at(-1) ?? matching.at(-1)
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
  if (candidateParentID === null) return false
  if (candidateParentID === missionID) return true
  const byId = new Map(docs.map(d => [d.id, d]))
  const visited = new Set<string>([missionID])
  let cursor: string | null = candidateParentID
  while (cursor !== null) {
    if (visited.has(cursor)) return true
    visited.add(cursor)
    cursor = byId.get(cursor)?.parentID ?? null
  }
  return false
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

function findOwnerInDocs(
  docs: readonly MissionDocV3[],
  sessionID: string,
): { mission: MissionDocV3; node?: MissionNodeV3 } | undefined {
  for (const doc of docs) if (doc.sessionID === sessionID) return { mission: doc }
  for (const doc of docs) {
    const node = nodeForSession(doc.nodes, sessionID, "task")
    if (node) return { mission: doc, node }
  }
  return undefined
}

export class MissionStoreV3 {
  readonly projectToken: string

  constructor(
    private readonly storage: MissionStorageAdapter,
    readonly projectID: string,
    readonly projectCanonical: string,
    private readonly now: () => number = Date.now,
  ) {
    this.projectToken = projectTokenFor(projectID, projectCanonical)
  }

  private lock<T>(task: () => Promise<T>): Promise<T> {
    return withProjectLock(`missions-v3:${this.projectToken}`, task)
  }

  private async listUnlocked(): Promise<MissionDocV3[]> {
    const prefix = missionProjectPrefix(this.projectToken)
    const docs: MissionDocV3[] = []
    let after: string | undefined
    do {
      const page = await this.storage.scan({ prefix, after, limit: 100 })
      for (const entry of page.entries) {
        const suffix = entry.key.slice(prefix.length)
        if (!suffix || suffix.startsWith("_") || suffix.includes("/")) continue
        const decoded = decodeMissionDocOption(entry.value)
        if (decoded._tag === "Some") docs.push(decoded.value)
      }
      after = page.next
    } while (after)
    return docs.sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id))
  }

  private async getUnlocked(missionID: string): Promise<MissionDocV3 | undefined> {
    if (!missionID || missionID.startsWith("_") || missionID.includes("/")) return undefined
    const raw = await this.storage.get(missionDocKey(this.projectToken, missionID))
    if (raw === undefined) return undefined
    const decoded = decodeMissionDocOption(raw)
    return decoded._tag === "Some" ? decoded.value : undefined
  }

  list(): Promise<MissionDocV3[]> { return this.lock(() => this.listUnlocked()) }
  get(missionID: string): Promise<MissionDocV3 | undefined> { return this.lock(() => this.getUnlocked(missionID)) }

  async findBySessionID(sessionID: string): Promise<MissionDocV3 | undefined> {
    return (await this.findOwnerBySessionID(sessionID))?.mission
  }

  findOwnerBySessionID(sessionID: string): Promise<{ mission: MissionDocV3; node?: MissionNodeV3 } | undefined> {
    return this.lock(async () => findOwnerInDocs(await this.listUnlocked(), sessionID))
  }

  create(input: MissionDocV3): Promise<MissionDocV3> {
    return this.lock(async () => {
      if (await this.getUnlocked(input.id)) {
        throw new MissionStoreError("already-exists", `Mission ${input.id} already exists`)
      }
      const docs = await this.listUnlocked()
      if (input.sessionID) {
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
        const parent = docs.find(doc => doc.id === input.parentID)
        if (!parent) throw new MissionStoreError("not-found", `Parent mission ${input.parentID} not found`)
        if (hasParentCycle(docs, input.id, input.parentID)) {
          throw new MissionStoreError("cycle", `Parent relationship introduces a cycle for ${input.id}`)
        }
        rootID = parent.rootID
      }
      if (hasBlockedByCycle(input.nodes)) {
        throw new MissionStoreError("cycle", `Task dependency graph contains a cycle in ${input.id}`)
      }
      const normalized = this.normalizeAndValidate({
        ...input, projectID: this.projectID, projectCanonical: this.projectCanonical,
        rootID, nodes: recomputeNodeReadiness(input.nodes), revision: 1,
      })
      await this.storage.set(missionDocKey(this.projectToken, normalized.id), normalized as unknown as Schema.Json)
      return normalized
    })
  }

  async update(
    missionID: string,
    expectedRevision: number | undefined,
    mutate: (current: MissionDocV3) => MissionDocV3,
  ): Promise<MissionDocV3> {
    return (await this.updateLocked(missionID, expectedRevision, mutate)).doc
  }

  updateWithReparent(
    missionID: string,
    expectedRevision: number | undefined,
    mutate: (current: MissionDocV3) => MissionDocV3,
    buildParentNode: (
      child: MissionDocV3,
      existing: MissionNodeV3 | undefined,
      parent: MissionDocV3,
      updatedAt: number,
    ) => MissionNodeV3,
  ): Promise<{ doc: MissionDocV3; changedDocs: MissionDocV3[] }> {
    return this.updateLocked(missionID, expectedRevision, mutate, buildParentNode)
  }

  private updateLocked(
    missionID: string,
    expectedRevision: number | undefined,
    mutate: (current: MissionDocV3) => MissionDocV3,
    buildParentNode?: (
      child: MissionDocV3,
      existing: MissionNodeV3 | undefined,
      parent: MissionDocV3,
      updatedAt: number,
    ) => MissionNodeV3,
  ): Promise<{ doc: MissionDocV3; changedDocs: MissionDocV3[] }> {
    return this.lock(async () => {
      const current = await this.getUnlocked(missionID)
      if (!current) throw new MissionStoreError("not-found", `Mission ${missionID} not found`)
      if (expectedRevision !== undefined && current.revision !== expectedRevision) {
        throw new MissionStoreError("conflict", `Mission ${missionID} revision conflict: expected ${expectedRevision}, got ${current.revision}`)
      }
      const candidate = mutate(current)
      if (candidate.id !== current.id) throw new MissionStoreError("invalid", "Cannot change mission id")
      let rootID = current.rootID
      let docsSnapshot: MissionDocV3[] | undefined
      let oldParent: MissionDocV3 | undefined
      let newParent: MissionDocV3 | undefined
      const parentChanged = candidate.parentID !== current.parentID
      if (parentChanged) {
        docsSnapshot = await this.listUnlocked()
        if (current.parentID !== null) {
          oldParent = docsSnapshot.find(doc => doc.id === current.parentID)
        }
        if (candidate.parentID === null) {
          rootID = candidate.id
        } else {
          newParent = docsSnapshot.find(doc => doc.id === candidate.parentID)
          if (!newParent) throw new MissionStoreError("not-found", `Parent mission ${candidate.parentID} not found`)
          if (hasParentCycle(docsSnapshot, candidate.id, candidate.parentID)) {
            throw new MissionStoreError("cycle", `Parent change introduces a cycle for ${candidate.id}`)
          }
          rootID = newParent.rootID
        }
      }
      if (hasBlockedByCycle(candidate.nodes)) {
        throw new MissionStoreError("cycle", `Task dependency graph contains a cycle in ${candidate.id}`)
      }
      const updatedAt = Math.max(this.now(), current.updatedAt)
      const next = this.normalizeAndValidate({
        ...candidate, projectID: this.projectID, projectCanonical: this.projectCanonical, rootID,
        nodes: recomputeNodeReadiness(candidate.nodes), revision: current.revision + 1,
        updatedAt,
      })
      const writes: MissionDocV3[] = [next]
      const changedDocs: MissionDocV3[] = []
      if (!parentChanged && buildParentNode && next.parentID &&
          (next.title !== current.title || next.objective !== current.objective || next.status !== current.status ||
            next.sessionID !== current.sessionID)) {
        const parent = await this.getUnlocked(next.parentID)
        const existing = parent?.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
        if (parent && existing) {
          const node = buildParentNode(next, existing, parent, updatedAt)
          // A recurring child's node can hold its last outcome while the child itself is idle.
          const updated = this.normalizeAndValidate({
            ...parent, revision: parent.revision + 1, updatedAt: Math.max(updatedAt, parent.updatedAt),
            nodes: recomputeNodeReadiness(parent.nodes.map(n => n !== existing ? n : {
              ...n, title: node.title, brief: node.brief, updatedAt, ...(next.sessionID ? { sessionID: next.sessionID } : {}),
              status: next.status === current.status || ["completed", "failed", "cancelled"].includes(n.status)
                ? n.status : node.status,
            })),
          })
          writes.push(updated)
          changedDocs.push(updated)
        }
      }
      if (parentChanged && buildParentNode) {
        const previous = oldParent?.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
        if (oldParent && previous) {
          const remaining = oldParent.nodes.filter(n => n !== previous).map(n => {
            if (!n.blockedBy.includes(previous.key)) return n
            // Removing a satisfied edge is safe. Never silently release unfinished work.
            if (previous.status !== "completed" && !["completed", "failed", "cancelled"].includes(n.status)) {
              throw new MissionStoreError("invalid", `Resolve ${n.key}'s dependency on ${previous.key} before moving this Mission`)
            }
            return { ...n, blockedBy: n.blockedBy.filter(key => key !== previous.key), updatedAt }
          })
          const nextOldParent = this.normalizeAndValidate({
            ...oldParent,
            nodes: recomputeNodeReadiness(remaining),
            revision: oldParent.revision + 1,
            updatedAt: Math.max(updatedAt, oldParent.updatedAt),
          })
          writes.push(nextOldParent)
          changedDocs.push(nextOldParent)
        }
        if (newParent) {
          const existing = newParent.nodes.find(n => n.kind === "mission" && n.childMissionID === next.id)
          const node = buildParentNode(next, existing, newParent, updatedAt)
          const outcome = previous?.status ?? [...next.runs].reverse().find(run => run.status !== "skipped")?.status
          const nextNode: MissionNodeV3 = (next.status === "idle" || next.status === "paused") &&
            (outcome === "completed" || outcome === "failed")
            ? { ...node, status: outcome } : node
          const nextNodes = existing
            ? newParent.nodes.map(n => (n.kind === "mission" && n.childMissionID === next.id ? nextNode : n))
            : [...newParent.nodes, nextNode]
          if (hasBlockedByCycle(nextNodes)) {
            throw new MissionStoreError("cycle", `Task dependency graph contains a cycle in ${newParent.id}`)
          }
          const nextNewParent = this.normalizeAndValidate({
            ...newParent,
            nodes: recomputeNodeReadiness(nextNodes),
            revision: newParent.revision + 1,
            updatedAt: Math.max(updatedAt, newParent.updatedAt),
          })
          writes.push(nextNewParent)
          changedDocs.push(nextNewParent)
        }
      }
      if (docsSnapshot && rootID !== current.rootID) {
        const descendants = this.collectDescendants(next.id, docsSnapshot)
        for (const desc of descendants) {
          if (desc.rootID === rootID) continue
          const patched = this.normalizeAndValidate({
            ...desc,
            rootID,
            revision: desc.revision + 1,
            updatedAt: Math.max(updatedAt, desc.updatedAt),
          })
          writes.push(patched)
          changedDocs.push(patched)
        }
      }
      for (const doc of writes) {
        await this.storage.set(missionDocKey(this.projectToken, doc.id), doc as unknown as Schema.Json)
      }
      return { doc: next, changedDocs }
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

  remove(missionID: string): Promise<boolean> {
    return this.lock(async () => {
      if (!(await this.getUnlocked(missionID))) return false
      await this.storage.remove(missionDocKey(this.projectToken, missionID))
      return true
    })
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
    const cleaned = stripUndefined({
      ...candidate,
      runs: candidate.runs.slice(-MISSION_MAX_RUNS),
      reports: candidate.reports.slice(-MISSION_MAX_REPORTS),
    })
    try {
      const decoded = decodeMissionDoc(cleaned)
      validateMissionDocInvariants(decoded)
      return decoded
    } catch (error) {
      throw new MissionStoreError("invalid", error instanceof Error ? error.message : String(error))
    }
  }
}
