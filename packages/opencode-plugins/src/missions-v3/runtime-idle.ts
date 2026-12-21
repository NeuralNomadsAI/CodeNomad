import type { Plugin } from "@opencode/plugin/effect"
import type { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import { type MissionAutonomy, activeRun, deliveryOwner, pendingText, sameDeliveryOwner } from "./autonomy"
import { matchesIdleTarget, type IdlePrior, type IdleTarget } from "./idle-handoff"
import { type IdlePublication } from "./idle-publication"
import { preserveInherited } from "./opening-ack"
import {
  type MissionNativeBridge, projectMissionLinks, projectMissionSummary, projectParentLinks, renderDescendantContext, renderMissionContext,
} from "./runtime-helpers"
import {
  idleReads, nextObservation, observeIdle, pendingResume, withGoalControl, withMissionLifecycleLock,
  type IdleOrderHandle, type OpeningIdle,
} from "./runtime-locks"
import { type MissionReconciler } from "./runtime-reconcile"
import { isScheduledPass, isShellPass } from "./runtime-schedule"
import {
  GLOBAL_PROJECT_ID, ownedByProject,
  type MissionDocV3, type MissionTreeRollup,
} from "./schema"
import {
  MissionStoreError, type MissionStoreV3, computeRollup, snapshotOwner,
} from "./store"

export interface MissionIdleHost {
  readonly ctx: Plugin.Context
  readonly store: MissionStoreV3
  readonly native: MissionNativeBridge
  readonly autonomy: MissionAutonomy
  readonly idlePublication: IdlePublication
  readonly now: () => number
  isAborted(): boolean
  recheckInstruction(doc: MissionDocV3, trigger?: Goal.State | "release" | "confirm"): void
}

export class MissionIdleHandler {
  private static readonly ANCESTRY_CACHE_LIMIT = 512
  private readonly parentCache = new Map<string, string | null>()
  private parentCacheEpoch = 0

  constructor(
    private readonly host: MissionIdleHost,
    private readonly reconciler: MissionReconciler,
  ) {}

  forgetSessionParent(sessionID: string): void {
    this.parentCacheEpoch += 1
    this.parentCache.delete(sessionID)
  }

  private getCachedParent(sessionID: string): string | null | undefined {
    if (!this.parentCache.has(sessionID)) return undefined
    const parentID = this.parentCache.get(sessionID)!
    this.parentCache.delete(sessionID)
    this.parentCache.set(sessionID, parentID)
    return parentID
  }

  private setCachedParent(sessionID: string, parentID: string | null): void {
    if (this.parentCache.has(sessionID)) this.parentCache.delete(sessionID)
    else if (this.parentCache.size >= MissionIdleHandler.ANCESTRY_CACHE_LIMIT) {
      const oldest = this.parentCache.keys().next().value
      if (oldest !== undefined) this.parentCache.delete(oldest)
    }
    this.parentCache.set(sessionID, parentID)
  }

  async resolveSessionContext(
    sessionID: string, step = false,
  ): Promise<{ readonly role: "coordinator" | "task" | "descendant" | "none"; readonly missionID?: string; readonly taskKey?: string; readonly taskID?: string; readonly workerOrder?: number; readonly snippet?: string }> {
    if (this.host.isAborted()) throw new Error("Mission plugin aborted")
    const snapshot = await this.host.store.readSnapshot()
    if (this.host.isAborted()) throw new Error("Mission plugin aborted")
    const { docs } = snapshot
    if (docs.length === 0) return { role: "none" }
    const direct = snapshotOwner(snapshot, sessionID)
    if (direct) {
      this.host.autonomy.bindUsage(sessionID, direct.mission, docs, step)
      const view = !direct.node ? projectMissionLinks(direct.mission, docs, snapshot.byId) : direct.mission
      return !direct.node
        ? { role: "coordinator", missionID: direct.mission.id, snippet: renderMissionContext(view) }
        : { role: "task", missionID: direct.mission.id, taskKey: direct.node.key, taskID: direct.node.id,
          workerOrder: direct.order, snippet: renderMissionContext(direct.mission, direct.node) }
    }
    if (typeof this.host.ctx.session?.get !== "function") return { role: "none" }
    const isNotFound = (error: unknown) =>
      typeof error === "object"
      && error !== null
      && "_tag" in error
      && (error._tag === "Session.NotFoundError" || error._tag === "SessionNotFoundError")
    const seen = new Set<string>([sessionID])
    let cursor = sessionID
    for (let depth = 0; depth < 32; depth += 1) {
      if (this.host.isAborted()) throw new Error("Mission plugin aborted")
      const cached = this.getCachedParent(cursor)
      let parentID: string | undefined
      if (cached !== undefined) {
        parentID = cached ?? undefined
      } else {
        const cacheEpoch = this.parentCacheEpoch
        const info = await this.host.native.run(
          this.host.ctx.session
            .get({ sessionID: Session.ID.make(cursor) })
            .pipe(Effect.catch(error => (isNotFound(error) ? Effect.succeed(undefined) : Effect.fail(error)))),
        )
        const owned = Boolean(info && (!info.projectID
          || ownedByProject(info.projectID, info.location?.directory, this.host.store.projectID, this.host.store.projectCanonical)))
        if (this.parentCacheEpoch === cacheEpoch && info && info.projectID && info.projectID !== GLOBAL_PROJECT_ID && owned) {
          this.setCachedParent(cursor, info.parentID ?? null)
        }
        parentID = owned ? info!.parentID : undefined
      }
      if (!parentID || seen.has(parentID)) return { role: "none" }
      seen.add(parentID)
      const ancestor = snapshotOwner(snapshot, parentID)
      if (ancestor) {
        this.host.autonomy.bindUsage(sessionID, ancestor.mission, docs, step)
        return { role: "descendant", missionID: ancestor.mission.id, snippet: renderDescendantContext(ancestor.mission) }
      }
      cursor = parentID
    }
    throw new Error("Mission ancestry depth exceeded")
  }

  async buildContextInjection(sessionID: string): Promise<string | undefined> {
    try {
      return (await this.resolveSessionContext(sessionID)).snippet
    } catch {
      return undefined
    }
  }

  private forwardReentrantIdle(
    key: string,
    sessionID: string,
    backgroundCount: number,
    ownedBackground: number,
    at: number,
    observed: number,
    mission: MissionDocV3,
    accounting?: Promise<void>,
  ): boolean {
    // Reentrant hooks can run in a different Location from the native call.
    const read = idleReads.get(key)
    if (!read) return false
    const result = read.onIdle
      ? read.onIdle(
        ownedBackground > 0, at,
        handoff => void this.handleSessionIdle(
          sessionID,
          handoff ? (handoff.owned ? Math.max(backgroundCount, 1) : 0) : backgroundCount,
          handoff ? (handoff.owned ? Math.max(ownedBackground, 1) : 0) : ownedBackground,
          accounting,
          handoff ? { observed: handoff.observed, at: handoff.at, target: handoff.target, reconcileBusyAt: handoff.reconcileBusyAt } : undefined,
        ).catch(() => undefined),
        { observed, mission, reader: this, alive: () => !this.host.isAborted() },
      )
      : true
    if (result === "stale") return true
    if (result !== false) {
      read.renewed = true
      return true
    }
    return false
  }

  private verifyAutonomousIdleSnapshot(
    mission: MissionDocV3 & { autonomy: NonNullable<MissionDocV3["autonomy"]> },
    ownerMission: MissionDocV3,
    at: number,
    owned: boolean,
    order: IdleOrderHandle,
    idle: OpeningIdle,
    opening: boolean | { busyAt: number } | "recorded" | "unavailable" | undefined,
    verifiedBusy: number | undefined,
    verifiedStart: number | undefined,
    replay: { wait?: number; allowCleared?: boolean } | undefined,
    prior: IdlePrior | undefined,
  ): "ok" | "skip" | "deferred" {
    if (!order.current() || mission.autonomy.turns !== ownerMission.autonomy?.turns) return "skip"
    if (verifiedStart !== undefined) {
      if (!this.host.native.matchesOpeningCompletion(ownerMission, mission, verifiedStart, {
        owned, wait: replay?.wait, allowCleared: replay?.allowCleared,
        pausedWait: idle.pausedWait, owner: idle.owner,
      })) return "skip"
      if (order.later().length) return "deferred"
      order.accept()
      return "ok"
    }
    if (prior?.opening && !mission.pendingInstruction) {
      const busyAt = verifiedBusy ?? (typeof opening === "object" ? opening.busyAt : undefined)
      if (busyAt === undefined || at < busyAt) return "skip"
      if (!ownerMission.pendingInstruction && mission.autonomy.since !== ownerMission.autonomy?.since) return "skip"
      const clearedByConfirm = prior.opening.wait !== undefined && mission.autonomy.backgroundAt === undefined
        && prior.target?.pausedWait === undefined
      return this.host.native.matchesOpeningCompletion(prior.opening.doc, mission, busyAt, {
        owned, wait: prior.opening.wait, allowCleared: clearedByConfirm,
        pausedWait: prior.target?.pausedWait, owner: prior.opening.owner,
      }) ? "ok" : "skip"
    }
    return mission.autonomy.since === ownerMission.autonomy?.since ? "ok" : "skip"
  }

  private async reconcilePriorBusy(
    mission: MissionDocV3,
    sessionID: string,
    owned: boolean,
    reconcileBusyAt: number,
  ): Promise<"handled" | "continue"> {
    if (!owned) {
      await this.host.autonomy.reconcile(mission, { busyAt: reconcileBusyAt })
      return "handled"
    }
    const live = await this.host.native.sessionActivity(sessionID, mission)
    if (this.host.isAborted() || live === "unavailable" || live.busyAt !== reconcileBusyAt) return "handled"
    if (pendingText(mission) === undefined && this.host.native.terminalOutcome(mission, live)) {
      await this.host.autonomy.reconcile(mission, { busyAt: reconcileBusyAt })
      return "handled"
    }
    return "continue"
  }

  private async settleAutonomousIdle(
    mission: MissionDocV3 & { autonomy: NonNullable<MissionDocV3["autonomy"]> },
    ownerMission: MissionDocV3,
    sessionID: string,
    at: number,
    observed: number,
    owned: boolean,
    order: IdleOrderHandle,
    idle: OpeningIdle,
    opening: boolean | { busyAt: number } | "recorded" | "unavailable" | undefined,
    activityUnavailable: boolean,
    sharedBusyAt: number | undefined,
    verifiedBusy: number | undefined,
    verifiedStart: number | undefined,
    replay: { wait?: number; allowCleared?: boolean } | undefined,
    prior: IdlePrior | undefined,
  ): Promise<void | "unavailable" | "deferred" | "clear-unavailable"> {
    const check = this.verifyAutonomousIdleSnapshot(
      mission, ownerMission, at, owned, order, idle, opening, verifiedBusy, verifiedStart, replay, prior,
    )
    if (check === "deferred") return "deferred"
    if (check === "skip") return
    // A hook can observe admission before the lifecycle lock is released.
    const start = this.host.native.openingStart(mission)
    if (start === Infinity || (prior?.target && at < start)) return
    this.host.idlePublication.cancel(sessionID, mission.id)
    if (opening !== "recorded") {
      if (prior?.reconcileBusyAt !== undefined) {
        const reconciled = await this.reconcilePriorBusy(mission, sessionID, owned, prior.reconcileBusyAt)
        if (reconciled === "handled") return
      }
      const unavailable = opening === "unavailable" || activityUnavailable
      const result = await this.host.autonomy.idle(mission, owned, unavailable, sharedBusyAt, Boolean(replay), observed, this)
      if (result === "unavailable" || result === "clear-unavailable") return result
    }
    if (mission.pendingInstruction) this.host.recheckInstruction(mission, "confirm")
  }

  private async settleScheduledGoalIdle(store: MissionStoreV3, mission: MissionDocV3, sessionID: string): Promise<void> {
    await withGoalControl(store, mission, async () => {
      let live = await this.host.native.readGoal(sessionID)
      if (live === "unavailable" && !this.host.isAborted()) live = await this.host.native.readGoal(sessionID)
      if (this.host.isAborted() || live === "unavailable") return
      await this.reconciler.settleIdlePass(mission, { goal: live, idle: true })
      if (live) this.host.recheckInstruction(mission, live)
    })
  }

  private buildOpeningIdleHandle(params: {
    at: number
    observed: number
    owned: boolean
    idleOwner: OpeningIdle["owner"]
    pausedWait?: number
    ownerMission: MissionDocV3
    sessionID: string
    backgroundCount: number
    ownedBackground: number
    accounting?: Promise<void>
    order: IdleOrderHandle
    finishCheck?: (accepted: boolean) => void
    state: { adopted: boolean; replaying: boolean }
    settleReplay: (start: number, wait: number | undefined, allowCleared: boolean) => Promise<void | "unavailable" | "deferred" | "clear-unavailable">
  }): OpeningIdle {
    const {
      at, observed, owned, idleOwner, pausedWait, ownerMission, sessionID,
      backgroundCount, ownedBackground, accounting, order, finishCheck, state, settleReplay,
    } = params
    const idle: OpeningIdle = {
      at, observed, owned, owner: idleOwner, pausedWait,
      adopt: () => {
        if (state.adopted) return
        state.adopted = true
        order.retain()
      },
      discard: (accepted = false) => {
        if (!state.adopted) return
        state.adopted = false
        if (!state.replaying) finishCheck?.(accepted)
        order.release()
      },
      record: async wait => {
        const current = await this.host.autonomy.recordOpeningBackground(ownerMission, owned, wait, idle.owner)
        // Confirmation can beat the owner scan as well as the session read.
        if (current?.status === "running" && !current.pendingInstruction) void idle.replay(current, false).catch(() => undefined)
        return !current
      },
      replay: (confirmed, fromConfirmed) => {
        state.replaying = true
        order.retain()
        const wait = fromConfirmed ? confirmed.autonomy?.backgroundAt : ownerMission.autonomy?.backgroundAt
        return this.replayOpeningIdle(
          order, idle, confirmed,
          (start, allowCleared) => settleReplay(start, wait, allowCleared),
          { owned, wait, finishCheck: valid => finishCheck?.(valid) },
        )
      },
      takeOver: nextPausedWait => {
        if (!order.current()) return true
        if (this.host.isAborted()) return false
        const wait = nextPausedWait ?? idle.pausedWait
        const target: IdleTarget | undefined = ownerMission.autonomy ? {
          missionID: ownerMission.id, sessionID, runID: activeRun(ownerMission)?.id,
          turns: ownerMission.autonomy.turns, since: ownerMission.autonomy.since,
          messageID: ownerMission.pendingInstruction?.messageID,
          pausedWait: wait, owner: idle.owner,
        } : undefined
        const opening = ownerMission.pendingInstruction
          ? { doc: ownerMission, wait: wait ?? ownerMission.autonomy?.backgroundAt, owner: idle.owner }
          : undefined
        order.retain()
        void this.handleSessionIdle(sessionID, backgroundCount, ownedBackground, accounting, {
          observed, at, target, opening,
        }).catch(() => undefined).finally(order.release)
        return true
      },
    }
    return idle
  }

  private async handleIdleDuringControl(
    projectToken: string,
    ownerMission: MissionDocV3,
    backgroundCount: number,
    owned: boolean,
    opening: boolean | { busyAt: number } | "recorded" | "unavailable" | undefined,
    idle: OpeningIdle,
    order: IdleOrderHandle,
    accounting: Promise<void> | undefined,
    settleOpening: () => Promise<void | "unavailable" | "deferred" | "clear-unavailable">,
  ): Promise<void> {
    if (!ownerMission.autonomy) {
      if (!backgroundCount) this.reconciler.deferCoordinatorSignal(ownerMission)
      return
    }
    // The native Resume may await this hook. Let it return, then honor
    // usage already received before admitting another turn of this pass.
    const resume = pendingResume(projectToken, ownerMission.id)
    if (!resume || ownerMission.status !== "running") return
    if (ownerMission.pendingInstruction) {
      if (opening === true) await this.host.autonomy.recordOpeningBackground(ownerMission, owned, undefined, idle.owner)
      return
    }
    order.retain()
    void Promise.all([resume, accounting]).then(() =>
      withMissionLifecycleLock(projectToken, ownerMission.id, settleOpening, "after-control"))
      .catch(() => undefined).finally(order.release)
  }

  async handleSessionIdle(
    sessionID: string, backgroundCount: number, ownedBackground = backgroundCount, accounting?: Promise<void>,
    prior?: IdlePrior,
  ): Promise<void> {
    if (this.host.isAborted()) return
    const observed = prior?.observed ?? nextObservation()
    const at = prior?.at ?? this.host.now()
    if (backgroundCount > 0) this.host.idlePublication.cancel(sessionID)
    const store = this.host.store.withReadRetry()
    const owner = await store.findOwnerBySessionID(sessionID)
    if (!owner || this.host.isAborted()) return
    if (prior?.target && (owner.node || !matchesIdleTarget(owner.mission, prior.target))) return
    if (prior?.opening?.owner && !sameDeliveryOwner(owner.mission, prior.opening.owner)) return
    // A task's subagent going idle is its normal end: it returned its result to the coordinator, which records it.
    if (owner.node) return

    const { projectToken } = this.host.store
    const key = `${projectToken}:${owner.mission.id}`
    if (!prior?.opening && this.forwardReentrantIdle(key, sessionID, backgroundCount, ownedBackground, at, observed, owner.mission, accounting)) return

    const owned = ownedBackground > 0
    const activity = pendingText(owner.mission) !== undefined && !ownedBackground
      ? await this.host.native.sessionActivity(sessionID, owner.mission) : undefined
    const turn = JSON.stringify([key, sessionID, activeRun(owner.mission)?.id, owner.mission.autonomy?.turns])
    const order = observeIdle(turn, observed)
    const finishCheck = owner.mission.autonomy ? order.beginCheck() : undefined
    const state = { adopted: false, replaying: false }
    let verifiedBusy: number | undefined
    const idleOwner = owner.mission.autonomy ? deliveryOwner(owner.mission) : undefined
    if (idleOwner) preserveInherited(idleOwner, prior?.opening?.owner?.inherited)

    const settle = async (
      opening: boolean | { busyAt: number } | "recorded" | "unavailable" | undefined,
      verifiedStart?: number, replay?: { wait?: number; allowCleared?: boolean },
    ): Promise<void | "unavailable" | "deferred" | "clear-unavailable"> => {
      const sharedBusyAt = typeof opening === "object" ? opening.busyAt
        : activity && activity !== "unavailable" && activity.busy ? activity.busyAt : undefined
      if (this.host.isAborted()) return
      const mission = await store.get(owner.mission.id).catch(error => {
        if (replay) return "unavailable" as const
        throw error
      })
      if (mission === "unavailable") return mission
      if (this.host.isAborted()) return
      if (!mission || mission.sessionID !== sessionID || mission.status !== "running" || isShellPass(mission)
        || activeRun(owner.mission)?.id !== activeRun(mission)?.id) return
      if (prior?.target && !matchesIdleTarget(mission, prior.target)) return
      if (mission.autonomy) {
        return this.settleAutonomousIdle(
          { ...mission, autonomy: mission.autonomy }, owner.mission, sessionID, at, observed, owned,
          order, idle, opening, activity === "unavailable", sharedBusyAt, verifiedBusy, verifiedStart, replay, prior,
        )
      }
      if (backgroundCount > 0 || !isScheduledPass(mission)) return
      await this.settleScheduledGoalIdle(store, mission, sessionID)
    }

    const idle = this.buildOpeningIdleHandle({
      at, observed, owned, idleOwner, pausedWait: prior?.target?.pausedWait,
      ownerMission: owner.mission, sessionID, backgroundCount, ownedBackground, accounting,
      order, finishCheck, state,
      settleReplay: (start, wait, allowCleared) => settle(true, start, { wait, allowCleared }),
    })

    try {
      const opening = owner.mission.autonomy && await this.host.native.acceptsOpeningSignal(
        owner.mission, undefined, idle, false, busyAt => { verifiedBusy = busyAt },
      )
      if (!state.adopted && !state.replaying) finishCheck?.(opening !== false && opening !== undefined)
      if (opening === false) return
      if (opening === "confirm" || (opening === "recorded" && (!order.current() || prior?.opening))) {
        if (opening === "recorded") this.host.idlePublication.cancel(sessionID, owner.mission.id)
        return this.host.recheckInstruction(owner.mission, "confirm")
      }
      await withMissionLifecycleLock(projectToken, owner.mission.id, () => settle(opening), {
        duringControl: () => this.handleIdleDuringControl(
          projectToken, owner.mission, backgroundCount, owned, opening, idle, order, accounting, () => settle(opening),
        ),
      })
    } finally {
      if (!state.adopted && !state.replaying) finishCheck?.(false)
      order.release()
    }
  }

  private replayOpeningIdle(
    order: IdleOrderHandle, idle: OpeningIdle, target: MissionDocV3,
    settle: (start: number, allowCleared: boolean) => Promise<void | "unavailable" | "deferred" | "clear-unavailable">,
    options: { owned: boolean; wait?: number; finishCheck: (accepted: boolean) => void },
  ) {
    let first = true, allowCleared = false, outcome: "accepted" | "rejected" | "unavailable" = "rejected"
    return this.reconciler.retryReconciliation(async () => {
      if (!order.current() || this.host.isAborted()) { outcome = "rejected"; return "noop" }
      // A delayed storage retry needs fresh evidence of the same execution.
      const start = first && typeof idle.start === "number"
        ? idle.start
        : await this.host.native.retryOpeningStart(target, { owned: options.owned, wait: options.wait, allowCleared })
      first = false
      if (start === "unavailable") { outcome = "unavailable"; return start }
      if (typeof start !== "number" || start > idle.at || (typeof idle.start === "number" && start !== idle.start)) {
        outcome = "rejected"
        return "noop"
      }
      idle.start = start
      while (true) {
        // Only the detached replay waits for a later hook's verdict. Either
        // native read can itself be awaiting the other hook's return.
        const pending = order.later()
        if (pending.length) {
          await Promise.all(pending)
          if (!order.current() || this.host.isAborted()) { outcome = "rejected"; return "noop" }
          continue
        }
        const result = await withMissionLifecycleLock(this.host.store.projectToken, target.id, () => settle(start, allowCleared), "after-control")
        if (result === "deferred") continue
        if (result === "clear-unavailable") {
          allowCleared = true
          outcome = "unavailable"
          return "unavailable"
        }
        if (result === "unavailable") {
          outcome = "unavailable"
          return "unavailable"
        }
        outcome = order.accepted() ? "accepted" : "rejected"
        return "reconciled"
      }
    }, { attempted: idle.start === "unavailable" }).finally(() => {
      options.finishCheck(outcome === "accepted" || (outcome === "unavailable" && !this.host.isAborted()))
      order.release()
    })
  }

  async readDocument(missionID: string, compact = false): Promise<MissionDocV3 | undefined> {
    const doc = await this.host.store.get(missionID)
    if (!doc) return undefined
    if (compact) return projectMissionSummary(doc)
    const childIDs = new Set<string>()
    for (const node of doc.nodes) {
      if (node.kind === "mission" && node.childMissionID !== doc.id
        && node.status !== "completed" && node.status !== "failed" && node.status !== "cancelled") {
        childIDs.add(node.childMissionID)
      }
    }
    if (!childIDs.size) return projectMissionSummary(doc)
    const children = new Map<string, MissionDocV3>()
    for (const childID of childIDs) {
      const child = await this.host.store.get(childID).catch(() => undefined)
      if (child) children.set(child.id, child)
    }
    return projectMissionLinks(doc, [], children)
  }

  async readTree(missionID?: string, callerSessionID?: string): Promise<{ mission?: MissionDocV3; tree: MissionDocV3[]; rollup?: MissionTreeRollup }> {
    const targetID = missionID ?? (callerSessionID ? (await this.host.store.findBySessionID(callerSessionID))?.id : undefined)
    if (!targetID) return { tree: projectParentLinks(await this.host.store.list()) }
    const found = await this.host.store.treeOf(targetID)
    if (!found) throw new MissionStoreError("not-found", `Mission ${targetID} not found`)
    const tree = projectParentLinks(found.docs)
    return { mission: tree[0], tree, rollup: found.rollup }
  }

  async listWithRollups(): Promise<Array<{ mission: MissionDocV3; rollup: MissionTreeRollup }>> {
    const all = projectParentLinks(await this.host.store.list())
    return all.map(mission => ({ mission, rollup: computeRollup(mission.id, all) }))
  }
}
