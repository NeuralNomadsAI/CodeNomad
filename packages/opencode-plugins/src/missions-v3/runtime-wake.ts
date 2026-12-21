import { isDeepStrictEqual } from "node:util"
import type { Goal } from "@opencode/schema/goal"
import { MissionAutonomy, activeRun } from "./autonomy"
import { canCheckChildWake, sameChildWake, wakeForChildren } from "./child-wait"
import { matchesArming } from "./goal-observation"
import { MissionNativeBridge } from "./runtime-helpers"
import {
  childInterrupts, deferForTree, lifecycleBusy, withGoalControl, withInstructionLock,
  withMissionLifecycleLock, type InstructionResult, type TreeReplay,
} from "./runtime-locks"
import {
  DEFAULT_RECONCILE_RETRY_DELAY_MS, DEFAULT_RECONCILE_UNAVAILABLE_RETRIES, MissionReconciler, sleepWithSignal,
  type Reconciliation, type ReleasedPass,
} from "./runtime-reconcile"
import {
  isShellPass, releaseDeferredTick, settleUndeliveredLaunch,
  type ScheduleTickContext,
} from "./runtime-schedule"
import { passID, type MissionDocV3 } from "./schema"
import { MissionStoreError, MissionStoreV3, allowsChildAdmission, releasedWork } from "./store"

export interface WakeStartupOptions {
  readonly retryDelayMs?: number
  readonly maxUnavailableRetries?: number
}

export interface MissionWakeHost {
  readonly store: MissionStoreV3
  readonly native: MissionNativeBridge
  readonly autonomy: MissionAutonomy
  readonly reconciler: MissionReconciler
  readonly deliveryParents: Map<string, string>
  readonly signal?: AbortSignal
  readonly now: () => number
  readonly passContext: Parameters<typeof settleUndeliveredLaunch>[0]
  isAborted(): boolean
  emit(doc: MissionDocV3, before?: MissionDocV3): void
  syncParentNode(child: MissionDocV3, ts: number, options?: {
    committed?: boolean; store?: MissionStoreV3; summary?: string; registered?: boolean; inline?: boolean; reconcileResult?: boolean
  }): Promise<void>
  scheduleContext(scheduleID: string): ScheduleTickContext
}

export class MissionWakeCoordinator {
  private readonly wakeRetries = new Map<string, MissionDocV3["goal"]>()

  constructor(private readonly host: MissionWakeHost) {}

  async checkAutonomousParent(parent: MissionDocV3, failed?: MissionDocV3) {
    if (parent.status !== "running" || parent.autonomy?.phase !== "children" || this.host.isAborted()) return false
    const check = () => this.host.autonomy.childChanged(parent.id, failed && { parentRevision: parent.revision, child: failed })
    // A tree reservation may be waiting for this child to return.
    if (deferForTree(this.host.store.projectToken, parent.id, async () => {
      setImmediate(() => void check().catch(() => undefined))
    })) return false
    if (lifecycleBusy(this.host.store.projectToken, parent.id)) {
      void check().catch(() => undefined)
      return false
    }
    return check()
  }

  /** Let the child mutation return before taking the parent's lifecycle lock.
   * A removed link can never deliver a report or another tool event. */
  recheckChildWait(parent: MissionDocV3) {
    if (parent.autonomy) {
      void this.checkAutonomousParent(parent).catch(() => undefined)
      return
    }
    if (!canCheckChildWake(parent.goal?.childWait)) return
    setImmediate(() => {
      if (!this.host.isAborted()) void this.wakeParent(parent).catch(() => undefined)
    })
  }

  async recheckOpeningChildren(parent: MissionDocV3): Promise<Reconciliation> {
    // Only retry the inventory, never the confirmed delivery.
    const store = this.host.store.withReadRetry()
    const docs = await store.list().catch(() => undefined)
    if (!docs) return "unavailable"
    const current = docs.find(d => d.id === parent.id)
    if (this.host.isAborted() || !current || !allowsChildAdmission(current) || !this.host.native.sameCoordinator(parent, current)) return "noop"
    const samePass = passID(current) === passID(parent)
    // The inventory may only become readable after new links or passes
    // have been created. Follow the branches present at publication.
    const linked = new Set(parent.nodes.flatMap(node => node.kind === "mission" ? [node.childMissionID] : []))
    const descendants = await store.descendantsOf(parent.id, docs.filter(doc =>
      doc.createdAt <= parent.updatedAt && (doc.parentID !== parent.id || linked.has(doc.id))))
    for (const child of releasedWork(descendants)) {
      if ((activeRun(child)?.startedAt ?? 0) > parent.updatedAt) continue
      // Across a restart only the descendant's own receipts and waits
      // survive. An idle observation alone belongs to the old release.
      if (!samePass && child.autonomy && !child.pendingInstruction && !child.deferredTicks?.length
        && child.autonomy.phase !== "children" && child.autonomy.phase !== "quota") continue
      this.recheckBranch(child)
    }
    return "reconciled"
  }

  recheckInstruction(doc: MissionDocV3, trigger?: Goal.State | "release" | "confirm") {
    const instruction = doc.pendingInstruction
    const activation = typeof trigger === "object" ? trigger : undefined
    if (!instruction || (activation && (activation.status !== "active" || !doc.goal || !matchesArming(activation, doc.goal)))) return
    const mode = trigger === "release" || trigger === "confirm" ? trigger : "recover"
    const check = async (replay?: TreeReplay, deadline?: number, attempt = 0): Promise<InstructionResult> => {
      if (this.host.isAborted()) return
      const result = await this.host.native.restoreInstruction(doc, replay, saved => {
        if (!this.host.isAborted()) this.host.emit(saved, doc)
      }, restore, mode, "retry")
      if (!result || result.confirmed) return
      if (deadline !== undefined && !result.delivered) return "waiting"
      if (result.unconfirmed) return "unconfirmed"
      // The retry and its delivery proof belong to the message, even if
      // this reader unloaded during the receipt write.
      if (result.unavailable && attempt < DEFAULT_RECONCILE_UNAVAILABLE_RETRIES) return "unavailable"
      if (this.host.isAborted()) return result.delivered ? { delivered: result.delivered } : undefined
      const blocked = result.blocked ?? result.unavailable
      if (blocked?.autonomy) {
        const ctx = result.readFailed ? { ...this.host.passContext, ...this.host.native.failedDelivery(doc.id) } : this.host.passContext
        await settleUndeliveredLaunch(ctx, blocked, this.host.now, replay, "blocked")
      }
      if (result.refused) await settleUndeliveredLaunch(this.host.passContext, result.refused, this.host.now, replay)
      if (result.delivered) this.recheckBranch(result.delivered)
    }
    const restore = (replay?: TreeReplay): Promise<void> => withInstructionLock(this.host.store.projectToken, doc.id, instruction,
      (deadline, attempt) => check(replay, deadline, attempt), {
        read: attempt => check(undefined, undefined, attempt), signal: this.host.signal, delay: DEFAULT_RECONCILE_RETRY_DELAY_MS,
        project: this.host.store.projectToken, mission: doc.id, confirm: mode === "confirm",
        takeOver: delivered => {
          if (delivered.id !== doc.id || !this.host.native.sameCoordinator(doc, delivered)
            || activeRun(delivered)?.id !== instruction.runID || delivered.autonomy?.turns !== doc.autonomy?.turns) return false
          this.host.emit(delivered, doc)
          this.recheckBranch(delivered)
          return true
        },
      }, doc.revision)
    // Resume can precede activation. The prompt may await the very signal
    // confirming the queued command, so keep it out of that signal's drain.
    if (!activation && deferForTree(this.host.store.projectToken, doc.id, restore)) return
    setImmediate(() => {
      if (!this.host.isAborted()) void restore().catch(() => undefined)
    })
  }

  /** Descendants can leave Pause only after the parent has accepted its
   * opening. Use the tree's replay token: an opening can itself await Resume. */
  async resumeOpening(doc: MissionDocV3, before: MissionDocV3, replay: TreeReplay) {
    const instruction = doc.pendingInstruction!
    let settled = false
    let delivered: MissionDocV3 | undefined
    const restore = async (deadline?: number, attempt = 0) => {
      if (this.host.isAborted()) return
      const mode = before.status === "running" || before.gracefulPause ? "release" : "recover"
      for (;;) {
        const result = await this.host.native.restoreInstruction(doc, replay, saved => this.host.emit(saved),
          async () => this.recheckInstruction(doc), mode, "rollback")
        if (this.host.isAborted() && !result?.delivered) return
        // Take over the existing publication window while the tree waits.
        // An early read can confirm the opening but cannot shorten the wait.
        if (deadline !== undefined && result && !result.delivered) {
          if (!await sleepWithSignal(deadline - Date.now(), this.host.signal)) return
          deadline = undefined
          continue
        }
        if (result?.unconfirmed || (result?.unavailable && attempt++ < DEFAULT_RECONCILE_UNAVAILABLE_RETRIES)) {
          if (!await sleepWithSignal(DEFAULT_RECONCILE_RETRY_DELAY_MS, this.host.signal)) return
          continue
        }
        if (result?.delivered) {
          delivered = result.delivered
          this.recheckBranch(delivered)
        } else {
          settled = await settleUndeliveredLaunch(this.host.passContext, doc, this.host.now, replay, result?.refused ? undefined : "blocked")
        }
        return
      }
    }
    const rollback = async (store: MissionStoreV3) => {
      const restored = await store.update(doc.id, undefined, cur => {
        if (!this.host.native.sameOpeningTurn(doc, cur)) {
          throw new MissionStoreError("conflict", "Mission pass changed")
        }
        // A requeue can reach the session before Resume loses its reply.
        // Roll back the control state, retaining that new delivery boundary.
        const autonomy = before.autonomy && cur.autonomy && doc.autonomy && cur.autonomy.openingSince !== doc.autonomy.openingSince
          ? { ...before.autonomy, openingSince: cur.autonomy.openingSince } : before.autonomy
        return { ...cur, status: "paused", autonomy, schedules: before.schedules,
          calendarSuspended: before.calendarSuspended, gracefulPause: before.gracefulPause }
      }, "retry")
      if (before.status !== "running") return this.host.emit(restored)
      // The pause is committed even if withdrawing a registration fails.
      let synced = restored
      try { synced = await this.host.native.syncAutomations(restored, undefined, "retry") }
      finally {
        this.host.emit(synced)
        await this.host.syncParentNode(synced, this.host.now(), { committed: true })
      }
    }
    // Pause while the message lock still owns the dispatch. The store
    // carries its boundary into the restored receipt on every pause path.
    let acquired = false
    await withInstructionLock(this.host.store.projectToken, doc.id, instruction, async (deadline, attempt) => {
      acquired = true
      let store = this.host.store
      try { await restore(deadline, attempt) }
      catch (error) {
        // Both point reads may have failed. The exact-key fallback is for rollback only.
        store = this.host.store.forFailedDelivery(doc.id)
        throw error
      } finally {
        if (!delivered && !settled) await rollback(store)
      }
    }, undefined, doc.revision)
    if (!acquired) await rollback(this.host.store)
    if (!delivered) throw new MissionStoreError("conflict", `Mission ${doc.id} could not resume`)
    return delivered
  }

  recheckDeferredTicks(doc: MissionDocV3, options?: WakeStartupOptions) {
    if (this.host.isAborted()) return
    for (const tick of doc.deferredTicks ?? []) {
      const ctx = this.host.scheduleContext(tick.scheduleID)
      void this.host.reconciler.retryReconciliation(() => releaseDeferredTick(ctx, doc.id, tick), {
        retries: options?.maxUnavailableRetries, delay: options?.retryDelayMs,
      }).catch(() => undefined)
    }
  }

  recheckBranch(doc: MissionDocV3, resumedRoot?: string) {
    // Take the tick lock only after releasing the branch's lifecycle lock.
    if (doc.deferredTicks?.length) setImmediate(() => this.recheckDeferredTicks(doc))
    this.recheckInstruction(doc, "release")
    if (doc.status !== "running" || doc.id === resumedRoot) return
    if (doc.autonomy) this.recheckAutonomousPass(doc)
    else this.recheckReleasedPass(doc)
  }

  recheckAutonomousPass(doc: MissionDocV3, rejectedInterrupt = false) {
    if (!doc.autonomy || doc.pendingInstruction) return
    let expected = doc.autonomy
    const check = () => withMissionLifecycleLock<Reconciliation>(this.host.store.projectToken, doc.id, async () => {
      // Check the resolved event owner, but keep the stored pin for delivery and receipt repair.
      const current = rejectedInterrupt
        ? await this.host.store.eventCoordinator({ id: doc.id }, (owner, stored) => this.host.native.sameCoordinator(doc, owner) ? stored : undefined)
        : await this.host.store.get(doc.id, true)
      if (this.host.isAborted() || !current?.autonomy || current.status !== "running" || current.pendingInstruction
        || current.sessionID !== doc.sessionID || activeRun(current)?.id !== activeRun(doc)?.id || isShellPass(current)) return "noop"
      // Release or a peer interruption can observe the provisional turn
      // before a denied admission restores its receipt under this lock.
      const state = current.autonomy
      if (expected.phase === "working" && state.turns + 1 === expected.turns && state.since <= expected.since) expected = state
      if (state.since !== expected.since || state.turns !== expected.turns) return "noop"
      if (expected.phase === "children" && (state.phase !== "children" || !isDeepStrictEqual(state.waiting, expected.waiting))) return "noop"
      if (rejectedInterrupt && (state.phase !== "children" || expected.phase !== "children"
        || !isDeepStrictEqual(state.waiting, expected.waiting))) return "noop"
      const result = await this.host.autonomy.reconcile(current)
      return result === "unavailable" ? result : "noop"
    }, "after-control")
    setImmediate(() => void this.host.reconciler.retryReconciliation(check).catch(() => undefined))
  }

  /** Recheck a released receipt or the exact restart event whose final
   * verification was invalidated before the ancestor move committed. */
  recheckReleasedPass(doc: MissionDocV3, restart?: Goal.State) {
    const wait = doc.goal?.childWait
    if (!restart && wait && !wait.queuedIn && !wait.resumeWindow && wait.resumeAt === undefined) return this.recheckChildWait(doc)
    if (!doc.sessionID || !doc.goal || (!doc.goal.goalID && !doc.goal.blockedRestart && !restart)) return
    const { id, sessionID, goal } = doc
    if (wait ? !canCheckChildWake(wait) : !goal.childResult && !goal.blockedRestart && !restart) return
    const released: ReleasedPass = { wait, restart }
    const check = () => withMissionLifecycleLock<Reconciliation>(this.host.store.projectToken, id, async () => {
      const current = await this.host.store.get(id, true)
      if (this.host.isAborted() || current?.status !== "running" || current.sessionID !== sessionID
        || activeRun(current)?.id !== activeRun(doc)?.id || current.goal?.goalID !== goal.goalID
        || current.goal?.childResult !== goal.childResult
        || !(released.wait ? sameChildWake(released.wait, current.goal?.childWait) : isDeepStrictEqual(current.goal, goal))) return "noop"
      const { result } = await withGoalControl(this.host.store, current, () => this.host.reconciler.reconcileGoalLocked(current, released))
      return result
    }, "after-control")
    setImmediate(() => {
      if (!this.host.isAborted()) void this.host.reconciler.retryReconciliation(check, { attempted: !!restart }).catch(() => undefined)
    })
  }

  async wakeParentLocked(parent: MissionDocV3, retries = DEFAULT_RECONCILE_UNAVAILABLE_RETRIES) {
    const wake = await wakeForChildren(this.host.passContext, parent, this.host.now)
    if (wake.outcome === "restart" && wake.live && canCheckChildWake(wake.mission.goal?.childWait)
      && wake.mission.goal?.goalID === parent.goal?.goalID) {
      const { result, mission } = await withGoalControl(this.host.store, wake.mission, () =>
        this.host.reconciler.applyGoalChangeLocked(wake.mission, wake.live!))
      const latest = mission ?? await this.host.store.get(parent.id, true) ?? wake.mission
      const outcome = result === "unavailable" ? "unavailable" as const
        : result === "reconciled" && !latest.goal?.childWait ? "active" as const : "skipped" as const
      if (outcome === "unavailable" && retries > 0 && canCheckChildWake(latest.goal?.childWait)) {
        void this.retryChildWake(latest, retries - 1).catch(() => undefined)
      }
      return { mission: latest, outcome, emitted: true }
    }
    if (wake.outcome === "unavailable" && retries > 0 && canCheckChildWake(wake.mission.goal?.childWait)) {
      // A refused command may already have saved an activation or a readback window.
      void this.retryChildWake(wake.mission, retries - 1).catch(() => undefined)
    }
    return { ...wake, emitted: false }
  }

  // Release the lifecycle lock and any replay reservation between reads.
  // A report and its tool completion can encounter the same outage.
  async retryChildWake({ id, goal }: MissionDocV3, retries: number) {
    if (!goal || isDeepStrictEqual(this.wakeRetries.get(id), goal)) return
    this.wakeRetries.set(id, goal)
    const ready = await sleepWithSignal(DEFAULT_RECONCILE_RETRY_DELAY_MS, this.host.signal)
    if (this.wakeRetries.get(id) !== goal) return
    this.wakeRetries.delete(id)
    if (ready) await this.wakeParent({ id, goal }, undefined, retries)
  }

  wakeParent(parent: Pick<MissionDocV3, "id" | "goal">, recovery?: TreeReplay, retries?: number): Promise<boolean> {
    const wait = parent.goal?.childWait
    const { projectToken } = this.host.store
    if (this.host.isAborted() || !canCheckChildWake(wait)) return Promise.resolve(false)
    return withMissionLifecycleLock(projectToken, parent.id, async () => {
      const current = await this.host.store.get(parent.id, true)
      if (this.host.isAborted() || !current || current.goal?.goalID !== parent.goal?.goalID
        || !sameChildWake(wait, current.goal?.childWait)) return false
      if (parent.goal?.childResult !== current.goal?.childResult) return false
      const resumed = await this.wakeParentLocked(current, retries)
      if (!resumed.emitted && resumed.mission.revision !== current.revision) this.host.emit(resumed.mission)
      if (resumed.outcome === "active" && resumed.mission.pendingInstruction) this.recheckInstruction(resumed.mission)
      return resumed.outcome === "queued" || resumed.outcome === "active"
    }, { replay: recovery, duringControl: async () => {
      deferForTree(projectToken, parent.id, replay => this.wakeParent(parent, replay, retries))
      return false
    } })
  }

  async interruptChildWait(
    sessionID: string, created: number, handled?: Promise<void>, directory?: string,
    coordinator?: Promise<MissionDocV3 | undefined>,
  ) {
    const event = { projectToken: this.host.store.projectToken, sessionID, created }
    childInterrupts.add(event)
    let rejected: MissionDocV3 | undefined
    try { rejected = await this.persistChildInterrupt(sessionID, created, directory, coordinator) }
    finally {
      // The autonomous handler can be queued behind the very wake being revoked.
      await handled
      childInterrupts.delete(event)
    }
    // The provisional interruption could have suppressed the last link
    // change. Only the original wait may take over after verification fails.
    if (!rejected || this.host.isAborted()) return
    if (rejected.autonomy) return this.recheckAutonomousPass(rejected, true)
    const current = await this.host.store.eventCoordinator({ id: rejected.id })
    if (current?.status !== "running" || !this.host.native.sameCoordinator(rejected, current)
      || passID(current) !== passID(rejected)) return
    if (current.goal?.goalID !== rejected.goal?.goalID || !sameChildWake(rejected.goal?.childWait, current.goal?.childWait)) return
    this.recheckChildWait(current)
  }

  private async persistChildInterrupt(
    sessionID: string, created: number, directory?: string,
    coordinator?: Promise<MissionDocV3 | undefined>,
  ) {
    const owner = await (coordinator ?? this.host.store.eventCoordinator({ sessionID }))
    const wait = owner?.goal?.childWait
    if (!owner || this.host.isAborted() || (!wait && !(directory && owner.autonomy))) return
    if (directory && !await this.host.native.ownsEventSession(sessionID, owner, directory)) return owner
    if (directory && owner.autonomy) {
      await this.host.autonomy.applyEvent(owner, created, "interrupt")
      return
    }
    if (!wait) return
    const parentID = await withMissionLifecycleLock(this.host.store.projectToken, owner.id, async () => {
      const doc = await this.host.store.eventCoordinator({ id: owner.id })
      const current = doc?.goal?.childWait
      if (!doc || this.host.isAborted() || current?.sessionID !== sessionID || current.runID !== wait.runID || current.interrupted
        || activeRun(doc)?.id !== wait.runID || doc.goal?.goalID !== owner.goal?.goalID
        || !this.host.native.sameCoordinator(owner, doc)
        || created < (current.pausedAt ?? current.pauseWindow?.from ?? 0)) return
      this.host.emit(await this.host.store.update(doc.id, undefined, cur => ({
        ...cur, goal: { ...cur.goal!, childWait: { ...current, interrupted: true } },
      }), "retry"))
      return doc.parentID
    }, "after-control")
    if (parentID) await this.recheckAutonomousParent(parentID)
  }

  async recheckAutonomousParent(parentID: string) {
    const parent = await this.host.store.withReadRetry(2).get(parentID)
    if (!parent) return
    if (parent.autonomy) await this.checkAutonomousParent(parent)
    else this.recheckChildWait(parent)
  }

  /** An execution retaining its pre-reload tool table can still commit the
   * result after startup, but only the live Location can dispatch its wake. */
  async recoverChildDelivery(sessionID: string, directory?: string) {
    const id = this.host.deliveryParents.get(sessionID)
    if (!id || this.host.isAborted()) return
    const parent = await this.host.store.get(id, true)
    if (!parent || parent.status !== "running") return
    // Migrated launches can share a session. The current wait, rather
    // than link order, identifies the child whose delivery can be repaired.
    const waiting = parent.autonomy?.phase === "children" ? parent.autonomy.waiting : undefined
    const result = !parent.autonomy && canCheckChildWake(parent.goal?.childWait) ? parent.goal?.childResult : undefined
    const link = parent.nodes.find(n => n.kind === "mission" && n.sessionID === sessionID
      && (waiting ? waiting.includes(n.childMissionID) : n.childMissionID === result))
    if (link?.kind !== "mission") return
    const child = await this.host.store.eventCoordinator({ id: link.childMissionID })
    if (child?.sessionID !== sessionID || child.parentID !== id) return
    if (directory) {
      if (!await this.host.native.ownsEventSession(sessionID, child, directory)) return
      // The native read can outlive a move, a new pass or a different wait.
      const current = await this.host.store.eventCoordinator({ id: child.id })
      const latest = await this.host.store.get(id, true)
      if (this.host.isAborted() || current?.sessionID !== sessionID || current.parentID !== id
        || passID(current) !== passID(child) || !this.host.native.sameCoordinator(child, current)
        || current.coordinatorReportID !== child.coordinatorReportID
        || latest?.status !== "running" || latest.sessionID !== parent.sessionID || activeRun(latest)?.id !== activeRun(parent)?.id
        || !latest.nodes.some(n => n.kind === "mission" && n.id === link.id && n.childMissionID === child.id && n.sessionID === sessionID)) return
      if (parent.autonomy) {
        if (latest.autonomy?.phase !== "children" || latest.autonomy.turns !== parent.autonomy.turns
          || latest.autonomy.since !== parent.autonomy.since || !latest.autonomy.waiting?.includes(child.id)) return
      } else if (latest.goal?.childResult !== child.id || latest.goal.goalID !== parent.goal?.goalID
        || !sameChildWake(parent.goal?.childWait, latest.goal.childWait)) return
    }
    if (child.goal?.issued && !child.goal.openingOnly && child.goal.goalID && !activeRun(child)) {
      await withMissionLifecycleLock(this.host.store.projectToken, child.id, async () => {
        const fresh = await this.host.store.get(child.id)
        if (fresh?.revision === child.revision) await this.host.native.clearGoal(child, child.goal?.goalID)
      }).catch(() => undefined)
    }
    if (parent.autonomy) await this.checkAutonomousParent(parent)
    else await this.wakeParent(parent)
  }
}
