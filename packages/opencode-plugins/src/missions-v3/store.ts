import { randomUUID } from "node:crypto"
import { isDeepStrictEqual } from "node:util"
import { commitPreparedWrites, repairTerminalDocs, type MissionWrite } from "./store-commit"
import {
  MissionAncestorConflict, MissionRevisionConflict, MissionStoreError,
  allowsChildAdmission, assertChildAdmission, awaitingOpening, canRun, checkCalendarPath,
  collectDescendants, computeRollup, hasBlockedByCycle, hasParentCycle, openAssignment,
  recomputeNodeReadiness, releasedWork, requireAncestors, requireRevision, suspendedCalendar,
  uniqueSubMissionNodeKey, unlinkChild, withReportTiming,
  type MissionStorageAdapter, type MissionStoreErrorCode,
} from "./store-graph"
import {
  bumpReadEpoch, findOwnerInDocs, hasDeferredAssignments, invalidateWakePaths, normalizeAndValidateDoc,
  openingDispatches, openingPaths, prepareMissionDoc, readSnapshots, removingMissions, reportOrder,
  requireExclusiveCoordinator, reserveControlSessions, reserveUnclaimedSessions,
  reservedSessions, retainHistoryTies, sessionOwners, snapshotOwner, wakePaths, withProjectLock,
  type BuildParentNode, type MissionReadSnapshot, type ReportWorker, type SessionOwner, type TaskAssignment, type WorkerChange,
} from "./store-ownership"
import {
  applyOpeningPathRevocations, applyParentLinkUpdates, collectDescendantRootChanges,
  normalizeUpdateCandidate,
} from "./store-update"
import {
  decodeMissionDocOption, isLiveMissionStatus, missionDocKey, missionEpochKey, missionProjectPrefix,
  passID, projectTokenFor, stableToken,
  type MissionDocV3, type MissionNodeV3, type MissionTreeRollup,
} from "./schema"

export {
  MissionAncestorConflict, MissionRevisionConflict, MissionStoreError,
  allowsChildAdmission, assertChildAdmission, computeRollup, findOwnerInDocs,
  hasBlockedByCycle, hasParentCycle, openingDispatches, recomputeNodeReadiness,
  releasedWork, reportOrder, requireRevision, snapshotOwner, suspendedCalendar, uniqueSubMissionNodeKey,
  unlinkChild, withReportTiming,
  type MissionReadSnapshot, type MissionStorageAdapter, type MissionStoreErrorCode, type SessionOwner,
}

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
      const tree = [root, ...collectDescendants(missionID, docs)]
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

  private bumpReadEpoch(): Promise<void> {
    return bumpReadEpoch(this.storage, this.projectToken)
  }

  async readSnapshot(replay = false): Promise<MissionReadSnapshot> {
    const epochKey = missionEpochKey(this.projectToken)
    const readEpoch = () => this.storage.get(epochKey)
    const getEpoch = () => this.pointRetries === 2 ? readEpoch().catch(readEpoch).catch(readEpoch)
      : replay || this.pointRetries ? readEpoch().catch(readEpoch) : readEpoch()
    if (readSnapshots.has(this.projectToken)) {
      const epoch = await getEpoch()
      if (typeof epoch === "string") {
        const cached = readSnapshots.get(this.projectToken)
        if (cached && cached.epoch === epoch) return cached
      }
    }
    return this.lock(async () => {
      let currentEpoch = await getEpoch()
      if (typeof currentEpoch === "string") {
        const cached = readSnapshots.get(this.projectToken)
        if (cached && cached.epoch === currentEpoch) return cached
      } else {
        const fresh = randomUUID()
        currentEpoch = await this.storage.set(epochKey, fresh).then(() => fresh, () => undefined)
      }
      const docs = await this.listUnlocked(false, replay)
      const snapshot: MissionReadSnapshot = {
        epoch: typeof currentEpoch === "string" ? currentEpoch : "",
        docs,
        byId: new Map(docs.map(doc => [doc.id, doc])),
        ownerOf: sessionOwners(docs),
      }
      if (typeof currentEpoch === "string") {
        readSnapshots.set(this.projectToken, snapshot)
      } else {
        readSnapshots.delete(this.projectToken)
      }
      return snapshot
    })
  }

  async findBySessionID(sessionID: string): Promise<MissionDocV3 | undefined> {
    return (await this.findOwnerBySessionID(sessionID))?.mission
  }

  async findOwnerBySessionID(sessionID: string, replay = false, direct = false): Promise<SessionOwner | undefined> {
    if (direct) return findOwnerInDocs(await this.lock(() => this.listUnlocked(false, replay)), sessionID)
    return snapshotOwner(await this.readSnapshot(replay), sessionID)
  }

  /** Resolve the native parent in the same snapshot as the coordinator.
   * A first move can pin that identity and delete the old parent while a
   * native read is in flight. Never reconstruct the old proof afterwards. */
  eventCoordinator(
    ref: { sessionID: string } | { id: string },
    select: (owner: MissionDocV3, stored: MissionDocV3) => MissionDocV3 | undefined = owner => owner,
  ) {
    if ("sessionID" in ref) {
      return this.readSnapshot(true).then(snapshot => {
        const doc = snapshotOwner(snapshot, ref.sessionID)?.mission
        if (!doc || doc.sessionID !== ref.sessionID) return
        if (doc.nativeParentSessionID !== undefined) return select(doc, doc)
        const parent = doc.parentID ? snapshot.byId.get(doc.parentID) : undefined
        return select({ ...doc, nativeParentSessionID: parent?.sessionID ?? null }, doc)
      })
    }
    return this.lock(async () => {
      const doc = await this.getUnlocked(ref.id, true)
      if (!doc) return
      if (doc.nativeParentSessionID !== undefined) return select(doc, doc)
      const parent = doc.parentID ? await this.getUnlocked(doc.parentID, true) : undefined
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

  private prepare(
    current: MissionDocV3, candidate: MissionDocV3, list: () => Promise<MissionDocV3[]>,
    retired: Map<MissionDocV3, MissionDocV3>, change: WorkerChange = {},
  ) {
    return prepareMissionDoc(
      this.projectToken, current, candidate, list, retired,
      id => () => this.lock(() => this.promoteUnlocked(id)),
      change,
    )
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

  private async commit(retired: Map<MissionDocV3, MissionDocV3>, changes: MissionWrite[], policy?: "confirm" | "retry") {
    readSnapshots.delete(this.projectToken)
    await commitPreparedWrites({
      storage: this.storage,
      projectToken: this.projectToken,
      retired,
      changes,
      sampleExact: key => this.sampleExact(key),
      policy,
      onUncertain: () => this.bumpReadEpoch(),
    })
    await this.bumpReadEpoch()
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
      let candidate = normalizeUpdateCandidate(current, mutate(current), id => openingDispatches.get(id))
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
      const branch = released && snapshot ? collectDescendants(candidate.id, snapshot) : []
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
      await applyParentLinkUpdates({
        current, next, parentChanged, reparent, oldParent, ancestors, updatedAt,
        getParent: id => this.getUnlocked(id),
        updateParent,
      })
      if (docsSnapshot && (rootID !== current.rootID || replacingCoordinator)) {
        changes.push(...collectDescendantRootChanges({
          current, docsSnapshot, branch, rootID, replacingCoordinator, updatedAt,
          normalizeAndValidate: doc => normalizeAndValidateDoc(this.projectToken, doc),
        }))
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
        const held = normalizeAndValidateDoc(this.projectToken, {
          ...next, revision: next.revision + 1, updatedAt: Math.max(next.updatedAt, this.now()),
          pendingInstruction: current.pendingInstruction, acknowledgedOpeningID: current.pendingInstruction.messageID,
          autonomy: { ...current.autonomy, ...(next.autonomy?.openingSince !== undefined ? { openingSince: next.autonomy.openingSince } : {}) },
        })
        await this.commit(new Map(), [{ before: next, after: held }], "retry")
        return { doc: held, changedDocs: [held], waiting: [] }
      }
      if (key) {
        applyOpeningPathRevocations({
          openingPaths, projectToken: this.projectToken, key, parentChanged,
          suspending: Boolean(suspending), holdingChildren: Boolean(holdingChildren), ancestors,
        })
      }
      // Even an initial attachment invalidates a descendant's in-flight path.
      const waiting = released ? releasedWork([next, ...branch]) : []
      return { doc: primary.after, changedDocs: changes.map(change => change.after), waiting }
    })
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
      readSnapshots.delete(this.projectToken)
      const key = missionDocKey(this.projectToken, missionID)
      try {
        await this.storage.remove(key)
      } catch (error) {
        // A lost acknowledgement permits unlinking only on confirmed absence.
        const saved = await this.storage.get(key).catch(() => this.storage.get(key)).catch(async readError => {
          await this.bumpReadEpoch()
          throw readError
        })
        if (saved !== undefined) throw error
      }
      await this.bumpReadEpoch()
      return current
    })
  }

  /** Reserve only unclaimed conversations. Native removal can re-enter the plugin, so release the store lock first. */
  async cleanupUnclaimedSessions(ids: Iterable<string>, remove: (id: string) => Promise<void>): Promise<void> {
    const reserved = await this.lock(async () => reserveUnclaimedSessions(this.projectToken, ids, await this.listUnlocked(true)))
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
    const { reserved, snapshot } = await this.lock(async () =>
      reserveControlSessions(this.projectToken, tree, await this.listUnlocked(true), promotions, task))
    try { return await visit((doc, sid) => reserved.get(sid) === doc.id, snapshot) }
    finally {
      for (const sid of reserved.keys()) reservedSessions.delete(`${this.projectToken}:${sid}`)
      // A successor's storage failure cannot undo a native interruption.
      if (promotions.size) await Promise.allSettled(Array.from(promotions.values(), promote => promote()))
    }
  }

  async descendantsOf(missionID: string, prefetched?: readonly MissionDocV3[]): Promise<MissionDocV3[]> {
    const docs = prefetched ?? (await this.list())
    return collectDescendants(missionID, docs)
  }

  async treeOf(missionID: string): Promise<{ root: MissionDocV3; docs: MissionDocV3[]; rollup: MissionTreeRollup } | undefined> {
    const all = await this.list()
    const target = all.find(doc => doc.id === missionID)
    if (!target) return undefined
    const docs = [target, ...(await this.descendantsOf(target.id, all))]
    return { root: target, docs, rollup: computeRollup(target.id, docs) }
  }
}
