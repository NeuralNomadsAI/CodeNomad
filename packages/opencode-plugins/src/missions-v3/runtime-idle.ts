import type { Plugin } from "@opencode/plugin/effect"
import type { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import { type MissionAutonomy, activeRun, pendingText } from "./autonomy"
import { type IdlePublication } from "./idle-publication"
import {
  type MissionNativeBridge, renderDescendantContext, renderMissionContext,
} from "./runtime-helpers"
import {
  idleReads, nextObservation, observeIdle, pendingResume, withGoalControl, withMissionLifecycleLock,
  type IdleHandoff, type IdleOrderHandle, type IdleTarget, type OpeningIdle,
} from "./runtime-locks"
import { type MissionReconciler } from "./runtime-reconcile"
import { isScheduledPass, isShellPass } from "./runtime-schedule"
import {
  ownedByProject,
  type MissionDocV3, type MissionTreeRollup,
} from "./schema"
import {
  MissionStoreError, type MissionStoreV3, computeRollup, findOwnerInDocs,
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
  constructor(
    private readonly host: MissionIdleHost,
    private readonly reconciler: MissionReconciler,
  ) {}

  async resolveSessionContext(
    sessionID: string, step = false,
  ): Promise<{ readonly role: "coordinator" | "task" | "descendant" | "none"; readonly missionID?: string; readonly taskKey?: string; readonly taskID?: string; readonly workerOrder?: number; readonly snippet?: string }> {
    if (this.host.isAborted()) throw new Error("Mission plugin aborted")
    const docs = await this.host.store.list()
    if (this.host.isAborted()) throw new Error("Mission plugin aborted")
    if (docs.length === 0) return { role: "none" }
    const direct = findOwnerInDocs(docs, sessionID)
    if (direct) {
      this.host.autonomy.bindUsage(sessionID, direct.mission, docs, step)
      return !direct.node
        ? { role: "coordinator", missionID: direct.mission.id, snippet: renderMissionContext(direct.mission) }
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
      const info = await this.host.native.run(
        this.host.ctx.session
          .get({ sessionID: Session.ID.make(cursor) })
          .pipe(Effect.catch(error => (isNotFound(error) ? Effect.succeed(undefined) : Effect.fail(error)))),
      )
      const parentID = info && (!info.projectID
        || ownedByProject(info.projectID, info.location?.directory, this.host.store.projectID, this.host.store.projectCanonical))
        ? info.parentID : undefined
      if (!parentID || seen.has(parentID)) return { role: "none" }
      seen.add(parentID)
      const ancestor = findOwnerInDocs(docs, parentID)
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

  async handleSessionIdle(sessionID: string, backgroundCount: number, ownedBackground = backgroundCount, accounting?: Promise<void>): Promise<void> {
    if (this.host.isAborted()) return
    const observed = nextObservation()
    const at = this.host.now()
    if (backgroundCount > 0) this.host.idlePublication.cancel(sessionID)
    const store = this.host.store.withReadRetry()
    const owner = await store.findOwnerBySessionID(sessionID)
    if (!owner || this.host.isAborted()) return
    // A task's subagent going idle is its normal end: it returned its result to the coordinator, which records it.
    if (!owner.node) {
      // Reentrant hooks can run in a different Location from the native call.
      const key = `${this.host.store.projectToken}:${owner.mission.id}`
      const read = idleReads.get(key)
      if (read) {
        const accepted = read.onIdle
          ? read.onIdle(
            ownedBackground > 0, at,
            handoff => void this.replayCapturedIdle(sessionID, backgroundCount, ownedBackground, accounting, handoff).catch(() => undefined),
            { observed, mission: owner.mission, reader: this, alive: () => !this.host.isAborted() },
          ) !== false
          : true
        if (accepted) {
          read.renewed = true
          return
        }
      }
      const { projectToken } = this.host.store
      const owned = ownedBackground > 0
      const activity = pendingText(owner.mission) !== undefined && !ownedBackground
        ? await this.host.native.sessionActivity(sessionID, owner.mission) : undefined
      const turn = JSON.stringify([key, sessionID, activeRun(owner.mission)?.id, owner.mission.autonomy?.turns])
      const order = observeIdle(turn, observed)
      const finishCheck = owner.mission.autonomy ? order.beginCheck() : undefined
      let adopted = false, replaying = false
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
        if (mission.autonomy) {
          if (!order.current() || mission.autonomy.turns !== owner.mission.autonomy?.turns) return
          if (verifiedStart !== undefined) {
            if (!this.host.native.matchesOpeningCompletion(owner.mission, mission, verifiedStart, {
              owned, wait: replay?.wait, allowCleared: replay?.allowCleared,
            })) return
            if (order.later().length) return "deferred"
            order.accept()
          } else if (mission.autonomy.since !== owner.mission.autonomy.since) return
          // A hook can observe admission before the lifecycle lock is released.
          const start = this.host.native.openingStart(mission)
          if (start === Infinity) return
          this.host.idlePublication.cancel(sessionID, mission.id)
          if (opening !== "recorded") {
            const unavailable = opening === "unavailable" || activity === "unavailable"
            const result = await this.host.autonomy.idle(mission, owned, unavailable, sharedBusyAt, Boolean(replay))
            if (result === "unavailable" || result === "clear-unavailable") return result
          }
          if (mission.pendingInstruction) this.host.recheckInstruction(mission, "confirm")
          return
        }
        if (backgroundCount > 0 || !isScheduledPass(mission)) return
        await withGoalControl(store, mission, async () => {
          let live = await this.host.native.readGoal(sessionID)
          if (live === "unavailable" && !this.host.isAborted()) live = await this.host.native.readGoal(sessionID)
          if (this.host.isAborted() || live === "unavailable") return
          await this.reconciler.settleIdlePass(mission, { goal: live, idle: true })
          if (live) this.host.recheckInstruction(mission, live)
        })
      }
      const idle: OpeningIdle = {
        at, observed, owned,
        adopt: () => {
          if (adopted) return
          adopted = true
          order.retain()
        },
        discard: (accepted = false) => {
          if (!adopted) return
          adopted = false
          if (!replaying) finishCheck?.(accepted)
          order.release()
        },
        record: async pausedWait => {
          const current = await this.host.autonomy.recordOpeningBackground(owner.mission, owned, pausedWait)
          // Confirmation can beat the owner scan as well as the session read.
          if (current && !current.pendingInstruction) void idle.replay(current, false).catch(() => undefined)
          return !current
        },
        replay: (confirmed, fromConfirmed) => {
          replaying = true
          order.retain()
          const wait = fromConfirmed ? confirmed.autonomy?.backgroundAt : owner.mission.autonomy?.backgroundAt
          return this.replayOpeningIdle(
            order, idle, confirmed,
            (start, allowCleared) => settle(true, start, { wait, allowCleared }),
            { owned, wait, finishCheck: valid => finishCheck?.(valid) },
          )
        },
        takeOver: () => {
          if (!this.host.isAborted()) {
            void this.handleSessionIdle(sessionID, backgroundCount, ownedBackground, accounting).catch(() => undefined)
          }
        },
      }
      try {
        const opening = owner.mission.autonomy && await this.host.native.acceptsOpeningSignal(owner.mission, undefined, idle)
        if (!adopted && !replaying) finishCheck?.(opening !== false && opening !== undefined)
        if (opening === false) return
        if (opening === "confirm" || (opening === "recorded" && !order.current())) {
          return this.host.recheckInstruction(owner.mission, "confirm")
        }
        await withMissionLifecycleLock(projectToken, owner.mission.id, () => settle(opening), { duringControl: async () => {
          if (!owner.mission.autonomy) {
            if (!backgroundCount) this.reconciler.deferCoordinatorSignal(owner.mission)
            return
          }
          // The native Resume may await this hook. Let it return, then honor
          // usage already received before admitting another turn of this pass.
          const resume = pendingResume(projectToken, owner.mission.id)
          if (resume && owner.mission.status === "running") {
            if (owner.mission.pendingInstruction) {
              if (opening === true) await this.host.autonomy.recordOpeningBackground(owner.mission, owned)
              return
            }
            order.retain()
            void Promise.all([resume, accounting]).then(() =>
              withMissionLifecycleLock(projectToken, owner.mission.id, () => settle(opening), "after-control"))
              .catch(() => undefined).finally(order.release)
          }
        } })
      } finally {
        if (!adopted && !replaying) finishCheck?.(false)
        order.release()
      }
    }
  }

  private matchesIdleTarget(mission: MissionDocV3 | undefined, target: IdleTarget): mission is MissionDocV3 {
    return !!mission && mission.id === target.missionID && mission.sessionID === target.sessionID
      && mission.status === "running" && !isShellPass(mission) && activeRun(mission)?.id === target.runID
      && !!mission.autonomy && mission.autonomy.turns === target.turns && mission.autonomy.since === target.since
  }

  private async replayCapturedIdle(
    sessionID: string, backgroundCount: number, ownedBackground: number,
    accounting: Promise<void> | undefined, handoff?: IdleHandoff,
  ): Promise<void> {
    if (!handoff) return this.handleSessionIdle(sessionID, backgroundCount, ownedBackground, accounting)
    if (this.host.isAborted()) return
    const { target } = handoff
    const { projectToken } = this.host.store
    const key = `${projectToken}:${target.missionID}`
    const turn = JSON.stringify([key, target.sessionID, target.runID, target.turns])
    const order = observeIdle(turn, handoff.observed)
    try {
      if (!order.current()) return
      const store = this.host.store.withReadRetry()
      if (handoff.reconcileBusyAt !== undefined) {
        await withMissionLifecycleLock(projectToken, target.missionID, async () => {
          if (this.host.isAborted() || !order.current()) return
          const mission = await store.get(target.missionID)
          if (this.host.isAborted() || !order.current() || !this.matchesIdleTarget(mission, target)) return
          order.accept()
          await this.host.autonomy.reconcile(mission, { busyAt: handoff.reconcileBusyAt })
        })
        return
      }
      if (handoff.owned) this.host.idlePublication.cancel(sessionID)
      const pre = await store.get(target.missionID)
      if (this.host.isAborted() || !order.current() || !this.matchesIdleTarget(pre, target)) return
      const activity = pendingText(pre) !== undefined && !handoff.owned
        ? await this.host.native.sessionActivity(sessionID, pre) : undefined
      const sharedBusyAt = activity && activity !== "unavailable" && activity.busy ? activity.busyAt : undefined
      await withMissionLifecycleLock(projectToken, target.missionID, async () => {
        if (this.host.isAborted() || !order.current()) return
        const mission = await store.get(target.missionID)
        if (this.host.isAborted() || !order.current() || !this.matchesIdleTarget(mission, target)) return
        const start = this.host.native.openingStart(mission)
        if (start === Infinity || handoff.at < start) return
        order.accept()
        this.host.idlePublication.cancel(sessionID, mission.id)
        await this.host.autonomy.idle(mission, handoff.owned, activity === "unavailable", sharedBusyAt, false)
        if (mission.pendingInstruction) this.host.recheckInstruction(mission, "confirm")
      })
    } finally {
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

  async readTree(missionID?: string, callerSessionID?: string): Promise<{ mission?: MissionDocV3; tree: MissionDocV3[]; rollup?: MissionTreeRollup }> {
    const all = await this.host.store.list()
    const targetID = missionID ?? (callerSessionID ? (await this.host.store.findBySessionID(callerSessionID))?.id : undefined)
    if (!targetID) return { tree: all }
    const found = await this.host.store.treeOf(targetID)
    if (!found) throw new MissionStoreError("not-found", `Mission ${targetID} not found`)
    return { mission: found.root, tree: found.docs, rollup: found.rollup }
  }

  async listWithRollups(): Promise<Array<{ mission: MissionDocV3; rollup: MissionTreeRollup }>> {
    const all = await this.host.store.list()
    return all.map(mission => ({ mission, rollup: computeRollup(mission.id, all) }))
  }
}
