import { isDeepStrictEqual } from "node:util"
import type { Goal } from "@opencode/schema/goal"
import type { Session } from "@opencode/schema/session"
import { type MissionAutonomy, activeRun } from "./autonomy"
import {
  canResumeRestartedWait, confirmChildDelivery, matchesChildWait, pendingChildRepair, wakeForChildren,
} from "./child-wait"
import { beforeArming, confirmsCreation, contradictedReadback, decideGoalRecovery, foreignActiveGoal, lostRestartResume, matchesArming, observedPass, observedPassID, pendingActivation, withoutOwnership } from "./goal-observation"
import { type IdlePublication, type IdleCheck, type IdleResult } from "./idle-publication"
import {
  driftedTerminalChildIDs, isRestartResumable, isRunningShellPass, issuedGoal,
  type MissionNativeBridge, goalSnapshot, reactivatedSchedules, terminalChildLink, terminalSummaryDrift, type DueCaller,
} from "./runtime-helpers"
import {
  deferCoordinatorSignal, idleReads, lifecycleBusy, markGoalControl, readbackRevoked, replayPendingReports, revokeDuringControl,
  withGoalControl, withMissionLifecycleLock,
} from "./runtime-locks"
import {
  isScheduledPass, isShellPass, settleIdlePassLocked,
} from "./runtime-schedule"
import {
  type MissionControlAction, type MissionDocV3,
} from "./schema"
import { MissionAncestorConflict, MissionStoreError, type MissionStoreV3 } from "./store"
export type ReconcileStartupOptions = { readonly missionIDs?: readonly string[]; readonly retryDelayMs?: number; readonly maxUnavailableRetries?: number }

export const DEFAULT_RECONCILE_RETRY_DELAY_MS = 200
export const DEFAULT_RECONCILE_UNAVAILABLE_RETRIES = 2

export type Reconciliation = "reconciled" | "noop" | "unavailable"
export type ReleasedPass = { wait: NonNullable<MissionDocV3["goal"]>["childWait"]; restart?: Goal.State }
export { decideGoalRecovery, type GoalRecoveryDecision } from "./goal-observation"

// A refused command can replace the queued receipt before verification fails.
// Only advance the repair receipt; keep the original pass, goal and result.
function reconcileDelivery(
  delivery: Awaited<ReturnType<typeof wakeForChildren>>, released: ReleasedPass | undefined, settled: "noop" | "reconciled",
): Reconciliation {
  if (delivery.outcome !== "unavailable") return settled
  if (released && delivery.mission.goal?.childWait) {
    released.wait = delivery.mission.goal.childWait
    released.restart = undefined
  }
  return "unavailable"
}

export function sleepWithSignal(ms: number, signal?: AbortSignal): Promise<boolean> {
  if (signal?.aborted) return Promise.resolve(false)
  if (ms <= 0) return Promise.resolve(true)
  return new Promise<boolean>(resolve => {
    const onAbort = () => { clearTimeout(timer); resolve(false) }
    const timer = setTimeout(() => { signal?.removeEventListener("abort", onAbort); resolve(!signal?.aborted) }, ms)
    timer.unref?.()
    signal?.addEventListener("abort", onAbort, { once: true })
  })
}

export interface MissionReconcilerHost {
  readonly store: MissionStoreV3
  readonly native: MissionNativeBridge
  readonly autonomy: MissionAutonomy
  readonly idlePublication: IdlePublication
  readonly armedInThisProcess: Set<string>
  readonly signal?: AbortSignal
  readonly now: () => number
  readonly passContext: Parameters<typeof settleIdlePassLocked>[0]
  isAborted(): boolean
  emit(doc: MissionDocV3, before?: MissionDocV3): void
  trackChildDelivery(doc: MissionDocV3): void
  ensureRootCoordinator(
    doc: MissionDocV3,
    caller?: { scheduleID: string; origin?: string; pending?: DueCaller },
    native?: MissionNativeBridge,
  ): Promise<{ mission: MissionDocV3; moved?: boolean; error?: unknown }>
  ensureCalendarCoordinator(doc: MissionDocV3, status?: MissionDocV3["status"]): Promise<MissionDocV3>
  reconcileCalendarLink(before: MissionDocV3, child: MissionDocV3): Promise<MissionDocV3>
  syncParentNode(child: MissionDocV3, ts: number, options?: {
    committed?: boolean; store?: MissionStoreV3; summary?: string; registered?: boolean; inline?: boolean; reconcileResult?: boolean
  }): Promise<void>
  recheckInstruction(doc: MissionDocV3, trigger?: Goal.State | "release" | "confirm"): void
  recheckDeferredTicks(doc: MissionDocV3, options?: ReconcileStartupOptions): void
  recheckReleasedPass(doc: MissionDocV3, restart?: Goal.State): void
  recheckChildWait(parent: MissionDocV3): void
  recheckAutonomousParent(parentID: string): Promise<void>
  controlMission(
    missionID: string,
    action: MissionControlAction,
    options?: { expectedRevision?: number; graceful?: boolean; deleteSessions?: boolean; deleteManagedSessions?: boolean },
  ): Promise<{ affectedIDs: string[]; mission?: MissionDocV3 }>
}

export class MissionReconciler {
  constructor(private readonly host: MissionReconcilerHost) {}

  private async revokeReadback(id: string, event: Goal.State) {
    const updated = await this.host.store.update(id, undefined, cur => {
      const goalID = contradictedReadback(cur, event)
      if (!goalID || !cur.goal) return cur
      return { ...cur, pendingGoalClear: undefined, goal: withoutOwnership(cur.goal, goalID) }
    }, "retry")
    this.host.emit(updated)
  }

  async handleGoalChanged(sessionID: string, goal: Goal.State | null): Promise<void> {
    if (this.host.isAborted()) return
    // A clear may be the only event. Retry individual reads, never the
    // lifecycle transition or any command it dispatches.
    const store = this.host.store.withReadRetry()
    const owner = await store.findOwnerBySessionID(sessionID)
    if (!owner || owner.node || owner.mission.autonomy || this.host.isAborted()) return
    await withMissionLifecycleLock(store.projectToken, owner.mission.id, async () => {
      const current = await store.get(owner.mission.id)
      if (!current || current.sessionID !== sessionID || observedPassID(current) !== observedPassID(owner.mission)) return
      if (goal && contradictedReadback(current, goal)) return this.revokeReadback(current.id, goal)
      // An absent goal alone cannot confirm a queued command has run.
      if (!goal && current.goal?.armingAt !== undefined) return
      await withGoalControl(store, current, async () => {
        // Other delayed events must match the live identity before retiring a proof.
        const saved = current.goal
        if (saved?.creation && goal && confirmsCreation(current, goal)) {
          await this.recordGoalState(current, goal, goal)
          return
        }
        // A scheduled clear needs the same idle evidence and report priority
        // whether it arrived inside a command or on its own.
        const independent = !saved?.childWait && !saved?.childResult && !saved?.restartPending
        if (!goal && independent && current.status === "running" && isScheduledPass(current)) {
          return this.deferCoordinatorSignal(current, null, true)
        }
        const identity = saved?.goalID ?? saved?.armingID ?? saved?.observedID
        if (independent && identity && goal?.id !== identity) {
          const live = !goal ? await this.readClearGoal(sessionID) : await this.host.native.readGoal(sessionID)
          // A replacement may already have cleared. Its activation still
          // invalidates idle evidence from the preceding execution.
          if (live === "unavailable" || (live && live.id !== goal?.id)) return
          if (!goal) {
            const latest = await store.get(current.id)
            if (this.host.isAborted() || !latest || !this.sameGoalReceipt(current, latest)) return
            return this.publishGoalSignal(latest, null)
          }
        }
        await this.publishGoalSignal(current, goal)
      })
    }, { duringControl: async () => {
      const conflict = goal && contradictedReadback(owner.mission, goal)
      if (goal && conflict) return revokeDuringControl(this.host.store.projectToken, owner.mission.id, conflict,
        () => this.revokeReadback(owner.mission.id, goal))
      this.deferCoordinatorSignal(owner.mission, goal)
    } })
  }

  deferCoordinatorSignal(observed: MissionDocV3, goal?: Goal.State | null, directClear = false) {
    const { id, sessionID } = observed
    if (!sessionID || isShellPass(observed)) return
    if (goal === undefined && (!activeRun(observed) || !isScheduledPass(observed))) return
    deferCoordinatorSignal(this.host.store.projectToken, observed, goal,
      async ({ idle, binding, change }, command, current, dispatch) => {
        if (this.host.isAborted()) return
        if (directClear) binding.directClear = true
        // Bind the first authentic activation before an unavailable or newer
        // live observation can consume the signal. Cleanup verifies live state.
        if (binding.event && pendingActivation(observed)) {
          const latest = await this.host.store.get(id, true)
          if (!current() || this.host.isAborted() || latest?.sessionID !== sessionID
            || observedPassID(latest) !== observedPassID(observed)) return
          // A passive read can bind a different ID while this event is queued.
          if (contradictedReadback(latest, binding.event)) return this.revokeReadback(id, binding.event)
          const closed = !activeRun(latest)
          if (confirmsCreation(latest, binding.event) && issuedGoal(latest, binding.event, "activation")) {
            await this.recordGoalState(latest, binding.event, binding.event)
            if (!closed) this.host.recheckInstruction(latest, binding.event)
          }
          if (closed) return
        }
        if (!change && !idle) return
        const clear = change === "cleared"
        const live = clear ? await this.readClearGoal(sessionID, current) : await this.host.native.readGoal(sessionID)
        if (!current() || this.host.isAborted() || live === "unavailable") return
        if ((command === "pause" || command === "interrupt") && live?.status !== "complete") return
        const doc = await this.host.store.get(id, true)
        if (this.host.isAborted() || !current() || doc?.sessionID !== sessionID
          || observedPassID(doc) !== observedPassID(observed)) return
        const { goalID, activation, cleared } = binding
        if (directClear && !cleared && ((!idle && live) || !this.sameGoalReceipt(observed, doc))) return
        // A final report has already settled the pass. A confirmed clear
        // updates the goal snapshot only, never the outcome.
        if (command === "clear" && !live) {
          if (change === "cleared" && !activeRun(doc) && goalID === doc.goal?.goalID) {
            await this.recordGoalState(doc, null)
          }
          return
        }
        if (doc.status !== "running" || !activeRun(doc)) return
        const evidence = live ?? activation
        const arming = doc.goal?.armingAt !== undefined
        // Idle carries no goal identity. Check its live read against the
        // dispatch too, even when a refusal left the previous receipt in place.
        if (dispatch && !cleared && (evidence ? !matchesArming(evidence, dispatch)
          : doc.goal?.dispatchedAt !== dispatch.armingAt)) return
        if (cleared) {
          if (live || arming || doc.goal?.goalID) return
        } else {
          if (goalID && goalID !== (evidence?.id ?? doc.goal?.goalID)) return
          if (arming ? !evidence : evidence && evidence.id !== doc.goal?.goalID) return
          if (evidence && beforeArming(doc, evidence)) return
        }
        if (command === "clear" && live?.status === "active") return
        // A hook echoed by a refused resume must not dispatch the command again.
        if ((command === "clear" || command === "resume") && isRestartResumable(doc, live)) return
        if (!isScheduledPass(doc)) {
          if (change) await this.applyGoalChangeLocked(doc, live, { activation: binding.event })
          return
        }
        // A direct clear on an independent scheduled root records the cleared
        // snapshot without probing session.time.idle unless an idle hook merged.
        if (binding.directClear && !doc.parentID && !idle && !live) {
          if (!cleared && current("clear") && await this.applyGoalChangeLocked(doc, null, { activation: binding.event }) !== "unavailable") {
            binding.cleared = true
          }
          return
        }
        await this.publishGoalSignal(doc, live, {
          idle, current, binding,
          // A replacement during the session read must neither supply the
          // outcome nor clear the saved receipt.
          confirmClear: live ? undefined : async () => {
            if (await this.readClearGoal(sessionID, current) !== null || !current()) return false
            const latest = await this.host.store.get(id, true)
            return !this.host.isAborted() && !!latest && this.sameGoalReceipt(doc, latest)
          },
        })
      })
  }

  private sameGoalReceipt(before: MissionDocV3, after: MissionDocV3) {
    return this.host.native.sameCoordinator(before, after) && before.status === after.status
      && observedPassID(before) === observedPassID(after) && isDeepStrictEqual(before.goal, after.goal)
  }

  private async readClearGoal(sessionID: string, current: () => boolean = () => true) {
    const live = await this.host.native.readGoal(sessionID)
    if (live === "unavailable" && current() && !this.host.isAborted()) return this.host.native.readGoal(sessionID)
    return live
  }

  /** A pause can be the only indication that a scheduled execution ended.
   * Settlement publishes its own link and wake. Only a non-closing change
   * needs a separate recheck of the autonomous parent's wait. */
  private async publishGoalSignal(doc: MissionDocV3, goal: Goal.State | null, deferred?: {
    idle: boolean; current: (check?: "activity" | "clear") => boolean; confirmClear?: () => Promise<boolean>
    binding: { activation?: Goal.State; event?: Goal.State; cleared?: boolean }
  }) {
    const activation = deferred ? deferred.binding.event : goal?.status === "active" ? goal : undefined
    let parentID: string | undefined
    const apply = () => this.applyGoalChangeLocked(doc, goal, { activation, notifyParent: id => { parentID = id } })
    if (!deferred || goal) {
      const resumed = await apply()
      if (!deferred && resumed === "unavailable" && goal && isRestartResumable(doc, goal)) this.host.recheckReleasedPass(doc, goal)
      if (resumed !== "noop" || this.host.isAborted()) return
    }
    const checkEnd = isScheduledPass(doc) && (goal?.status === "paused" || (parentID && !doc.goal?.childWait))
    if (deferred || checkEnd) {
      const latest = deferred && !goal ? doc : await this.host.store.get(doc.id, true)
      if (!latest || (deferred && !deferred.current("activity"))) return
      let confirmed = true
      const settled = await this.settleIdlePass(latest, deferred && {
        goal, idle: deferred.idle, current: () => confirmed && deferred.current(), activatedAt: deferred.binding.activation?.updatedAt,
        recordClear: goal || deferred.binding.cleared ? undefined : async () => {
          if (deferred.confirmClear) confirmed = await deferred.confirmClear()
          if (confirmed && deferred.current("clear") && await apply() !== "unavailable") deferred.binding.cleared = true
        },
      })
      if (settled || !confirmed || (deferred && !deferred.current())) return
    }
    if (parentID) await this.host.recheckAutonomousParent(parentID)
  }

  async settleIdlePass(mission: MissionDocV3, observation?: Parameters<typeof settleIdlePassLocked>[3]): Promise<boolean> {
    const settled = await settleIdlePassLocked({ ...this.host.passContext, store: this.host.store.withReadRetry() }, mission, this.host.now(), observation)
    if (settled) this.host.armedInThisProcess.delete(settled.id)
    return settled !== undefined
  }

  confirmIdle(check: IdleCheck): Promise<IdleResult> {
    const { id, matches, current } = check
    return withMissionLifecycleLock<IdleResult>(this.host.store.projectToken, id, async () => {
      if (!current()) return "done"
      const mission = await this.host.store.get(id, true)
      if (!current() || !mission || !matches(mission)) return "done"
      if (mission.autonomy) {
        if (mission.pendingInstruction || isShellPass(mission)) return "done"
        // A cooldown waits for availability, even if the busy execution
        // predates the opening or follows an earlier background wait.
        if (mission.autonomy.phase !== "quota" && (mission.autonomy.backgroundAt !== undefined
          || this.host.native.openingStart(mission, check.busyAt) > check.busyAt)) return "done"
        return this.host.autonomy.confirmIdle(mission, check.busyAt, current)
      }
      if (!isScheduledPass(mission)) return "done"
      idleReads.set(`${this.host.store.projectToken}:${id}`, check)
      // Native reads may await reports. Replay those before committing an
      // implicit outcome. A replayed notice can itself start another execution,
      // so discard that sample and use the bounded read retry.
      const { result, mission: replayed } = await withGoalControl(this.host.store, mission, () => this.readIdleConfirmation(check, mission))
      if (typeof result === "string") return result
      if (replayed) return matches(replayed) ? "unavailable" : "done"
      const latest = await this.host.store.get(id, true)
      if (check.renewed) return "pending"
      if (current() && latest && matches(latest)) {
        await this.settleIdlePass(latest, {
          ...result, idle: false, current,
          outcome: result.outcome ?? ((check.abnormalAt ?? -1) >= check.busyAt ? "failed" : undefined),
        })
      }
      return "done"
    }, "after-control").finally(() => {
      const key = `${this.host.store.projectToken}:${id}`
      if (idleReads.get(key) === check) idleReads.delete(key)
    }).catch(error => {
      // Lost exclusivity invalidates the observation even if that claim
      // disappears before the next terminal event.
      if (error instanceof MissionStoreError && error.code === "conflict") return "done"
      throw error
    })
  }

  private async readIdleConfirmation(check: IdleCheck, mission: MissionDocV3): Promise<
    IdleResult | { goal: Goal.State | null; confirmedIdleAt: number; outcome?: Session.Info["outcome"] }
  > {
    const { sessionID, current, renewed } = check
    check.renewed = false
    // Session and goal are separate native reads. Verify a closing
    // observation twice: either may have changed while reading the other.
    for (const verify of [false, true]) {
      const activity = await this.host.native.sessionActivity(sessionID, mission)
      if (activity === "unavailable") {
        check.renewed ||= !verify && renewed
        return "unavailable"
      }
      if (!current()) return "done"
      if (check.renewed) return "pending"
      // Only a new hook can bind this pass to a later native execution.
      if (!verify && renewed && activity.busyAt !== undefined && activity.busyAt > check.busyAt) {
        await this.host.store.assertCoordinator(mission)
        if (!current() || check.renewed) return "pending"
        check.busyAt = activity.busyAt
      }
      if (activity.busyAt !== check.busyAt) return "done"
      const goal = await this.host.native.readGoal(sessionID)
      if (goal === "unavailable") return "unavailable"
      if (!current() || (goal && (goal.status === "active" || goal.id !== check.goalID))) return "done"
      if (check.renewed || activity.busy || activity.idleAt === undefined) return "pending"
      if (verify) return { goal, confirmedIdleAt: activity.idleAt, outcome: activity.outcome }
    }
    return "done"
  }

  /** Startup and restart events can both lose admission before dispatch.
   * Bind the deferred command to the native pause or the still unseen arm. */
  private async rememberBlockedRestart(mission: MissionDocV3, live: Goal.State | null) {
    const run = activeRun(mission)
    const saved = mission.goal
    if (!mission.sessionID || run?.status !== "running" || !saved || saved.childWait || saved.childResult) return
    const pass = { sessionID: mission.sessionID, runID: run.id }
    let blockedRestart: NonNullable<typeof saved.blockedRestart>
    if (live === null) {
      if (saved.goalID || !saved.armingObjective || saved.armingAt === undefined
        || saved.armingAt !== saved.dispatchedAt || saved.armingAt < run.startedAt) return
      blockedRestart = { ...pass, armingAt: saved.armingAt, armingObjective: saved.armingObjective }
    } else {
      if (live.status !== "paused" || (saved.goalID ? saved.goalID !== live.id : !issuedGoal(mission, live))) return
      blockedRestart = { ...pass, boot: live.boot, pausedAt: live.updatedAt }
    }
    if (isDeepStrictEqual(saved.blockedRestart, blockedRestart)) return
    let changed = false
    const updated = await this.host.store.update(mission.id, undefined, cur => {
      if (cur.status !== "running" || cur.sessionID !== mission.sessionID || activeRun(cur)?.id !== run.id
        || !cur.goal || !isDeepStrictEqual(cur.goal, saved)) return cur
      changed = true
      const confirmed = live && !saved.goalID ? { ...goalSnapshot(cur, live, this.host.now()), dispatchedAt: saved.dispatchedAt } : cur.goal
      return { ...cur, goal: { ...confirmed, blockedRestart } }
    }, "retry")
    if (changed) this.host.emit(updated)
  }

  private async recoverArm(mission: MissionDocV3, live: Goal.State | null) {
    if (!mission.sessionID) return
    try {
      await this.host.store.assertCoordinator(mission, "activate")
    } catch (error) {
      if (!(error instanceof MissionAncestorConflict) || error.stopping) throw error
      await this.rememberBlockedRestart(mission, live)
      return
    }
    const saved = mission.goal
    if ((saved?.childWait || saved?.childResult || saved?.restartPending || saved?.blockedRestart)
      && await this.host.native.sessionActivity(mission.sessionID, mission) === "unavailable") return "unavailable"
    const result = await this.host.native.armGoal(mission, live, { boot: live?.status === "paused" ? live.boot : undefined })
    if (this.host.isAborted() || result.verification === "changed") return
    if (result.verification === "blocked") {
      await this.rememberBlockedRestart(mission, live)
      return
    }
    return result.verification === "unavailable" ? result.verification : result
  }

  async applyGoalChangeLocked(
    mission: MissionDocV3,
    goal: Goal.State | null,
    { activation, released, notifyParent = id => this.host.recheckAutonomousParent(id) }: {
      activation?: Goal.State; released?: ReleasedPass; notifyParent?: (id: string) => void | Promise<void>
    } = {},
  ): Promise<Reconciliation> {
    const { id: missionID, sessionID } = mission
    if (!sessionID || this.host.isAborted()) return "noop"
    const unrelated = beforeArming(mission, goal) || (goal?.status === "active" && foreignActiveGoal(mission, goal))
    if (unrelated && !(mission.goal?.childWait && goal?.id !== mission.goal.goalID)) {
      if (mission.status === "running" && activeRun(mission) && !isShellPass(mission) && mission.goal?.goalID && goal?.status === "active" && goal.id !== mission.goal.goalID) {
        this.host.idlePublication.cancel(sessionID, missionID)
        const updated = await this.host.native.noteForeignActivation(mission, goal)
        if (updated) this.host.emit(updated)
      }
      return "noop"
    }
    if (mission.goal?.childWait || mission.goal?.childResult || mission.goal?.restartPending) {
      // Retain the delivery fence on a clear, another pause or a replacement.
      // Otherwise a late child would send a normal queued prompt into that session.
      const wait = mission.goal.childWait
      let current = await this.host.native.readGoal(sessionID)
      if (current === "unavailable" && wait && !wait.interrupted && !released && !isRestartResumable(mission, goal)) {
        // A manual change may be the only event. Repeat just the read, then
        // fence its result against the same pass and native pause receipt.
        current = await this.host.native.readGoal(sessionID)
        const latest = await this.host.store.get(missionID, true)
        if (this.host.isAborted() || latest?.sessionID !== sessionID || latest.status !== "running"
          || activeRun(latest)?.id !== activeRun(mission)?.id || !isDeepStrictEqual(latest.goal, mission.goal)) return "noop"
      }
      if (current === "unavailable") return current
      // Only a live read can revoke a wait. Never adopt the status or
      // identity of a replacement Goal; keep the fence against late reports.
      const replaced = current?.id !== mission.goal.goalID
      if (wait && !wait.interrupted && (current === null || replaced || (current.status === "paused"
        && current.reason === "Paused by the user"
        && current.updatedAt > (wait.pausedAt ?? wait.pauseWindow?.to ?? (wait.resumeWindow || wait.resumeAt !== undefined ? -Infinity : Infinity))))) {
        let changed = false
        const updated = await this.host.store.update(mission.id, undefined, cur => {
          if (cur.status !== "running" || cur.sessionID !== sessionID || activeRun(cur)?.id !== activeRun(mission)?.id
            || !cur.goal || !isDeepStrictEqual(cur.goal.childWait, wait)) return cur
          changed = true
          return { ...cur, goal: { ...cur.goal, status: replaced ? undefined : current?.status, childWait: { ...wait, interrupted: true } } }
        }, "retry")
        if (changed) this.host.emit(updated)
        if (changed && mission.parentID) await notifyParent(mission.parentID)
        return "noop"
      }
      if (beforeArming(mission, current)) return "noop"
      if (mission.goal.childResult && isRestartResumable(mission, current) && replaced) return "noop"
      if (wait && (current?.status !== "active" || current.id !== mission.goal.goalID)
        && !await canResumeRestartedWait(this.host.passContext, mission, current)) return "noop"
      if (pendingChildRepair(mission, current)) {
        const repaired = await wakeForChildren(this.host.passContext, mission, this.host.now)
        if (repaired.mission.revision !== mission.revision) this.host.emit(repaired.mission)
        return reconcileDelivery(repaired, released, "noop")
      }
      goal = current
    }
    if (goal && !isShellPass(mission) && isRestartResumable(mission, goal)) {
      const paused = goal
      const { result: outcome } = await withGoalControl<Reconciliation>(this.host.store, mission, async () => {
        // Hooks echoed during verification must leave retries to the startup
        // budget. Dispatch supplies the arming proof after the last live read.
        markGoalControl(this.host.store.projectToken, mission.id, "resume")
        const result = await this.recoverArm(mission, paused)
        if (!result || result === "unavailable") return result ?? "noop"
        if (result.refusedWake) {
          const { from, to, active } = result.refusedWake
          const restart = { boot: paused.boot, pausedAt: paused.updatedAt }
          const delivery = await confirmChildDelivery(this.host.passContext, mission, this.host.now, active, { from, to, restart })
          this.host.emit(delivery.mission)
          return reconcileDelivery(delivery, released, "reconciled")
        }
        if (result.changed) this.host.emit(result.mission)
        // A refusal leaves the native pause in place. Keep its exact receipt
        // for the next tick without charging another restart attempt.
        else if (lostRestartResume(mission, paused) || (mission.goal?.childResult && mission.goal.goalID === paused.id)) {
          if (mission.goal?.status !== "paused") {
            let changed = false
            const updated = await this.host.store.update(mission.id, undefined, cur => {
              if (cur.status !== "running" || cur.sessionID !== sessionID || activeRun(cur)?.id !== activeRun(mission)?.id
                || !cur.goal || cur.goal.goalID !== paused.id) return cur
              changed = true
              return { ...cur, goal: { ...cur.goal, status: "paused", updatedAt: this.host.now() } }
            }, "retry")
            if (changed) this.host.emit(updated)
          }
        } else if (!mission.goal?.childWait) await this.recordGoalState(mission, paused, activation, notifyParent)
        if (result.armed && result.mission.pendingInstruction) this.host.recheckInstruction(result.mission)
        return result.armed ? "reconciled" : "noop"
      })
      return outcome
    }
    await this.recordGoalState(mission, goal, activation, notifyParent)
    if (goal) this.host.recheckInstruction(mission, goal)
    return "noop"
  }

  private async recordGoalState(
    mission: MissionDocV3, goal: Goal.State | null, activation?: Goal.State,
    notifyParent: (id: string) => void | Promise<void> = id => this.host.recheckAutonomousParent(id),
  ) {
    if (goal?.status === "active" && !activation && mission.goal?.armingObjective && !mission.goal.armingID) {
      const observed = await this.host.native.observeActivation(mission, goal)
      if (observed.changed) this.host.emit(observed.mission)
      return
    }
    const activatedAt = Math.max(mission.goal?.activatedAt ?? 0, activation?.updatedAt ?? 0, goal?.status === "active" ? goal.updatedAt : 0) || undefined
    if (
      mission.goal
      && !mission.goal.childWait
      && !(mission.goal.childResult && goal?.status !== "active")
      && mission.goal.armingAt === undefined && !mission.goal.creation
      && mission.goal.activatedAt === activatedAt
      && mission.goal.goalID === goal?.id
      && mission.goal.status === goal?.status
    ) {
      return
    }
    if (this.host.isAborted()) return
    let changed = false
    const updated = await this.host.store.withReadRetry().update(mission.id, undefined, cur => {
      if (cur.autonomy || cur.sessionID !== mission.sessionID || observedPassID(cur) !== observedPassID(mission)) return cur
      changed = true
      const nextActivatedAt = Math.max(cur.goal?.activatedAt ?? 0, activation?.updatedAt ?? 0, goal?.status === "active" ? goal.updatedAt : 0) || undefined
      // A delayed activation may be the first native identity after a lost readback.
      const newlyBound = activation && confirmsCreation(cur, activation) && issuedGoal(cur, activation, "activation")
      if (newlyBound && cur.goal && readbackRevoked(this.host.store.projectToken, cur.id, activation.id)) {
        return { ...cur, pendingGoalClear: undefined, goal: withoutOwnership(cur.goal, activation.id) }
      }
      // A late creation event confirms identity, not a transition out of a
      // more recent pause, nor the completion of a subsequent resume.
      const snapshot = newlyBound && cur.goal?.creation
        ? { ...cur.goal, creation: undefined, openingOnly: undefined, issued: true }
        : goalSnapshot(cur, goal, this.host.now(), activation)
      const pass = observedPass(cur)
      const reported = cur.reportedRunID && cur.reportedRunID === pass?.id
      const settled = reported || (cur.goal?.creation?.release && pass?.status === "failed")
      return {
        ...cur, goal: { ...snapshot, dispatchedAt: cur.goal?.dispatchedAt, activatedAt: nextActivatedAt },
        ...(settled && newlyBound && cur.sessionID && snapshot.issued && !snapshot.openingOnly && goal
          ? { pendingGoalClear: { sessionID: cur.sessionID, goalID: goal.id } } : {}),
      }
    })
    if (!changed) return
    if (updated.pendingGoalClear && "goalID" in updated.pendingGoalClear
      && !isDeepStrictEqual(updated.pendingGoalClear, mission.pendingGoalClear)) {
      // The first proof after closure is also the first safe opportunity to
      // release the goal. Keep the receipt on failure for normal recovery.
      const repaired = await this.reconcileGoalClear(updated).catch(() => undefined)
      if (repaired) return
    }
    this.host.emit(updated)
    if (updated.parentID && goal?.status !== "active") await notifyParent(updated.parentID)
  }

  private async reconcileGoalClear(doc: MissionDocV3) {
    const { current } = await this.host.store.assertCoordinator(doc)
    if (!isDeepStrictEqual(current.pendingGoalClear, doc.pendingGoalClear)) return
    const repaired = await this.host.native.finishGoalClear(current).catch(() => undefined)
    if (repaired) this.host.emit(repaired)
    return repaired
  }

  async retryReconciliation(
    check: () => Promise<Reconciliation>,
    { retries = DEFAULT_RECONCILE_UNAVAILABLE_RETRIES, delay = DEFAULT_RECONCILE_RETRY_DELAY_MS, attempted = false } = {},
  ) {
    let result = attempted ? "unavailable" : await check()
    while (result === "unavailable" && retries-- > 0) {
      if (!await sleepWithSignal(delay, this.host.signal)) return
      result = await check()
    }
  }

  /**
   * Reconciles stored Missions (all stored Missions by default) until aborted.
   * Each Mission is isolated and reconciled under `withMissionLifecycleLock`, with bounded retries
   * when storage listing or `opencode.goal` RPC is transiently unavailable during startup.
   */
  async reconcileStartup(options: ReconcileStartupOptions = {}): Promise<number> {
    const retryDelayMs = options.retryDelayMs ?? DEFAULT_RECONCILE_RETRY_DELAY_MS
    const maxUnavailableRetries = options.maxUnavailableRetries ?? DEFAULT_RECONCILE_UNAVAILABLE_RETRIES

    let pending: readonly string[] = []
    let drifted = new Set<string>()
    for (let attempt = 0; attempt <= 1; attempt++) {
      if (this.host.isAborted()) return 0
      try {
        const { ids, waiting, docs } = await this.host.store.startupInventory(options.missionIDs)
        pending = ids
        drifted = driftedTerminalChildIDs(docs)
        for (const doc of waiting) this.host.trackChildDelivery(doc)
        break
      } catch {
        if (attempt === 1 || !(await sleepWithSignal(retryDelayMs, this.host.signal))) return 0
      }
    }

    let reconciled = 0
    const queued: Promise<void>[] = []
    const reconcile = async (id: string) => {
      try {
        const checkTerminalLink = options.missionIDs !== undefined || drifted.has(id)
        const { result: outcome, mission } = await withMissionLifecycleLock(this.host.store.projectToken, id, () => this.reconcileMissionLocked(id, checkTerminalLink))
        if (mission?.status === "running" && mission.autonomy?.phase === "budget") {
          await this.host.controlMission(id, "pause", { expectedRevision: mission.revision })
        }
        if (mission?.deferredTicks?.length && outcome !== "unavailable") this.host.recheckDeferredTicks(mission, options)
        if (outcome === "reconciled") reconciled++
        return outcome
      } catch {
        // Isolate per-Mission failures so remaining Missions still reconcile.
        return "noop"
      }
    }
    // A peer can hold this queue through a native command. Keep both the
    // first wake and the bounded retries of unrelated Missions independent.
    for (let pass = 0; pass <= maxUnavailableRetries && pending.length > 0; pass++) {
      if (pass > 0 && !(await sleepWithSignal(retryDelayMs, this.host.signal))) break
      const unavailable: string[] = []
      for (const id of pending) {
        if (this.host.isAborted()) return reconciled
        if (lifecycleBusy(this.host.store.projectToken, id)) {
          queued.push(this.retryReconciliation(() => reconcile(id), { retries: maxUnavailableRetries - pass, delay: retryDelayMs }))
        } else if (await reconcile(id) === "unavailable") unavailable.push(id)
      }
      pending = unavailable
    }
    await Promise.all(queued)
    return reconciled
  }

  private async reconcileMissionLocked(missionID: string, checkTerminalLink = false): Promise<{ result: Reconciliation; mission?: MissionDocV3 }> {
    if (this.host.isAborted()) return { result: "noop" }
    let doc = await this.host.store.get(missionID, true).catch(() => "unavailable" as const)
    if (doc === "unavailable") return { result: "unavailable" }
    if (!doc || this.host.isAborted()) return { result: "noop" }
    doc = await this.host.autonomy.recoverUsage(doc)
    if (doc.status === "running" && doc.autonomy?.phase === "budget") return { result: "reconciled", mission: doc }
    const cleanup = doc.pendingGoalClear
    if (cleanup) {
      const repaired = await this.reconcileGoalClear(doc)
      if (!repaired) return { result: "unavailable" }
      if (repaired.status !== "idle") return { result: "reconciled", mission: repaired }
      doc = repaired
    }
    if (isShellPass(doc) && !isRunningShellPass(doc)) {
      await this.failOrphanedShell(doc, false)
      return { result: "reconciled" }
    }
    const calendar = await this.host.ensureCalendarCoordinator(doc)
    // Let a pending one-shot move its own coordinator. Its only tick may already be in flight.
    const pending = calendar.status === "idle" && calendar.schedules.some(s =>
      s.enabled && s.trigger.type === "at" && s.lastTickAt === undefined)
    const synced = await this.host.native.reconcileAutomations(pending ? calendar : (await this.host.ensureRootCoordinator(calendar)).mission)
    let current = await this.host.reconcileCalendarLink(doc, synced)
    if (current.revision !== doc.revision) this.host.emit(current)
    // A peer may have created the receipt after our startup inventory.
    else if (current.goal?.childWait || current.autonomy?.phase === "children") this.host.trackChildDelivery(current)
    let repairedTerminal = false
    const repairLink = checkTerminalLink && !!current.parentID && !!terminalChildLink(current)
    if (repairLink || terminalSummaryDrift(current) !== undefined) {
      const repaired = await this.host.store.repairTerminal(current.id, current.revision, repairLink)
        .catch(error => (error instanceof MissionStoreError ? undefined : "unavailable" as const))
      if (repaired === "unavailable") return { result: "unavailable" }
      if (repaired?.changed.length) {
        repairedTerminal = true
        current = repaired.mission ?? current
        for (const changed of repaired.changed) this.host.emit(changed)
        if (repaired.wokeParent) {
          if (repaired.wokeParent.autonomy) await this.host.recheckAutonomousParent(repaired.wokeParent.id)
          else this.host.recheckChildWait(repaired.wokeParent)
        }
      }
    }
    if (cleanup) return { result: "reconciled", mission: current }
    if (this.host.isAborted() || isShellPass(current)) return { result: repairedTerminal ? "reconciled" : "noop" }
    if (current.autonomy) {
      if (current.status === "running" && current.pendingInstruction && current.autonomy.phase !== "quota") {
        this.host.autonomy.track(current)
        this.host.recheckInstruction(current)
        return { result: "noop", mission: current }
      }
      const result = await this.host.autonomy.reconcile(current)
      return { result: result === "unavailable" ? result : repairedTerminal ? "reconciled" : "noop", mission: current }
    }

    // The very first read can await a report or idle hook in another Location.
    // Keep the reservation through verification, dispatch and its receipt.
    const { result } = await withGoalControl(this.host.store, current, () => this.reconcileGoalLocked(current))
    return { result: result === "noop" && repairedTerminal ? "reconciled" : result, mission: current }
  }

  async reconcileGoalLocked(current: MissionDocV3, released?: ReleasedPass): Promise<Reconciliation> {
    // A scheduled pass that ended while the server was down closes instead of being re-armed.
    if (!released && await this.settleIdlePass(current)) return "reconciled"
    if (current.status === "running" && current.sessionID) {
      const live = await this.host.native.readGoal(current.sessionID)
      if (this.host.isAborted()) return "noop"
      if (live === "unavailable") return "unavailable"
      const blocked = current.goal?.blockedRestart
      const unseen = blocked && "armingAt" in blocked
      if (released?.restart) {
        if (!isDeepStrictEqual(live, released.restart) || !live || live.rounds >= live.maxRounds
          || (current.goal?.goalID ? current.goal.goalID !== live.id : !issuedGoal(current, live))) return "noop"
      } else if (released) {
        if (blocked && (blocked.sessionID !== current.sessionID || blocked.runID !== activeRun(current)?.id)) return "noop"
        if (unseen) {
          if (live !== null || blocked.armingAt !== current.goal?.armingAt
            || blocked.armingObjective !== current.goal.armingObjective) return "noop"
        } else {
          if (!live || live.id !== current.goal?.goalID || live.rounds >= live.maxRounds
            || !(matchesChildWait(current, live) || pendingChildRepair(current, live) || isRestartResumable(current, live))) return "noop"
          if (blocked && (blocked.boot !== live.boot || blocked.pausedAt !== live.updatedAt)) return "noop"
        }
      }
      if (current.goal?.childWait) {
        if (!matchesChildWait(current, live) && !pendingChildRepair(current, live)) {
          return this.applyGoalChangeLocked(current, live, { released })
        }
        const resumed = await wakeForChildren(this.host.passContext, current, this.host.now)
        if (resumed.mission.revision !== current.revision) this.host.emit(resumed.mission)
        if (resumed.outcome === "active" && resumed.mission.pendingInstruction) this.host.recheckInstruction(resumed.mission)
        return reconcileDelivery(resumed, released, resumed.outcome === "skipped" ? "noop" : "reconciled")
      }
      if (live === null || live.status === "complete") {
        // A final report accepted during readGoal settles before re-arming or profile switches.
        const pending = replayPendingReports(this.host.store, current, "wake")
        if (pending && !(await pending).samePass) return "reconciled"
        const action = decideGoalRecovery({
          armedInThisProcess: this.host.armedInThisProcess.has(current.id), released: Boolean(released),
          unseenBlockedRestart: Boolean(unseen), scheduled: isScheduledPass(current), boundGoalID: current.goal?.goalID, live,
        })
        if (action === "skip") return "noop"
        if (action !== "arm" && await this.settleIdlePass(current, { goal: live, idle: false })) return "reconciled"
        if (action === "settle-or-skip") return "noop"
        const result = await this.recoverArm(current, live)
        if (!result || result === "unavailable") return result ?? "noop"
        if (result.changed) this.host.emit(result.mission)
        if (result.armed && result.mission.status === "running") {
          this.host.armedInThisProcess.add(current.id)
          return "reconciled"
        }
        return "noop"
      }
      if (live.status === "paused") return this.applyGoalChangeLocked(current, live, { released })
      // A final report accepted during the read owns settlement before a
      // passive snapshot can retire the still-unidentified dispatch.
      const pending = replayPendingReports(this.host.store, current, "wake")
      if (pending && !(await pending).samePass) return "reconciled"
      const synced = await this.host.native.armGoal(current, live)
      if (synced.changed) this.host.emit(synced.mission)
      if (synced.mission.pendingInstruction) this.host.recheckInstruction(synced.mission)
      return "noop"
    }

    if (current.status === "idle" && current.sessionID) {
      const live = await this.host.native.readGoal(current.sessionID)
      if (this.host.isAborted()) return "noop"
      if (live === "unavailable") return "unavailable"
      if (live !== null && live.status !== "complete" && issuedGoal(current, live)) {
        await this.host.store.assertCoordinator(current)
        const { result: cleared } = await this.host.native.clearGoalCommand(current, live.id)
        if (cleared === "unavailable") return cleared
        return cleared === true ? "reconciled" : "noop"
      }
    }
    return "noop"
  }

  /** After a restart a shell result is unknown. Only a new scheduled pass may run its command again. */
  async failOrphanedShell(mission: MissionDocV3, resume: boolean): Promise<void> {
    const inventory = resume ? await this.host.native.requireScheduleInventory(mission) : undefined
    const ts = this.host.now()
    const id = mission.runs.at(-1)!.id
    const settled = await this.host.store.update(mission.id, undefined, cur => {
      if (cur.sessionID !== mission.sessionID || cur.runs.at(-1)?.id !== id || !isShellPass(cur) || isRunningShellPass(cur)) {
        throw new MissionStoreError("conflict", "Mission pass changed")
      }
      return {
        ...cur,
        status: !resume && cur.status === "paused" ? "paused" : cur.schedules.some(s => s.enabled) ? "idle" : "failed",
        runs: cur.runs.map(r => r.id === id ? { ...r, status: "failed", endedAt: ts } : r),
        schedules: (inventory ? reactivatedSchedules(cur, inventory) : cur.schedules)
          .map(s => s.lastRunID === id ? { ...s, lastOutcome: "failed" } : s),
      }
    }, "retry")
    const closed = await this.host.native.syncAutomations(settled, inventory)
    await this.host.syncParentNode({ ...closed, status: "failed" }, ts)
    this.host.emit(closed)
  }
}
