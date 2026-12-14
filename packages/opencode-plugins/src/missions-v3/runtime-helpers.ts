import { setImmediate } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Automation } from "@opencode/schema/automation"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { DateTime, Effect, Predicate, Scheduler } from "effect"
import { activeRun, canSettleOpening, coordinatorView, deliveryOwner, newPass, pendingText, renewedBackgroundAt, sameDeliveryOwner, type DeliveryOwner } from "./autonomy"
import {
  beforeArming, confirmsCreation, currentDispatch, goalReadback, inheritedPause, lostRestartResume, matchesArming, matchesDispatch,
  MISSION_GOAL_RESTART_REASON, pendingActivation, queueID, unconfirmedDispatch, withoutOwnership, type GoalArming,
} from "./goal-observation"
import { OpeningBrief } from "./opening-brief"
import { takeRegistrationDeadlines, type Withdrawals } from "./registration-batches"
import {
  buildGoalObjective, buildOpeningPrompt, coordinatorMarkerID, executionCreateFields, MISSION_MAX_RESTART_RESUMES,
} from "./runtime-format"
import { hubSlot } from "./runtime-hub"
import {
  childInterrupts, childWakeCheck, commandActivation, confirmGoalActivation, deferForTree, idleReads, markGoalControl, nextObservation, pendingPrompts,
  openingReadKey, openingReads, readbackRevoked, releaseOpeningRead, replayPendingReports, withGoalControl, withMissionLifecycleLock,
  type OpeningIdle, type OpeningRead, type TreeReplay,
} from "./runtime-locks"
import {
  matchesRule, oneShotDeadline, ownedScheduleID, registrationDeadline, sameSchedule,
  type CalendarPlan,
} from "./schedule-rules"
import { MissionScheduleSync } from "./schedule-sync"
import {
  ownedByProject,
  stableToken,
  type Autonomy,
  type MissionDocV3,
  type MissionExecutionV3,
  type MissionScheduleV3,
} from "./schema"
import { MissionAncestorConflict, MissionStoreError, openingDispatches, type MissionStoreV3 } from "./store"

export * from "./runtime-format"
export {
  oneShotDeadline, isRunningShellPass, lastPassOutcome, dueCallers, firstLaunchStatus,
  matchesRegistrationName, newScheduleGeneration, reactivatedSchedules, type DueCaller,
} from "./schedule-rules"


type BeginPass = (runID: string | undefined, now: number, tokenBudget?: number) => Autonomy
// Positive proof can outlive the Location while storage is unavailable.
type OpeningAck = DeliveryOwner & Pick<MissionDocV3, "pendingInstruction" | "revision"> & {
  at?: number; created?: number; idle?: OpeningIdle; waitSince?: number
}
const acknowledgements = hubSlot("helpers.openingAcknowledgements", () => new Map<string, OpeningAck>())

const createGoalRpc = (ctx: Plugin.Context) => ctx.rpc(Goal.Definition)

export function isRestartResumable(mission: MissionDocV3, goal: Goal.State | null): boolean {
  if (mission.status !== "running" || goal?.status !== "paused" || goal.reason !== MISSION_GOAL_RESTART_REASON) return false
  const coordinator = coordinatorView(mission)
  return !beforeArming(coordinator, goal)
    && (mission.goal?.restartResumes ?? 0) < MISSION_MAX_RESTART_RESUMES
    && (mission.goal?.lastResumedBoot !== goal.boot || lostRestartResume(coordinator, goal))
}

export interface ArmGoalResult {
  readonly mission: MissionDocV3
  readonly armed: boolean
  readonly changed: boolean
  readonly observedGoalID?: string
  readonly cleanupGoal?: Goal.State
  readonly verification?: "changed" | "blocked" | "unavailable"
  readonly profileUnavailable?: boolean
  readonly refusedWake?: { from: number; to: number; active?: Goal.State }
}

/** Observing or resuming an existing goal grants no ownership. */
export function issuedGoal(mission: MissionDocV3, goal: Goal.State, evidence?: "activation" | "cleanup") {
  const { goal: saved, pendingGoalClear: pending } = mission
  if (!saved || mission.autonomy) return false
  // A replay can pin the command's ID before the first activation is stored.
  if (pending) {
    if (pending.sessionID !== mission.sessionID) return false
    if ("goalID" in pending) {
      if (pending.goalID !== goal.id) return false
    } else {
      const dispatch = saved.creation ?? saved
      if (pending.armingAt !== dispatch.armingAt || pending.armingObjective !== dispatch.armingObjective) return false
    }
  }
  if (evidence === "activation" && confirmsCreation(mission, goal)) return true
  if (saved.goalID) return cleanupGoalID(mission) === goal.id
  // A restart may update a pinned goal after closure. Only acquisition of a
  // new identity needs an activation inside both the command and the pass.
  return !!saved.armingID && !!unconfirmedDispatch(mission) && matchesArming(goal, saved)
}

function cleanupGoalID(doc: MissionDocV3) {
  const saved = doc.goal
  if (saved?.goalID) return saved.issued && !saved.openingOnly ? saved.goalID : undefined
  if (saved?.armingID && saved.armingID !== saved.armingPreviousID && unconfirmedDispatch(doc)) return saved.armingID
}

function pendingOpening(mission: MissionDocV3) {
  const instruction = mission.pendingInstruction
  const run = activeRun(mission)
  return !!instruction && !instruction.goalID && instruction.sessionID === mission.sessionID
    && !!run && !run.shell && instruction.runID === run.id
}

/** A queued activation can precede revocation of the in-flight opening. */
export function openingBinding(mission: MissionDocV3, goal: Goal.State) {
  const saved = mission.goal
  if (!saved || goal.status === "complete") return false
  if (saved.goalID) return !!saved.openingOnly && saved.goalID === goal.id
  if (saved.observedID && saved.observedID !== goal.id) return false
  const stored = saved.armingUntil === undefined && !saved.armingID && pendingOpening(mission)
  return goal.status === "active" && !!(saved.openingOnly || stored) && !!currentDispatch(mission) && matchesArming(goal, saved)
}

export function matchesOpening(mission: MissionDocV3, goal: Goal.State) {
  return goal.status === "active" && pendingOpening(mission) && openingBinding(mission, goal)
}

export function goalSnapshot(mission: MissionDocV3, goal: Goal.State | null, updatedAt: number, evidence?: Goal.State | "cleanup") {
  const event = evidence && evidence !== "cleanup" && evidence.id === goal?.id ? evidence : undefined
  const owned = goal && (event ? issuedGoal(mission, event, "activation") : issuedGoal(mission, goal))
  const openingOnly = !owned && goal && evidence !== "cleanup" && openingBinding(mission, goal)
  const saved = mission.goal
  const creation = !owned && goal && goal.status !== "complete" && saved && evidence !== "cleanup"
    && (saved.goalID ? saved.goalID === goal.id : (!saved.observedID || saved.observedID === goal.id) && matchesArming(goal, saved))
    ? pendingActivation(mission) : undefined
  return {
    ...(goal ? { goalID: goal.id, status: goal.status } : {}),
    ...(creation ? { creation } : {}),
    ...(goal && (owned || creation) ? { readback: goalReadback(mission, goal) } : {}),
    ...(goal?.status === "active" && (mission.goal?.childWait || mission.goal?.restartPending) && mission.goal.goalID === goal.id
      ? { childResult: mission.goal.childResult } : {}),
    ...(owned || (openingOnly && matchesOpening(mission, goal)) ? { issued: true } : {}),
    ...(openingOnly ? { openingOnly: true } : {}),
    restartResumes: mission.goal?.restartResumes ?? 0,
    ...(mission.goal?.lastResumedBoot ? { lastResumedBoot: mission.goal.lastResumedBoot } : {}), updatedAt,
  }
}

export class MissionNativeBridge {
  private readonly goalRpc: ReturnType<typeof createGoalRpc>
  private readonly scheduleSync: MissionScheduleSync

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly now: () => number,
    private readonly signal?: AbortSignal,
  ) {
    this.goalRpc = createGoalRpc(ctx)
    this.scheduleSync = new MissionScheduleSync(
      ctx, store, now, (effect, fallback, signal) => this.runSafe(effect, fallback, signal),
      sessionID => this.removeSession(sessionID), signal,
    )
  }

  run<A>(effect: Effect.Effect<A, unknown>): Promise<A> {
    return Effect.runPromise(effect, this.signal ? { signal: this.signal } : undefined)
  }

  runSafe<A>(effect: Effect.Effect<A, unknown>, fallback: A, signal = this.signal): Promise<A> {
    if (signal?.aborted) return Promise.resolve(fallback)
    return Effect.runPromise(
      effect.pipe(Effect.catch(() => Effect.succeed(fallback))),
      signal ? { signal } : undefined,
    ).catch(() => fallback)
  }

  readGoal(sessionID: string): Promise<Goal.State | null | "unavailable"> {
    return this.runSafe<Goal.State | null | "unavailable">(
      this.goalRpc.get({ sessionID }) as Effect.Effect<Goal.State | null, unknown>,
      "unavailable",
    )
  }

  sendGoalCommand(sessionID: string, text: string): Promise<boolean> {
    return this.runSafe(
      this.ctx.session.command({ sessionID: Session.ID.make(sessionID), name: "goal", text, delivery: "queue" }).pipe(Effect.as(true)),
      false,
    )
  }

  async observeActivation(mission: MissionDocV3, live: Goal.State): Promise<ArmGoalResult> {
    // updatedAt advances with each round. Restrict the ID now but apply
    // the command window only when the actual activation event arrives.
    const saved = mission.goal
    if (saved && !saved.armingID && !saved.openingOnly && unconfirmedDispatch(mission) && matchesArming(live, saved)) {
      if (saved.observedID && (saved.observedID !== live.id || (saved.activatedAt ?? 0) >= live.updatedAt)) {
        return { mission, armed: false, changed: false }
      }
      const updated = await this.store.update(mission.id, undefined, cur => ({
        ...cur, goal: { ...cur.goal!, observedID: live.id, activatedAt: live.updatedAt, readback: goalReadback(cur, live) },
      }))
      return { mission: updated, armed: false, changed: true }
    }
    confirmGoalActivation(this.store.projectToken, mission, live)
    if (mission.goal?.goalID === live.id && mission.goal.status === "active"
      && mission.goal.armingAt === undefined && (mission.goal.activatedAt ?? 0) >= live.updatedAt) {
      return { mission, armed: false, changed: false }
    }
    const updated = await this.store.update(mission.id, undefined, cur => ({
      ...cur, goal: { ...goalSnapshot(cur, live, this.now()), dispatchedAt: cur.goal?.dispatchedAt, activatedAt: live.updatedAt },
    }))
    return { mission: updated, armed: false, changed: true }
  }

  /** /goal resume writes active before admitting its synthetic input.
   * Only a failed command needs this check for a lost response. */
  async checkChildWake(doc: MissionDocV3, active: Goal.State) {
    const sessionID = Session.ID.make(doc.sessionID!)
    const messages = await this.runSafe(this.ctx.session.context({ sessionID }), undefined)
    if (!messages) return "unavailable"
    if (messages.some(m => (m.type === "synthetic" || m.type === "user")
      && (m.metadata?.goalID === active.id || m.metadata?.missionWake === active.updatedAt)
      && DateTime.toEpochMillis(m.time.created) >= active.updatedAt)) return "delivered"
    const live = await this.readGoal(sessionID)
    if (live === "unavailable") return live
    return isDeepStrictEqual(live, active) && active.rounds < active.maxRounds ? "missing" : "changed"
  }

  repairChildWake(doc: MissionDocV3, active: Goal.State) {
    const notice = doc.goal?.childResult ? `Sub-Mission ${doc.goal.childResult} reported.` : "No active reporting sub-Missions remain."
    return this.runSafe(this.ctx.session.prompt({
      sessionID: Session.ID.make(doc.sessionID!), text: `${notice} Check tools.mission.read for details.`,
      delivery: "queue", metadata: { missionWake: active.updatedAt },
    }).pipe(Effect.as(true)), false)
  }

  /** Context hooks can see a published pass while calendar or parent
   * synchronization still holds its lifecycle lock. Reserve before writing;
   * promptMission replaces the reservation with the actual dispatch time. */
  withLaunchLock<T>(id: string, launch: (begin: BeginPass) => Promise<T>) {
    let reserved: string | undefined
    const begin: BeginPass = (runID, now, budget) => {
      if (runID) {
        if (reserved && reserved !== runID) this.clearOpeningReservation(reserved)
        reserved = runID
        openingDispatches.set(runID, { at: Infinity })
      }
      return newPass(now, budget)
    }
    return withMissionLifecycleLock(this.store.projectToken, id, () => launch(begin)).catch(error => {
      this.clearOpeningReservation(reserved)
      throw error
    })
  }

  clearOpeningReservation(runID: string | undefined) {
    if (runID && openingDispatches.get(runID)?.at === Infinity) openingDispatches.delete(runID)
  }

  async armGoal(
    mission: MissionDocV3,
    prefetchedLive?: Goal.State | null | "unavailable",
    recovery?: { boot?: string },
  ): Promise<ArmGoalResult> {
    const { sessionID } = mission
    if (!sessionID || this.signal?.aborted || mission.autonomy) return { mission, armed: false, changed: false }
    const { result, mission: settled } = await withGoalControl(this.store, mission, async () => {
      let live = prefetchedLive !== undefined ? prefetchedLive : await this.readGoal(sessionID)
      if (live === "unavailable" && prefetchedLive === undefined && mission.runs.at(-1)?.trigger === "schedule" && !this.signal?.aborted) {
        live = await this.readGoal(sessionID)
      }
      if (live === "unavailable" || this.signal?.aborted) return { mission, armed: false, changed: false }
      if (live?.status === "active") return { ...await this.observeActivation(mission, live), observedGoalID: live.id }
      if (prefetchedLive === undefined && inheritedPause(mission, live)) return { mission, armed: false, changed: false }
      return this.dispatchGoal(mission, sessionID, live, recovery)
    })
    return settled ? { ...result, mission: settled } : result
  }

  private async dispatchGoal(
    mission: MissionDocV3, sessionID: string, live: Goal.State | null, recovery?: { boot?: string },
  ): Promise<ArmGoalResult> {
    // Only reconciliation owns an outer retry budget.
    let retryLaunchRead = !recovery
    const restartBoot = recovery?.boot
    // `/goal` wakes the coordinator, so it must already run with its profile.
    if (await this.applyExecution(sessionID, mission.profiles?.coordinator, retryLaunchRead) === "unavailable") {
      return { mission, armed: false, changed: false, verification: "unavailable", profileUnavailable: true }
    }
    let verify = restartBoot !== undefined || !!mission.parentID
    for (;;) {
      // Session checks and profile switches can race a user pause or goal
      // replacement. Make this the last asynchronous read before dispatch.
      if (verify) {
        const checkWait = restartBoot !== undefined && !!mission.goal?.childWait
        const current = await this.store.verifyWakePath(mission, async () => {
          let sample = await this.readGoal(sessionID)
          // Keep the same ancestry watch and original goal across one retry.
          if (sample === "unavailable" && retryLaunchRead && !this.signal?.aborted) {
            retryLaunchRead = false
            sample = await this.readGoal(sessionID)
          }
          // A user interruption can arrive through another Location during this read.
          if (checkWait) await setImmediate()
          return sample
        }, restartBoot === undefined ? "launch" : undefined)
        if (typeof current === "string" || !isDeepStrictEqual(current, live)
          || (checkWait && childWakeCheck(this.store.projectToken, mission) === "interrupted")) {
          return { mission, armed: false, changed: false, verification: typeof current === "string" ? current : "changed" }
        }
      }
      // The coordinator can finish before native idle is published.
      const pending = replayPendingReports(this.store, mission)
      if (!pending) break
      const { latest, samePass } = await pending
      if (!samePass) return { mission: latest, armed: false, changed: true, verification: "changed" }
      mission = latest
      verify = true
    }
    const resuming = live?.status === "paused"
    const command = resuming ? "resume" : buildGoalObjective(mission)
    const ts = this.now()
    const pending: GoalArming = resuming ? { armingAt: ts, goalID: live.id }
      : { armingAt: ts, armingObjective: stableToken(command), armingPreviousID: live?.id ?? mission.goal?.goalID ?? mission.goal?.armingPreviousID }
    markGoalControl(this.store.projectToken, mission.id, resuming ? "resume" : "arm", pending)
    const sent = await this.sendGoalCommand(sessionID, command)
    // At millisecond precision a first sighting at the instant of refusal
    // can equally be a manual replacement. Keep IDs observed during the call.
    if (!resuming) pending.armingUntil = this.now() - (!sent && !pending.armingID ? 1 : 0)
    if (pending.readback) pending.readback = { ...pending.readback, armingUntil: pending.armingUntil }
    const refusedWake = !sent && restartBoot !== undefined && resuming && (mission.goal?.childResult || mission.goal?.childWait)
      && mission.goal.goalID === live.id ? { from: ts, to: this.now() } : undefined
    if (this.signal?.aborted) return { mission, armed: false, changed: false }
    // A queued command may already be visible. Only an unobserved launch needs the idle grace period.
    const first = await this.readGoal(sessionID)
    if (this.signal?.aborted) return { mission, armed: false, changed: false }
    // Both samples can identify the command or confirm an empty queue. A
    // retry pins the ID without consuming the initial activation grace period.
    const retry = !resuming && first === "unavailable" && !pending.armingID
    const observed = retry ? await this.readGoal(sessionID) : first
    if (this.signal?.aborted) return { mission, armed: false, changed: false }
    const matched = observed !== "unavailable" && observed && matchesDispatch(observed, pending)
      && !(resuming && observed.status === "paused" && observed.updatedAt === live.updatedAt) ? observed : undefined
    const activation = commandActivation(this.store.projectToken, mission.id)
    const active = !retry && matched?.status === "active" ? matched
      : activation && matchesDispatch(activation, pending) ? activation : undefined
    if (matched && !resuming) pending.armingID ??= matched.id
    // The first sample may already reflect a later round or pause. It can restrict
    // delivery and a delayed creation event, but cannot prove ownership.
    const candidate = !resuming && !pending.armingID && observed !== "unavailable"
      && observed && observed.status !== "complete" && matchesArming(observed, pending) ? observed : undefined
    if (candidate) pending.observedID = candidate.id
    const observedGoal = active ?? matched ?? candidate
    if (!resuming && observedGoal) pending.readback ??= goalReadback(mission, observedGoal, pending)
    // An activation proves execution, not delivery of the synthetic input.
    // Let the same receipt and context check handle both kinds of child wake.
    if (refusedWake && (observed === "unavailable" || matched?.status === "active")) {
      return { mission, armed: !!active, changed: false, refusedWake: { ...refusedWake, active } }
    }
    // A failed new command may still have applied. Preserve its bounded
    // window without claiming either activation or delivery of the opening.
    const uncertain = !resuming && (candidate || (retry && observed === "unavailable"))
      && pending.armingUntil !== undefined && pending.armingUntil >= ts
    if (!sent && !active && !matched && !uncertain) {
      return { mission, armed: false, changed: false, verification: observed === "unavailable" ? observed : undefined }
    }
    // Save ownership before the opening can report. Without an acknowledgement
    // delivery still depends on the opening, with exact rollback on refusal.
    const cleanupGoal = !sent && !resuming ? (matched?.status === "active" ? matched : active) : undefined
    // Until the queued command runs the previous completed goal can remain visible.
    const queued = observed === null || observed === "unavailable" || (observed.status === "complete" && observed.id === live?.id)
    if (active) confirmGoalActivation(this.store.projectToken, mission, active)
    const run = activeRun(mission)
    const restartPending = restartBoot !== undefined && !active && resuming && run
      ? { queueID, sessionID, runID: run.id, pausedAt: live.updatedAt } : undefined
    const updated = await this.store.update(mission.id, undefined, cur => {
      const goal: MissionDocV3["goal"] = {
        ...goalSnapshot(cur, resuming ? active ?? live : null, ts), status: "active", dispatchedAt: ts,
        ...(restartBoot !== undefined ? {
          restartResumes: (cur.goal?.restartResumes ?? 0) + 1, lastResumedBoot: restartBoot, restartPending,
          childResult: cur.goal?.childResult,
        } : {}),
        ...(active && !resuming ? { goalID: active.id, issued: true, readback: pending.readback } : {}),
        ...(!active && sent && !resuming && (queued || candidate?.status === "active") && !pending.armingID ? { openingOnly: true } : {}),
        ...(candidate?.status === "active" ? { activatedAt: candidate.updatedAt } : {}),
        ...(active ? { activatedAt: active.updatedAt } : pending),
      }
      // Bind the pause to this dispatch. Its earlier activation can confirm
      // creation later without moving the native state back to active.
      const snapshot = candidate?.status === "paused" ? goalSnapshot({ ...cur, goal }, candidate, ts) : goal
      const id = pending.armingID ?? pending.observedID
      const state = { ...snapshot, dispatchedAt: ts }
      return {
        ...cur, goal: id && readbackRevoked(this.store.projectToken, cur.id, id) ? withoutOwnership(state, id) : state,
        pendingInstruction: resuming ? cur.pendingInstruction : undefined,
      }
    })
    const armed = sent || resuming || !!cleanupGoal
    return { mission: updated, armed, changed: true, cleanupGoal,
      verification: !armed && observed === "unavailable" ? observed : undefined }
  }

  async readControlGoal(mission: MissionDocV3) {
    if (mission.autonomy) return undefined
    const live = mission.sessionID ? await this.readGoal(mission.sessionID) : null
    if (live === "unavailable") {
      if (mission.status === "idle" || mission.status === "draft") return undefined
      throw new MissionStoreError("conflict", `Could not verify goal for Mission ${mission.id}`)
    }
    return live
  }

  async controlGoal(
    mission: MissionDocV3, live: Goal.State | null | undefined,
    control: { action: "stop" } | { action: "pause"; onSent(sessionID: string, goalID: string): void },
  ) {
    const { action } = control
    if (!mission.sessionID || live === undefined) return mission.goal
    const settled = (goal: Goal.State | null) => !goal || goal.status === "complete"
      || (action === "pause" ? goal.status === "paused" : goal.id !== live?.id || !this.canClear(mission, goal))
    if (settled(live)) return goalSnapshot(mission, live, this.now(), action === "stop" ? "cleanup" : undefined)
    markGoalControl(this.store.projectToken, mission.id, action === "pause" ? "pause" : "clear", { goalID: live?.id })
    const sent = await this.sendGoalCommand(mission.sessionID, action === "pause" ? "pause" : "clear")
    // The command can take effect even if its confirmation read fails.
    if (sent && action === "pause" && live?.status === "active") control.onSent(mission.sessionID, live.id)
    const observed = sent ? await this.readGoal(mission.sessionID) : "unavailable"
    if (observed === "unavailable" || !settled(observed)) {
      throw new MissionStoreError("conflict", `Mission ${mission.id} could not ${action}`)
    }
    const snapshot = goalSnapshot(mission, action === "stop" && observed?.id !== live?.id ? null : observed, this.now())
    // Preflight may be the first sighting of the active queued opening.
    if (action === "pause" && live && observed?.id === live.id && !snapshot.issued && openingBinding(mission, live)) {
      return { ...snapshot, openingOnly: true }
    }
    return snapshot
  }

  private canClear(mission: MissionDocV3, live: Goal.State) {
    return !readbackRevoked(this.store.projectToken, mission.id, live.id) && issuedGoal(mission, live, "cleanup")
  }

  async clearGoalCommand(mission: MissionDocV3, expected?: string | Goal.State | null) {
    return withGoalControl(this.store, mission, async () => {
      const live = await this.readGoal(mission.sessionID!)
      if (live === "unavailable") return live
      if (!live || live.status === "complete") return false
      // A lost launch reply supplies an exact command-time snapshot instead of a stored ID.
      const matches = typeof expected === "object" ? isDeepStrictEqual(live, expected) : expected === undefined || live.id === expected
      if (!matches || !this.canClear(mission, live)) return false
      return await this.sendClear(mission) || "refused" as const
    })
  }

  private sendClear(mission: MissionDocV3) {
    markGoalControl(this.store.projectToken, mission.id, "clear")
    return this.sendGoalCommand(mission.sessionID!, "clear")
  }

  async clearGoal(mission: MissionDocV3, expected?: string | Goal.State | null, retryOnFailure = false): Promise<MissionDocV3> {
    if (mission.autonomy || !mission.sessionID) return mission
    const cleared = await this.clearGoalCommand(mission, expected)
    const latest = cleared.mission ?? mission
    // Preserve this pass's identity until startup or the next launch can retry.
    if (!retryOnFailure || typeof cleared.result !== "string") return latest
    const pendingGoalClear = this.pendingGoalClear(mission)
    if (!pendingGoalClear) return latest
    return this.store.update(mission.id, undefined, cur => {
      if (cur.runs.at(-1)?.id !== mission.runs.at(-1)?.id || !isDeepStrictEqual(this.pendingGoalClear(cur), pendingGoalClear)) return cur
      return { ...cur, pendingGoalClear }
    }, "retry").catch(() => latest)
  }

  deleteAutomations(mission: MissionDocV3): Promise<void> {
    return this.scheduleSync.deleteAutomations(mission)
  }

  retireRejectedTick(doc: MissionDocV3, rule: MissionScheduleV3, due: number) {
    return this.scheduleSync.retireRejectedTick(doc, rule, due)
  }

  planCalendarMove(child: MissionDocV3): Promise<CalendarPlan | undefined> {
    return this.scheduleSync.planCalendarMove(child)
  }

  hasFutureLaunch(
    child: MissionDocV3,
    onChecked?: (doc: MissionDocV3, remaining: boolean, deferred: boolean) => Promise<void>,
    locked = false,
  ) {
    return this.scheduleSync.hasFutureLaunch(child, onChecked, locked)
  }

  verifyCadence(mission: MissionDocV3, schedule: MissionScheduleV3, origin?: string): Promise<boolean> {
    return this.scheduleSync.verifyCadence(mission, schedule, origin)
  }

  recoverDeadline(current: MissionDocV3, schedule: MissionScheduleV3, origin?: string): Promise<MissionDocV3> {
    return this.scheduleSync.recoverDeadline(current, schedule, origin)
  }

  saveScheduleEdit<T extends { doc: MissionDocV3 }>(
    previous: MissionDocV3,
    next: MissionDocV3,
    save: (doc: MissionDocV3, plan?: CalendarPlan) => Promise<T>,
    repaired: (doc: MissionDocV3) => Promise<void>,
  ): Promise<T> {
    return this.scheduleSync.saveScheduleEdit(previous, next, save, repaired)
  }

  requireScheduleInventory(mission: MissionDocV3, retry = false): Promise<readonly Automation.Info[]> {
    return this.scheduleSync.requireScheduleInventory(mission, retry)
  }

  reconcileAutomations(mission: MissionDocV3, previous?: MissionDocV3): Promise<MissionDocV3> {
    return this.scheduleSync.reconcileAutomations(mission, previous)
  }

  syncAutomations(
    mission: MissionDocV3,
    live?: readonly Automation.Info[],
    receiptPolicy?: "retry",
  ): Promise<MissionDocV3> {
    return this.scheduleSync.syncAutomations(mission, live, receiptPolicy)
  }

  async moveCoordinator(
    mission: MissionDocV3, sessionID: string, inventory: readonly Automation.Info[], withdrawals: Withdrawals,
    caller?: { scheduleID: string; origin?: string },
  ): Promise<MissionDocV3> {
    const registrations = mission.schedules.map(s => ({
      id: s.automationID ?? (caller?.scheduleID === s.id ? caller.origin : undefined),
      due: s.oneShotDueAt,
    }))
    const capture = (live: readonly Automation.Info[]) => {
      const owned = live.filter(rule => ownedScheduleID(mission, rule) !== undefined)
      mission.schedules.forEach((s, i) => {
        const registration = registrations[i]!
        const matches = owned.filter(r => ownedScheduleID(mission, r) === s.id && matchesRule(s, r))
        const rule = registration.id ? matches.find(r => r.id === registration.id) : matches.length === 1 ? matches[0] : undefined
        if (!rule) return
        registration.id = rule.id
        registration.due = registrationDeadline(s, rule) ?? registration.due
      })
      return owned
    }
    const initial = new Set(capture(inventory).map(rule => rule.id))
    const changed = () => new MissionStoreError("conflict", "Mission calendar changed")
    const incomplete = new Error("Unverified registration receipt")
    const missing = () => registrations.filter((r, i) => !r.id && mission.schedules[i]!.enabled).length
    const check = (cur?: MissionDocV3) => {
      if (!cur || cur.sessionID !== mission.sessionID || cur.status !== mission.status || cur.parentID !== mission.parentID
        || cur.schedules.length !== mission.schedules.length) throw changed()
      let needsInventory = false
      cur.schedules.forEach((s, i) => {
        const before = mission.schedules[i]!
        if (!sameSchedule(before, s)) throw changed()
        if (s.automationID === before.automationID || s.automationID === registrations[i]!.id) return
        if (!s.enabled || !s.automationID || registrations[i]!.id) throw changed()
        needsInventory = true
      })
      if (needsInventory) throw incomplete
    }
    // Refresh after session creation. Further reads can only add the missing
    // identities of the original batch, never a replacement for a pinned ID.
    const retiring = new Set<string>()
    const refresh = async () => {
      for (const rule of capture(await this.requireScheduleInventory(mission, !!caller))) {
        if (!initial.has(rule.id) && !registrations.some(r => r.id === rule.id)) throw changed()
        retiring.add(rule.id)
      }
    }
    await refresh()
    const removed = new Set<string>()
    for (;;) {
      try {
        for (const id of retiring) {
          if (removed.has(id)) continue
          check(await this.store.get(mission.id, true))
          const schedule = mission.schedules[registrations.findIndex(r => r.id === id)]
          if (schedule) withdrawals.set(schedule.id, { schedule, automationID: id })
          if (!await this.scheduleSync.removeOwned(mission, id)) throw changed()
          removed.add(id)
          if (removed.size === retiring.size && missing()) await refresh()
        }
        const moved = await this.store.update(mission.id, undefined, cur => {
          check(cur)
          const schedules = cur.schedules.map((s, i) => ({
            ...s, automationID: undefined, oneShotDueAt: registrations[i]!.due ?? s.oneShotDueAt ?? withdrawals.get(s.id)?.fallback,
          }))
          return { ...cur, sessionID, schedules }
        }, "retry")
        const deadlines = await takeRegistrationDeadlines(this.store.projectToken, mission, moved,
          (schedule, receipt) => this.scheduleSync.retireLateCreation(mission, schedule, receipt, removed),
          schedule => moved.schedules.some(s => s.id === schedule.id && oneShotDeadline(s) === undefined && sameSchedule(s, schedule)))
        if (!deadlines.size) return moved
        return await this.store.update(mission.id, undefined, cur => {
          if (cur.sessionID !== sessionID) throw changed()
          return { ...cur, schedules: cur.schedules.map((s, i) => {
            const due = deadlines.get(s.id)
            if (due === undefined || s.automationID || s.oneShotDueAt !== undefined) return s
            if (!moved.schedules[i] || !sameSchedule(moved.schedules[i]!, s)) throw changed()
            return { ...s, oneShotDueAt: due }
          }) }
        }, "retry")
      } catch (error) {
        // A receipt can land after the last list. Leave the store lock before
        // verifying it, and retry only if the set of missing identities shrank.
        if (error !== incomplete) throw error
        const pending = missing()
        await refresh()
        if (missing() >= pending) throw changed()
      }
    }
  }

  pendingGoalClear(doc: MissionDocV3, replay?: TreeReplay): MissionDocV3["pendingGoalClear"] {
    const { sessionID } = doc
    if (!sessionID) return
    const goalID = cleanupGoalID(doc)
    if (replay?.has(doc.id) && replay.get(doc.id) !== goalID) return
    if (goalID) return { sessionID, goalID }
    const dispatch = unconfirmedDispatch(doc)
    if (dispatch) return { sessionID, ...dispatch }
  }

  /** A refused command may still have taken effect. Never clear a replacement goal. */
  async finishGoalClear(mission: MissionDocV3): Promise<MissionDocV3> {
    if (!mission.pendingGoalClear) return mission
    const { mission: current, result } = await withGoalControl(this.store, mission, () => this.confirmGoalClear(mission))
    return current ?? result
  }

  private async confirmGoalClear(mission: MissionDocV3): Promise<MissionDocV3> {
    const pending = mission.pendingGoalClear
    if (!pending) return mission
    const { sessionID } = pending
    const unresolved = () => new MissionStoreError("conflict", `Mission ${mission.id} goal cleanup unconfirmed`)
    if (mission.sessionID !== sessionID) throw unresolved()
    const live = await this.readGoal(sessionID)
    if (live === "unavailable") throw unresolved()
    // Historical receipts can name a goal the Mission merely observed.
    const owned = live && live.status !== "complete" && this.canClear(mission, live)
    if (owned && !("goalID" in pending)) {
      // Pin the identity before dispatch. Later attempts must not match by text again.
      const goalID = live.id
      const bound = await this.store.update(mission.id, undefined, cur => {
        if (cur.sessionID !== sessionID || !isDeepStrictEqual(cur.pendingGoalClear, pending)) throw unresolved()
        return { ...cur, goal: goalSnapshot(cur, live, this.now()), pendingGoalClear: { sessionID, goalID } }
      }, "retry")
      return this.confirmGoalClear(bound)
    }
    let observed = live
    if (owned && "goalID" in pending && live.id === pending.goalID) {
      await this.sendClear(mission)
      const after = await this.readGoal(sessionID)
      if (after === "unavailable" || (after?.id === pending.goalID && after.status !== "complete")) throw unresolved()
      observed = after
    }
    return this.store.update(mission.id, undefined, cur => {
      if (cur.sessionID !== sessionID || !isDeepStrictEqual(cur.pendingGoalClear, pending)) throw unresolved()
      // Retire the retry without replacing the command proof with a passive
      // observation. A delayed activation may still identify the reported pass.
      const unbound = "armingAt" in pending && !cur.goal?.armingID && unconfirmedDispatch(cur)
      return { ...cur, pendingGoalClear: undefined, goal: unbound ? cur.goal : goalSnapshot(cur, observed, this.now()) }
    }, "retry")
  }

  cancelPrompts(missionID: string, reason?: "pause"): void {
    for (const controller of pendingPrompts.get(`${this.store.projectToken}:${missionID}`) ?? []) {
      if (reason !== "pause" || this.store.isOpening(controller)) controller.abort(reason)
    }
  }

  /** Notification refusal cannot invalidate an already stored report. */
  async notifyMission(mission: MissionDocV3, text: string, replay?: TreeReplay): Promise<boolean> {
    return await this.promptMission(mission, text, next => this.notifyMission(mission, text, next), replay).catch(() => undefined) === "queued"
  }

  interrupted(doc: MissionDocV3, since = doc.autonomy!.since) {
    for (const event of childInterrupts) {
      if (event.projectToken === this.store.projectToken && event.sessionID === doc.sessionID && event.created >= since) return true
    }
    return false
  }

  async autonomousAdmission(doc: MissionDocV3, options: {
    since?: number; waiting?: MissionDocV3; sharedBusyAt?: number; owner?: DeliveryOwner
  } = {}) {
    const { since = doc.autonomy!.since, waiting, sharedBusyAt, owner } = options
    const { sessionID } = doc
    if (!sessionID || this.signal?.aborted || activeRun(doc)?.shell) return "blocked"
    const checked = await this.store.assertCoordinator(doc).catch(error =>
      error instanceof MissionStoreError && error.code === "conflict" ? "blocked" as const : "unavailable" as const)
    if (typeof checked === "string") return checked
    if (checked.current.status !== "running" || checked.current.pendingStopSessionIDs) return "blocked"
    if (owner) {
      if (!sameDeliveryOwner(checked.current, owner)) return "changed"
      owner.inherited = checked.inherited
    }
    return this.store.verifyWakePath(checked.current, async () => {
      const info = await this.verifiedSession(sessionID, doc, undefined, true)
      if (info === "unavailable") return info
      const dispatch = doc.pendingInstruction && openingDispatches.get(doc.pendingInstruction.messageID)
      if (dispatch?.confirmed && dispatch.background) {
        const busyAt = info.time.busy !== undefined && DateTime.toEpochMillis(info.time.busy)
        if (busyAt !== dispatch.background.busyAt) dispatch.background = undefined
      }
      if (this.interrupted(doc, since)) return "blocked" as const
      const checkExecution = (session: Session.Info) => {
        const activity = this.activity(session)
        if (activity.busyAt !== sharedBusyAt) return "changed" as const
        if (!activity.busy) return "ended" as const
      }
      if (sharedBusyAt !== undefined) {
        const denied = checkExecution(info)
        if (denied) return denied
      }
      // A child report may beat the terminal event to the parent's lock.
      if (waiting) {
        const outcome = this.terminalOutcome(waiting, this.activity(info))
        if (outcome) return outcome
      }
      const profile = doc.profiles?.coordinator
      const checkGoal = async () => {
        let live = await this.readGoal(sessionID)
        if (live === "unavailable" && !this.interrupted(doc, since)) live = await this.readGoal(sessionID)
        if (this.interrupted(doc, since)) return "blocked" as const
        if (live === "unavailable" || this.signal?.aborted) return "unavailable" as const
        if (live?.status === "active") return "manual-goal" as const
        return "ready" as const
      }
      // Use the verified session snapshot. A manual Goal can appear between
      // switches, so guard each change as well as the final delivery.
      if (profile) {
        const denied = await this.switchExecution(info, profile, checkGoal)
        if (denied) return denied
      }
      const admission = await checkGoal()
      if (admission !== "ready" || sharedBusyAt === undefined) return admission
      // The execution can finish or be replaced during the profile and
      // Goal reads. Only its original hook can share a synthetic turn.
      const latest = await this.verifiedSession(sessionID, doc, undefined, true)
      return latest === "unavailable" ? latest : checkExecution(latest) ?? admission
    }, "launch")
  }

  async resumeAutonomous(doc: MissionDocV3) {
    if (await this.autonomousAdmission(doc) !== "ready") return false
    return this.runSafe(this.ctx.session.prompt({
      sessionID: Session.ID.make(doc.sessionID!), text: buildOpeningPrompt(doc, "Resume"), delivery: "queue",
    }).pipe(Effect.as(true)), false)
  }

  failedDelivery(missionID: string) {
    const store = this.store.forFailedDelivery(missionID)
    return { store, native: new MissionNativeBridge(this.ctx, store, this.now, this.signal) }
  }

  private sameOpeningAck(doc: MissionDocV3, ack: OpeningAck) {
    return !!doc.pendingInstruction && sameDeliveryOwner(doc, ack)
      && isDeepStrictEqual(ack.pendingInstruction, doc.pendingInstruction)
  }

  private openingAck(doc: MissionDocV3) {
    const key = `${this.store.projectToken}:${doc.id}`
    const ack = acknowledgements.get(key)
    return ack && this.sameOpeningAck(doc, ack) ? ack : undefined
  }

  private rememberOpening(doc: MissionDocV3, at?: number, created?: number, idle?: OpeningIdle, owner = deliveryOwner(doc)) {
    const { pendingInstruction, revision } = doc
    if (!pendingInstruction) return
    const key = `${this.store.projectToken}:${doc.id}`
    const existing = acknowledgements.get(key)
    const same = !!existing && this.sameOpeningAck(doc, existing)
    if (existing && !same && existing.revision > revision) return
    const previous = same ? existing : undefined
    const nextIdle = idle && previous?.idle
      ? (idle.observed >= previous.idle.observed ? idle : previous.idle)
      : idle ?? previous?.idle
    acknowledgements.set(key, {
      pendingInstruction,
      revision: same ? Math.max(existing.revision, revision) : revision,
      ...owner,
      at: at ?? previous?.at,
      created: created ?? previous?.created,
      idle: nextIdle,
      waitSince: previous?.waitSince,
    })
  }

  openingStart(doc: MissionDocV3, busyAt?: number, created?: number) {
    const state = doc.autonomy!
    const run = activeRun(doc)
    // An unsent opening waits for any ongoing work, even from before the pass.
    if (pendingText(doc) !== undefined) return 0
    // Only the exact execution that admitted a synthetic opening can
    // predate its send. A different execution must start after dispatch.
    if (state.sharedBusyAt !== undefined) return busyAt === state.sharedBusyAt ? busyAt : state.since
    // Input admitted by experimental.idle shares the native execution.
    // Its start may precede the synthetic turn, but never the pass.
    if (state.turns) return run?.startedAt ?? 0
    const dispatch = doc.pendingInstruction ? openingDispatches.get(doc.pendingInstruction.messageID) ?? this.openingAck(doc)
      : run && openingDispatches.get(run.id)
    return Math.max(created ?? dispatch?.created ?? dispatch?.at ?? state.openingSince ?? state.since, run?.startedAt ?? 0)
  }

  releaseOpening(doc: MissionDocV3) {
    const key = `${this.store.projectToken}:${doc.id}`
    const ack = acknowledgements.get(key)
    if (ack && doc.revision >= ack.revision && !this.openingAck(doc)) acknowledgements.delete(key)
    const state = doc.autonomy
    // The retry lock ends at suspension. Keep an unresolved completion
    // with its exact receipt so explicit Resume can verify it again.
    const saved = doc.pendingInstruction
    if (doc.status === "paused" && saved && doc.acknowledgedOpeningID === saved.messageID && state?.backgroundAt !== undefined) {
      const read = openingReads.get(openingReadKey(this.store.projectToken, doc.id, saved))
      const retained = this.openingAck(doc)?.idle
      const idle = read?.idle && (!retained || read.idle.observed >= retained.observed) ? read.idle : retained
      if (idle && !idle.owned && (!ack || doc.revision >= ack.revision)) {
        this.rememberOpening(doc, undefined, read?.proof?.created, { ...idle, pausedWait: idle.pausedWait ?? state.backgroundAt })
      }
    }
    if (!openingDispatches.size) return
    const run = activeRun(doc)
    const active = run && doc.status === "running" && !doc.pendingInstruction && state?.turns === 0
      && (state.phase === "working" || state.phase === "children") ? run.id : undefined
    for (const item of doc.runs) {
      if (item.id !== active) openingDispatches.delete(item.id)
    }
  }

  /** Queue the receipt under the project lock at revocation, before Resume
   * can read the branch. Keep the actual dispatch even if its reply was lost. */
  autonomousBrief(doc: MissionDocV3, text: string, emit: (doc: MissionDocV3) => void) {
    const saved = doc.pendingInstruction
    const messageID = saved ? SessionMessage.ID.make(saved.messageID) : SessionMessage.ID.create()
    const runID = activeRun(doc)!.id
    const brief = new OpeningBrief(messageID)
    brief.signal.addEventListener("abort", () => {
      if (brief.signal.reason !== "pause") return
      const start = openingDispatches.get(saved ? messageID : runID)?.at
      if (saved && start === undefined) return
      void this.store.update(doc.id, undefined, cur => {
        if (cur.sessionID !== doc.sessionID || activeRun(cur)?.id !== runID || !cur.autonomy
          || cur.autonomy.phase === "quota" || !isDeepStrictEqual(cur.pendingInstruction, saved)) return cur
        return { ...cur, pendingInstruction: saved ?? { sessionID: doc.sessionID!, runID, messageID, text },
          ...(start !== undefined && Number.isFinite(start) && !cur.autonomy.turns
            ? { autonomy: { ...cur.autonomy, openingSince: start } } : {}) }
      }, "retry").then(emit).catch(() => undefined)
    }, { once: true })
    return brief
  }

  private async recognizesOpening(saved: { sessionID: string; messageID: string }, signal = this.signal) {
    const sessionID = Session.ID.make(saved.sessionID)
    const messages = await this.runSafe(this.ctx.session.context({ sessionID }), undefined, signal)
    return messages?.some(message => message.id === saved.messageID)
  }

  // A coordinator can enter a child wait before the opening is acknowledged.
  // This still permits settling the receipt, never dispatching a new prompt.
  sameOpeningTurn(before: MissionDocV3, current: MissionDocV3, pausedWait?: number) {
    const state = current.autonomy
    return current.status === "running" && (state?.phase === "working" || state?.phase === "children")
      && state.turns === before.autonomy?.turns
      // Resume changes since, but preserves the exact acknowledged wait.
      && (pausedWait === undefined ? state.since === before.autonomy.since
        : state.backgroundAt === pausedWait && !!before.pendingInstruction && current.acknowledgedOpeningID === before.pendingInstruction.messageID)
      && this.sameCoordinator(before, current) && activeRun(current)?.id === activeRun(before)?.id
      && isDeepStrictEqual(current.pendingInstruction, before.pendingInstruction)
  }

  matchesOpeningCompletion(
    before: MissionDocV3, current: MissionDocV3, busyAt?: number,
    options: { owned?: boolean; wait?: number; allowCleared?: boolean } = { wait: before.autonomy?.backgroundAt },
  ) {
    const state = current.autonomy
    const waitMatches = options.owned
      || state?.backgroundAt === options.wait
      || (options.allowCleared && state?.backgroundAt === undefined)
    return !!before.pendingInstruction && !current.pendingInstruction && current.status === "running"
      && this.sameCoordinator(before, current) && activeRun(current)?.id === before.pendingInstruction.runID
      && (state?.phase === "working" || state?.phase === "children") && state.turns === before.autonomy?.turns
      && waitMatches
      && busyAt !== undefined && busyAt >= this.openingStart(current)
      // Resume keeps the original execution. Fence only a boundary that
      // actually moved while this hook was checking its session.
      && (state.since === before.autonomy.since || busyAt >= state.since)
  }

  private async openingMessage(doc: MissionDocV3, saved: NonNullable<MissionDocV3["pendingInstruction"]>) {
    const key = openingReadKey(this.store.projectToken, doc.id, saved)
    const read: OpeningRead = openingReads.get(key) ?? {}
    // Delivery and its timestamp can be published separately. Every reader
    // keeps the exact receipt while looking for a more precise boundary.
    const ack = this.openingAck(doc)
    if (ack || doc.acknowledgedOpeningID === saved.messageID) read.proof = { created: read.proof?.created ?? ack?.created }
    if (read.result) {
      // Resume may join after recognition, while the idle still checks
      // the session. Publish the original boundary before confirmation.
      if (read.restoring && read.proof && doc.autonomy) this.recognizeOpening(saved.messageID, read.proof.created, ack?.at)
      return read.result
    }
    const lookup = async () => {
      const sessionID = Session.ID.make(saved.sessionID)
      const lookupMessage = async () => {
        const messages = await this.runSafe(this.ctx.session.context({ sessionID }), undefined)
        if (!messages) return "unavailable" as const
        return messages.find(message => message.id === saved.messageID)
      }
      let message = await lookupMessage()
      // Take one fresh sample for a new undated ID or a joined idle.
      const incomplete = message && message !== "unavailable" ? !message.time?.created : read.idle
      if (incomplete && !read.proof && !read.restoring && !this.signal?.aborted) {
        const next = await lookupMessage()
        if (!message || message === "unavailable" || (next && next !== "unavailable")) message = next
      }
      if (message === "unavailable" && !read.proof) return message
      // A peer can recognize this exact message between restoration attempts.
      // An empty later snapshot cannot authorize another send.
      const proof = message && message !== "unavailable"
        ? { created: message.time?.created ? DateTime.toEpochMillis(message.time.created) : read.proof?.created }
        : read.proof
      if (!proof) {
        // Only a pre-dispatch sample needs proof of the original send.
        // A post-dispatch hook stays pending through publication retries.
        if (openingDispatches.get(saved.messageID)?.at === undefined) {
          if (read.restoring && read.idle) {
            if (read.unproved && read.unproved !== read.idle) read.unproved.discard(false)
            read.unproved = read.idle
          } else read.idle?.discard(false)
          read.idle = undefined
        }
        return
      }
      read.proof = proof
      // The exact message can disappear before the idle's session check or
      // wait write finishes. Neither operation determines delivery.
      if (doc.autonomy) {
        if (read.restoring) this.recognizeOpening(saved.messageID, proof.created, ack?.at)
        else this.rememberOpening(doc, undefined, proof.created)
      }
      if (read.unproved) {
        const at = openingDispatches.get(saved.messageID)?.at
        if (!read.idle && (at === undefined || (proof.created !== undefined && proof.created < at))) read.idle = read.unproved
        else read.unproved.discard(false)
        read.unproved = undefined
      }
      // The step checks its own execution and Goal even if this idle's
      // session read was unavailable. Only restoration must wait for both.
      if (read.idle) await this.recordOpeningIdles(doc, read)
      return proof
    }
    read.result = Promise.resolve().then(lookup)
    openingReads.set(key, read)
    try { return await read.result }
    finally {
      read.result = undefined
      if (!read.restoring && !read.checks) {
        if (!read.confirmed && read.proof && read.idle) {
          this.rememberOpening(doc, undefined, read.proof.created, read.idle)
          read.idle.discard(false)
          read.idle = undefined
        }
        releaseOpeningRead(key, read, this.signal?.aborted)
      }
    }
  }

  // Reentrant hooks return to the native reader. Verify each replacement
  // against its own execution unless another reader already took it over.
  private async recordOpeningIdles(doc: MissionDocV3, read: OpeningRead) {
    for (let attempt = 0; attempt < 2 && read.idle && !this.signal?.aborted && read.idle !== read.verifying; attempt++) {
      const idle: OpeningIdle = read.idle
      read.verifying = idle
      try {
        await this.recordOpeningIdle(doc, read, idle)
        if (this.signal?.aborted || (read.verifying && read.verifying !== idle) || read.idle === idle) return
      } finally {
        if (read.verifying === idle) read.verifying = undefined
      }
    }
  }

  private async recordOpeningIdle(doc: MissionDocV3, read: OpeningRead, idle: OpeningIdle) {
    const dispatch = openingDispatches.get(doc.pendingInstruction!.messageID)
    if (!read.proof && dispatch?.at === undefined && !read.confirmed && read.openingSince === undefined) return
    const boundary = read.confirmed
      ? this.openingStart(read.confirmed)
      : Math.max(this.openingStart(doc, undefined, read.proof?.created), read.openingSince ?? 0)
    const sample = await this.verifiedOpeningStart(doc, boundary, false, false, undefined, read)
    if (this.signal?.aborted || read.idle !== idle) return
    const start = typeof sample === "object" ? sample.busyAt : sample
    // The owner lookup may straddle a requeue in the same millisecond.
    // Only a dated original message can claim the earlier observation.
    if (dispatch?.monotonicAt !== undefined && idle.observed < dispatch.monotonicAt
      && !(dispatch.created !== undefined && dispatch.at !== undefined && dispatch.created < dispatch.at)) {
      if (read.unproved && read.unproved !== idle) read.unproved.discard(false)
      read.unproved = idle
      read.idle = undefined
      return
    }
    if (start === "unavailable") {
      idle.start = start
      return
    }
    if (start !== false && idle.at >= start) {
      idle.start = start
      if (read.confirmed) return
      const recorded = await idle.record(idle.pausedWait).catch(() => undefined)
      if (recorded === undefined) return
      read.recorded = recorded
      if (recorded) {
        // backgroundAt dates the write. Keep the actual execution start
        // until a late creation timestamp can validate that wait.
        read.waitSince = idle.owned && typeof sample === "object" ? sample.busyAt : undefined
        const ack = this.openingAck(doc)
        if (ack) ack.waitSince = read.waitSince
        if (dispatch) {
          dispatch.background = undefined
          dispatch.idle = true
        }
      }
      if (read.idle === idle) {
        read.idle = undefined
        idle.discard(recorded)
      }
      return
    }
    if (read.idle === idle) {
      read.idle = undefined
      idle.discard(false)
    }
  }

  private recognizeOpening(messageID: string, created?: number, at?: number) {
    const dispatch = openingDispatches.get(messageID) ?? { at }
    dispatch.refused = false
    dispatch.confirmed = true
    dispatch.created = created ?? dispatch.created
    openingDispatches.set(messageID, dispatch)
    return dispatch
  }

  private finishOpeningCheck(key: string, read: OpeningRead, doc?: MissionDocV3) {
    if (read.checks === 1 && !read.result && !read.restoring && !read.confirmed && read.proof && read.idle && doc) {
      this.rememberOpening(doc, undefined, read.proof.created, read.idle)
      read.idle.discard(false)
      read.idle = undefined
    }
    read.checks = (read.checks ?? 1) - 1
    if (read.checks) return
    read.drained?.()
    read.drained = undefined
    releaseOpeningRead(key, read, this.signal?.aborted)
  }

  async ownsExecution(doc: MissionDocV3, created: number, deferred = false, observe?: (busyAt: number) => void) {
    const saved = doc.pendingInstruction
    if (!saved) return this.acceptsOpeningSignal(doc, created, undefined, deferred, observe)
    // Both session.get and Goal.get can await an idle hook while the step
    // or terminal event holds the lifecycle lock. Join through both checks.
    const key = openingReadKey(this.store.projectToken, doc.id, saved)
    const read: OpeningRead = openingReads.get(key) ?? {}
    read.checks = (read.checks ?? 0) + 1
    openingReads.set(key, read)
    try {
      const accepted = await this.acceptsOpeningSignal(doc, created, undefined, deferred, observe)
      const goal = accepted === true ? await this.readGoal(saved.sessionID) : "unavailable"
      // The Goal gates accounting, not an independently verified idle.
      if (read.idle && !this.signal?.aborted) await this.recordOpeningIdles(doc, read)
      return accepted === "unavailable" ? accepted : !this.signal?.aborted && goal !== "unavailable" && goal?.status !== "active"
    } finally {
      // A joined hook has already returned to the native step. Its failed
      // observation belongs to the receipt, never to the next step.
      this.finishOpeningCheck(key, read, doc)
    }
  }

  /** Synthetic continuations can share the opening's native execution.
   * Check the busy timestamp against dispatch on the opening turn only. */
  async acceptsOpeningSignal(doc: MissionDocV3, created?: number, idle?: OpeningIdle, deferred = false, observe?: (busyAt: number) => void) {
    if (!doc.sessionID || !doc.autonomy || (created !== undefined && doc.autonomy.turns !== 0 && doc.autonomy.sharedBusyAt === undefined)
      || (doc.autonomy.phase !== "working" && doc.autonomy.phase !== "children")) return true
    if (pendingText(doc) !== undefined) return created === undefined
    // A hook can even precede the initial context check. Until dispatch,
    // only a message already in the session can own that execution.
    const saved = doc.pendingInstruction
    const dispatch = saved && openingDispatches.get(saved.messageID)
    let start = this.openingStart(doc)
    if (saved) {
      // Execution events and background work belong to the session even
      // while an ancestor blocks the next wake.
      const key = openingReadKey(this.store.projectToken, doc.id, saved)
      let ack = this.openingAck(doc)
      let recognized = !!ack || doc.acknowledgedOpeningID === saved.messageID
      let reserved: OpeningRead | undefined
      try {
        if (dispatch?.at === undefined) {
          const pending = openingReads.get(key)
          const hasRead = pending?.result || pending?.idle || pending?.checks || pending?.unproved
          const activate = idle && !idle.owned && doc.autonomy.backgroundAt === undefined && !hasRead && !ack?.idle
          if (doc.status !== "running") return false
          // A completion can reach this point before the first ownership
          // scan returns. Reserve the work check, never an isolated wake.
          if (idle?.owned && !hasRead) {
            reserved = pending ?? {}
            reserved.checks = 1
            openingReads.set(key, reserved)
          }
          const owner = await this.store.assertCoordinator(doc, activate ? "activate" : undefined).catch(() => undefined)
          if (!owner) {
            // Relay any authorized hook that joined our reservation while we waited.
            if (reserved?.idle && !reserved.result && reserved.checks === 1) {
              const read = reserved
              ack = this.openingAck(doc)
              const relayed = !!ack || doc.acknowledgedOpeningID === saved.messageID
              if (relayed) read.proof = { created: read.proof?.created ?? ack?.created }
              if (!this.signal?.aborted) {
                if (ack?.idle) {
                  if (!read.idle || ack.idle.observed > read.idle.observed) read.idle = ack.idle
                  ack.idle = undefined
                }
                read.recorded = false
                try {
                  if (relayed && read.proof?.created !== undefined) await this.recordOpeningIdles(doc, read)
                  else await this.openingMessage(doc, saved)
                } finally {
                  reserved = undefined
                  this.finishOpeningCheck(key, read, doc)
                }
                if (!read.restoring && read.proof) return "confirm" as const
              }
            }
            return false
          }
          if (this.sameOpeningTurn(doc, owner.current)) doc = owner.current
          ack = this.openingAck(doc)
          recognized = !!ack || doc.acknowledgedOpeningID === saved.messageID
          start = this.openingStart(doc)
        }
        if (idle) {
          // A native read can await this hook in another Location. Register
          // even the first idle until its session check and write have settled.
          const read: OpeningRead = reserved ?? openingReads.get(key) ?? {}
          let candidate = idle
          if (reserved?.idle && reserved.idle.observed > candidate.observed) candidate = reserved.idle
          if (ack?.idle) {
            if (candidate.observed < ack.idle.observed) {
              if (!reserved) return false
              candidate = ack.idle
            }
            ack.idle = undefined
          }
          if (recognized) read.proof = { created: read.proof?.created ?? ack?.created }
          const otherChecks = (read.checks ?? 0) - (reserved === read ? 1 : 0)
          const joining = Boolean(read.result || read.verifying || otherChecks > 0 || (reserved !== read && read.idle))
          if (read.unproved && candidate.observed < read.unproved.observed) return false
          read.unproved?.discard(false)
          read.unproved = undefined
          if (!read.idle || candidate.observed >= read.idle.observed) {
            const prev = read.idle
            candidate.adopt()
            read.idle = candidate
            if (prev !== candidate) prev?.discard(false)
          }
          if (joining) return false
          read.recorded = false
          if (!reserved) {
            read.checks = 1
            openingReads.set(key, read)
            reserved = read
          }
          let unresolved = false
          try {
            if (dispatch?.at !== undefined || read.confirmed || (recognized && read.proof?.created !== undefined)) await this.recordOpeningIdles(doc, read)
            else await this.openingMessage(doc, saved)
          } finally {
            unresolved = Boolean(read.idle)
            const done = reserved
            reserved = undefined
            this.finishOpeningCheck(key, done, doc)
          }
          // Hand an unresolved observation to the receipt's bounded retries.
          // Even a rejected execution can have proved the opening itself.
          if (!read.restoring && read.proof && (candidate !== idle || unresolved || !read.recorded)) return "confirm" as const
          return read.recorded ? "recorded" as const : false
        }
        if (dispatch?.at === undefined && ack?.created === undefined) {
          const message = await this.openingMessage(doc, saved)
          if (message && message !== "unavailable") start = this.openingStart(doc, undefined, message.created)
          else if (!recognized) return false
        }
      } finally {
        if (reserved) this.finishOpeningCheck(key, reserved, doc)
      }
    }
    if (start === Infinity) return false
    const boundary = await this.verifiedOpeningStart(doc, start, deferred, created === undefined, created, undefined, observe)
    if (typeof boundary !== "number") return boundary
    if (created !== undefined && created < boundary) return false
    return true
  }

  async retryOpeningStart(doc: MissionDocV3, options: { owned?: boolean; wait?: number; allowCleared?: boolean } = {}) {
    const current = await this.store.get(doc.id, true).catch(() => "unavailable" as const)
    if (current === "unavailable") return current
    if (!current || this.signal?.aborted || !this.sameOpeningTurn(doc, current)) return false
    if (!options.owned) {
      const expected = "wait" in options ? options.wait : doc.autonomy?.backgroundAt
      if (current.autonomy?.backgroundAt !== expected
        && !(options.allowCleared && current.autonomy?.backgroundAt === undefined)) return false
    }
    return this.verifiedOpeningStart(current, this.openingStart(current), true)
  }

  private async verifiedOpeningStart(doc: MissionDocV3, start: number, deferred = false, idle = false, created?: number, read?: OpeningRead, observe?: (busyAt: number) => void) {
    if (!doc.sessionID || start === Infinity) return false
    const verifying = read?.verifying
    const info = await this.sessionInfo(Session.ID.make(doc.sessionID), deferred ? false : "signal")
    if (this.signal?.aborted || read?.idle !== verifying) return false
    if (!info) return "unavailable" as const
    if (await this.verifySessionInfo(info, doc.sessionID, doc) === "unavailable") return false
    const busyAt = info.time.busy === undefined ? undefined : DateTime.toEpochMillis(info.time.busy)
    if (busyAt !== undefined && created !== undefined && busyAt > created) return false
    const saved = doc.pendingInstruction
    const current = saved && openingReads.get(openingReadKey(this.store.projectToken, doc.id, saved))
    // Confirmation can retire the dispatch during either native read. Only
    // the exact message's creation time can prove an earlier delivery.
    const provedAt = current?.proof?.created
    const boundary = doc.autonomy?.sharedBusyAt !== undefined || provedAt !== undefined
      ? this.openingStart(doc, busyAt, provedAt)
      : Math.max(start, this.openingStart(doc), current?.openingSince ?? 0)
    const activity = busyAt ?? created
    if (saved && activity !== undefined && activity < boundary) {
      const dispatch = openingDispatches.get(saved.messageID)
      if (read?.idle && dispatch && busyAt !== undefined &&
        (read.idle.owned || doc.autonomy?.backgroundAt !== undefined || dispatch.background)) {
        const owner = await this.store.assertCoordinator(doc).catch(() => undefined)
        if (!owner || this.signal?.aborted || !this.sameOpeningTurn(doc, owner.current)) return false
        if (read.idle !== verifying) return false
        dispatch.background = { busyAt, at: read.idle.owned ? read.idle.at : undefined }
      }
      // Never join our own read.
      if (current?.result || current?.proof || current?.confirmed) return false
      const message = await this.openingMessage(doc, saved)
      if (message === "unavailable") return "unavailable" as const
      if (message?.created === undefined || this.signal?.aborted) return false
      const original = this.openingStart(doc, undefined, message.created)
      if (activity < original) return false
      if (busyAt !== undefined) observe?.(busyAt)
      return read && busyAt !== undefined ? { busyAt } : busyAt ?? original
    }
    if (busyAt === undefined) return boundary
    if (busyAt < boundary) return false
    observe?.(busyAt)
    if (read) return { busyAt }
    if (idle && !saved && doc.autonomy) {
      const { busy, idleAt } = this.activity(info)
      if (busy || (idleAt ?? 0) > doc.autonomy.since) return { busyAt }
    }
    return busyAt
  }

  /** After dispatch or recognition, retries can only confirm the same message. */
  async restoreInstruction(
    observed: MissionDocV3, replay: TreeReplay | undefined,
    emit: (doc: MissionDocV3) => void, retry: (next: TreeReplay) => Promise<void>, mode: "recover" | "release" | "confirm",
    readFailure: "retry" | "rollback",
  ) {
    const { id } = observed
    const saved = observed.pendingInstruction!
    const active = (cur: MissionDocV3 | undefined): cur is MissionDocV3 =>
      cur?.status === "running" && isDeepStrictEqual(cur.pendingInstruction, saved) && cur.sessionID === saved.sessionID
      && activeRun(cur)?.id === saved.runID && this.sameCoordinator(observed, cur)
    const reload = async () => {
      const next = await this.store.get(id, true).catch(() => "unavailable" as const)
      return next === "unavailable" ? next : active(next) ? next : undefined
    }
    // A release may be the only wake. Retry its reads within the shared
    // budget; an explicit Resume can roll back before dispatch instead.
    const initial = await this.store.get(id, true).catch(error => {
      if (!openingDispatches.has(saved.messageID) && (readFailure === "rollback" || !observed.autonomy || error instanceof MissionStoreError)) throw error
      return "unavailable" as const
    })
    if (initial === "unavailable") return { unavailable: observed, readFailed: true }
    if (!active(initial)) return
    let doc: MissionDocV3 = initial
    const read = openingReads.get(openingReadKey(this.store.projectToken, id, saved))
    // A verified finish can replay against the same persisted wait after
    // confirmation. A new wait or a joined hook still needs recording first.
    const pendingIdle = () => read?.idle && (read.idle.pausedWait !== undefined || read.verifying !== read.idle || read.idle.owned || doc.autonomy?.backgroundAt === undefined)
    // The message lock has a single reader. An in-flight idle is neither
    // an unavailable sample nor a reason to spend a confirmation retry.
    let waited = false
    while (read?.checks && read.proof && pendingIdle()) {
      waited = true
      await new Promise<void>(resolve => { read.drained = resolve })
    }
    if (waited) {
      const fresh = await reload()
      if (fresh === "unavailable") return { unavailable: doc }
      if (!fresh) return
      doc = fresh
    }
    const ack = this.openingAck(doc)
    const owner = deliveryOwner(doc)
    const pending = openingDispatches.get(saved.messageID)
    // Keep sampling a joined context while its activity is unresolved.
    // openingMessage retains read.proof even if publication disappears.
    const proof = pending?.confirmed && !read?.proof ? pending : ack
      ?? (doc.acknowledgedOpeningID === saved.messageID ? { created: pending?.created } : undefined)
    if (read && ack?.idle) {
      if (!read.idle || ack.idle.observed > read.idle.observed) read.idle = ack.idle
      ack.idle = undefined
    }
    const inspect = async () => {
      const message = await this.openingMessage(doc, saved)
      return message && pendingIdle() ? "unavailable" as const : message
    }
    if (read && proof) read.proof = { created: read.proof?.created ?? proof.created }
    if (proof && read?.idle) {
      // The final retry can pause the pass. Make the receipt durable on
      // that path even when every check of the idle fails.
      if (ack) this.recognizeOpening(saved.messageID, ack.created, ack.at)
      const owner = await this.store.assertCoordinator(doc).catch(() => undefined)
      if (!owner || !this.sameOpeningTurn(doc, owner.current)) return { unavailable: doc }
      if (proof.created !== undefined) {
        await this.recordOpeningIdles(doc, read)
        if (pendingIdle()) return { unavailable: doc }
      }
    }
    let message = proof?.created !== undefined ? { created: proof.created } : await inspect()
    if (message === "unavailable") return { unavailable: doc }
    if (!message) {
      if (doc.autonomy?.phase === "children") return { blocked: doc }
      if (mode === "confirm" || pending) {
        // The last publication read may beat a post-dispatch session read.
        // Uncertainty preserves the pause, without claiming that activity.
        const uncertain = read?.idle && pending?.monotonicAt !== undefined && read.idle.observed >= pending.monotonicAt
        return pending?.refused && !pending.idle && !uncertain ? { refused: doc } : { blocked: doc }
      }
      const brief = doc.autonomy ? this.autonomousBrief(doc, saved.text, emit) : new OpeningBrief(SessionMessage.ID.make(saved.messageID))
      const delivery = await this.promptMission(doc, saved.text, retry, replay, brief, owner)
      if (delivery === "unavailable") return { unavailable: doc }
      if (delivery === "manual-goal") return { blocked: doc }
      const dispatch = openingDispatches.get(saved.messageID)
      // Classify the attempt before any fallible persistence or readback.
      // A precise receipt or admissible idle supersedes a startup refusal.
      if (dispatch) {
        dispatch.confirmed ||= delivery === "queued"
        dispatch.refused = !dispatch.confirmed && delivery === "refused" && mode === "recover"
      }
      // An ancestor can revoke the send without pausing this document.
      // Preserve the boundary before the message lock releases its copy.
      if (delivery !== "queued" && dispatch?.at !== undefined && doc.autonomy) {
        const openingSince = dispatch.at
        const retained = await this.store.update(id, undefined, cur => {
          if (!this.sameOpeningTurn(doc, cur)) return cur
          return { ...cur, autonomy: { ...cur.autonomy!, openingSince } }
        }, "retry").catch(() => undefined)
        // The shared dispatch still owns the boundary. Keep it through
        // confirmation instead of authorizing a second send on a failed write.
        if (!retained) return { unconfirmed: doc }
        emit(retained)
        // Unloading cancels the caller's wait, not necessarily the queued
        // message. A surviving Location must still allow publication.
        if (delivery === "cancelled" && this.signal?.aborted) return { unconfirmed: doc }
      }
      if (delivery === "refused" && doc.autonomy) {
        if (this.interrupted(doc)) return
        if (!dispatch) return { refused: doc } // Profile refused before dispatch.
        // A lost reply can precede publication. Retry the read, never the send.
        message = await inspect()
        if (!message || message === "unavailable") {
          await setImmediate()
          message = await inspect()
        }
        if (message === "unavailable" || !message) return { unconfirmed: doc }
      } else if (delivery !== "queued") return
    }
    let hold = false
    if (message && doc.autonomy) {
      // Recognition proves delivery, not current ownership. Never change
      // profiles or send again while checking a known message.
      this.recognizeOpening(saved.messageID, message.created, ack?.at)
      const check = await this.autonomousAdmission({ ...doc, profiles: undefined }, { owner })
      if (check === "unavailable") return { unavailable: doc }
      if (check === "manual-goal" || (replay && check !== "ready")) return { blocked: doc }
      // A suspended ancestor defers admission beyond the shared retry.
      // Keep the proof on the exact opening until the next release.
      hold = check !== "ready"
    }
    if (pendingIdle() || read?.result) return { unavailable: doc }
    // The exact ID may have been delivered before a refused duplicate.
    // Its timestamp identifies that original execution, not the later attempt.
    const { at, created } = openingDispatches.get(saved.messageID) ?? ack ?? {}
    const dispatchAt = at !== undefined && created !== undefined && created < at ? undefined : at
    if (hold && doc.acknowledgedOpeningID === saved.messageID &&
      (created === undefined || created === doc.autonomy?.openingSince)) return
    // Work can predate the receipt itself or have survived a reload.
    // Recover its native boundary when no in-process reader observed it.
    let waitSince = read?.waitSince ?? this.openingAck(doc)?.waitSince ?? ack?.waitSince
    const resolveWaitSince = async (target: MissionDocV3) => {
      waitSince = read?.waitSince ?? this.openingAck(target)?.waitSince ?? ack?.waitSince
      if (waitSince !== undefined || target.autonomy?.backgroundAt === undefined) return true
      const info = await this.verifiedSession(saved.sessionID, target, undefined, true)
      if (info === "unavailable" || pendingIdle() || read?.result) return false
      waitSince = read?.waitSince ?? Math.min(target.autonomy.backgroundAt, this.activity(info).busyAt ?? Infinity)
      return true
    }
    if (created !== undefined && !await resolveWaitSince(doc)) return { unavailable: doc }
    if (hold && created !== undefined) this.rememberOpening(doc, dispatchAt, created, undefined, owner)
    let delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince)
    if (delivered && typeof delivered === "object" && "verify" in delivered) {
      doc = delivered.verify
      if (!await resolveWaitSince(doc)) return { unavailable: doc }
      delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince)
      if (delivered && typeof delivered === "object" && "verify" in delivered) return { unavailable: doc }
    }
    if (delivered === "unavailable") {
      // The exact message was recognized or positively queued. Share its
      // proof before releasing the message lock to a peer or a bounded retry.
      this.rememberOpening(doc, dispatchAt, created, undefined, owner)
      return { unavailable: doc }
    }
    if (delivered) {
      // Capture the committed confirmation so any in-flight or replacement
      // idle still attached to this read replays against it.
      if (read) {
        read.confirmed = delivered
        const info = openingDispatches.get(saved.messageID)
        read.openingSince = info?.created ?? info?.at ?? read.openingSince
      }
      return { delivered }
    }
  }

  private async confirmInstruction(doc: MissionDocV3, saved: NonNullable<MissionDocV3["pendingInstruction"]>,
    emit: (doc: MissionDocV3) => void, hold: boolean, dispatchAt?: number, created?: number, waitSince?: number) {
    if (!doc.autonomy && this.signal?.aborted) return
    // Resume acknowledges earlier outcomes, even while the original
    // dispatch is still shared. Its execution can predate that Resume.
    const since = Math.max(doc.autonomy?.since ?? 0, dispatchAt ?? 0)
    let verify: MissionDocV3 | undefined
    const updated = await this.store.confirmOpening(doc.id, cur => {
      if (!doc.autonomy) {
        if (!isDeepStrictEqual(cur.pendingInstruction, saved) || !this.sameCoordinator(doc, cur) || activeRun(cur)?.id !== saved.runID) return cur
        return { ...cur, pendingInstruction: undefined }
      }
      if (!this.sameOpeningTurn(doc, cur)) return cur
      // Publish the new execution boundary with the queue receipt so a peer
      // cannot mistake the old daemon's inactivity for this prompt's end.
      const autonomy = cur.autonomy!
      // A concurrent hook may have persisted backgroundAt without a native
      // busyAt after our initial read. Abort cleanly so the caller verifies it.
      if (created !== undefined && waitSince === undefined && autonomy.backgroundAt !== undefined) {
        verify = cur
        throw new Error("verify opening background")
      }
      const held = hold || this.interrupted(cur)
      const openingSince = held || created !== undefined ? this.openingStart(cur, undefined, created) : dispatchAt ?? autonomy.openingSince
      const confirmed = { ...autonomy, openingSince }
      const dispatch = openingDispatches.get(saved.messageID)
      // The old wait can share the millisecond of a successful requeue.
      // Only a hook verified against this send can renew that wait.
      if (openingSince !== undefined && autonomy.backgroundAt !== undefined) {
        const inherited = dispatchAt === autonomy.backgroundAt && dispatch?.monotonicAt !== undefined && !dispatch.idle
        if (inherited || (waitSince ?? autonomy.backgroundAt) < openingSince) confirmed.backgroundAt = undefined
      }
      // The acknowledgement survives Location unload. A reserved user
      // interrupt still owns the pause, even while its FIFO handler waits.
      if (held) {
        return { ...cur, acknowledgedOpeningID: saved.messageID, autonomy: confirmed }
      }
      const work = dispatch?.background
      confirmed.since = since
      if (work && created !== undefined && openingSince !== undefined && work.busyAt >= openingSince) {
        confirmed.backgroundAt = work.at === undefined ? undefined : renewedBackgroundAt(autonomy, work.at)
      }
      return { ...cur, pendingInstruction: undefined, autonomy: confirmed }
    }, cur => this.interrupted(cur)).catch(error => {
      if (verify) return { verify } as const
      if (!doc.autonomy) throw error
      return "unavailable" as const
    })
    if (updated === "unavailable" || "verify" in updated) return updated
    emit(updated)
    // The execution can finish before either context recognition or the
    // queue acknowledgement. Recheck only the execution we just confirmed.
    if (doc.autonomy && updated.status === "running" && !updated.pendingInstruction
      && updated.sessionID === saved.sessionID && activeRun(updated)?.id === saved.runID
      && updated.autonomy?.since === since && updated.autonomy.turns === doc.autonomy.turns
      && (updated.autonomy.phase === "working" || updated.autonomy.phase === "children")) {
      return updated
    }
  }

  /** A native control read can await the launch itself. Recheck the pass
   * during replay, when the reservation's actual outcome is visible. */
  async promptMission(
    mission: MissionDocV3, text: string, retry: (replay: TreeReplay) => Promise<unknown>, replay?: TreeReplay, brief?: OpeningBrief,
    owner?: DeliveryOwner,
  ): Promise<"queued" | "cancelled" | "deferred" | "revoked" | "refused" | "unavailable" | "manual-goal"> {
    const freshRunID = brief && mission.autonomy && !mission.pendingInstruction ? activeRun(mission)?.id : undefined
    if (!mission.sessionID || mission.status !== "running") {
      this.clearOpeningReservation(freshRunID)
      return "cancelled"
    }
    const key = `${this.store.projectToken}:${mission.id}`
    const pending = pendingPrompts.get(key) ?? new Set<AbortController>()
    pendingPrompts.set(key, pending)
    const controller = brief ?? new AbortController()
    pending.add(controller)
    const release = brief ? this.store.watchOpening(mission.id, controller) : undefined
    const revoke = () => controller.abort("pause")
    if (brief && mission.autonomy) {
      if (this.signal?.aborted) revoke()
      else this.signal?.addEventListener("abort", revoke, { once: true })
    }
    let deferred = false
    let handoff = false
    try {
      if (controller.signal.aborted) return "revoked"
      const admission = await withMissionLifecycleLock(this.store.projectToken, mission.id, async () => {
        // Retry the admission read, never the opening itself.
        const doc = brief
          ? await this.store.get(mission.id, true).catch(() => "unavailable" as const)
          : await this.store.get(mission.id, !!replay)
        if (doc === "unavailable") return doc
        if (doc?.status === "running" && (doc.parentID || brief?.messageID)) {
          return this.store.assertCoordinator(doc, brief ? "activate" : "notify", brief).catch(error => {
            if (error instanceof MissionAncestorConflict && !error.stopping) {
              // Suspension may predate path registration. Record the same
              // revocation as a suspension during the native send.
              brief?.abort("pause")
              return "refused" as const
            }
            if (brief && !(error instanceof MissionStoreError)) return "unavailable" as const
            return error instanceof MissionStoreError && error.code === "conflict" ? undefined : "refused" as const
          })
        }
        return { current: doc, suspendedCalendar: false }
      }, { replay, duringControl: async () => {
        deferred = deferForTree(this.store.projectToken, mission.id, retry)
        return undefined
      } })
      if (mission.autonomy && brief && this.interrupted(mission)) revoke()
      if (deferred) return "deferred"
      if (mission.autonomy && brief?.signal.reason === "pause") return "revoked"
      if (admission === "refused" || admission === "unavailable") {
        handoff = !this.signal?.aborted
        return admission
      }
      if (!admission) return "cancelled"
      const { current, suspendedCalendar } = admission
      if (current?.status !== "running" || current.sessionID !== mission.sessionID
        || activeRun(current)?.id !== activeRun(mission)?.id) return "cancelled"
      const signal = this.signal ? AbortSignal.any([controller.signal, this.signal]) : controller.signal
      const sessionID = Session.ID.make(mission.sessionID)
      const saved = mission.pendingInstruction
      const restoring = saved && brief?.messageID === saved.messageID
      if (brief && current.autonomy) {
        if (!canSettleOpening(current) || !isDeepStrictEqual(current.pendingInstruction, saved)) return "cancelled"
        const check = await this.autonomousAdmission(current, { owner })
        // The event FIFO may be waiting behind another session's usage.
        // Revoke while the opening still owns its message and controller.
        if (this.interrupted(current)) revoke()
        if (signal.aborted) return signal.reason === "pause" ? "revoked" : "cancelled"
        if (check === "manual-goal" || check === "unavailable" || check === "refused") {
          handoff = !this.signal?.aborted
          return check
        }
        if (check !== "ready") return "cancelled"
      } else if (restoring || suspendedCalendar) {
        if (suspendedCalendar && (current.goal?.childWait || current.pendingStopSessionIDs
          || !activeRun(current))) return "cancelled"
        // The coordinator inventory can race a replacement. Verify the goal
        // last, while the opening still watches its ancestry.
        if (restoring && !isDeepStrictEqual(current.pendingInstruction, saved)) return "cancelled"
        const goalID = restoring ? saved.goalID : current.goal?.goalID
        const checkGoal = async () => {
          const live = await this.readGoal(sessionID)
          if (signal.aborted) return "blocked" as const
          if (live === "unavailable") return live
          if (live?.status !== "active" || (goalID ? live.id !== goalID : !issuedGoal(current, live) && !matchesOpening(current, live))) return "blocked" as const
          return "ready" as const
        }
        const profile = restoring && current.profiles?.coordinator
        if (profile) {
          const info = await this.verifiedSession(sessionID, current)
          if (info === "unavailable") return info
          const denied = await this.switchExecution(info, profile, checkGoal)
          if (denied) return denied === "blocked" ? "cancelled" : denied
        }
        const verified = await checkGoal()
        if (verified !== "ready") return verified === "blocked" ? "cancelled" : verified
      }
      // Profile and Goal verification may outlive an earlier execution.
      // Only activity starting at dispatch belongs to this opening.
      if (brief && current.autonomy) {
        // A peer may have proved delivery inside the last Goal read.
        // Keep its execution boundary, including an undated receipt.
        if (restoring) {
          const read = openingReads.get(openingReadKey(this.store.projectToken, current.id, saved))
          if (read?.idle || read?.result) return "unavailable"
          if (read?.proof) return "queued"
        }
        const key = restoring ? saved.messageID : activeRun(current)?.id
        if (key) openingDispatches.set(key, { at: this.now(), monotonicAt: nextObservation() })
      }
      const prompt = this.ctx.session.prompt({
        sessionID, text, delivery: "queue", ...(suspendedCalendar ? { resume: false } : {}),
        ...(brief?.messageID ? { id: brief.messageID } : {}),
      }).pipe(Effect.as(true))
      const sent = await this.runSafe(brief ? Effect.provideService(prompt, Scheduler.Scheduler, brief.scheduler) : prompt, false, signal)
      if (sent) return "queued"
      // A fresh autonomous opening has no stored receipt. Publication can
      // trail a lost reply; retry only the lookup, never the prompt.
      if (!signal.aborted && current.autonomy && !saved && brief?.messageID) {
        const opening = { sessionID, messageID: brief.messageID }
        let accepted = await this.recognizesOpening(opening, signal)
        if (!accepted && !signal.aborted) {
          await setImmediate()
          accepted = await this.recognizesOpening(opening, signal)
        }
        if (accepted && !signal.aborted) return "queued"
      }
      if (!signal.aborted) return "refused"
      return signal.reason === "pause" ? "revoked" : "cancelled"
    } finally {
      if (!deferred && !handoff) this.clearOpeningReservation(freshRunID)
      this.signal?.removeEventListener("abort", revoke)
      release?.()
      pending.delete(controller)
      if (!pending.size) pendingPrompts.delete(key)
    }
  }

  private async sessionInfo(id: Session.ID, retry: boolean | "signal") {
    const read = () => this.runSafe(this.ctx.session.get({ sessionID: id }).pipe(Effect.map(value => value as Session.Info | undefined)), undefined)
    const info = await read() ?? (retry && !this.signal?.aborted ? await read() : undefined)
    if (info || retry !== "signal" || this.signal?.aborted) return info
    // Let publication complete before the last read. A failed identity
    // check below never retries, and an unavailable sample proves nothing.
    await setImmediate()
    return read()
  }

  /** Retry only the initial read. A refused switch cannot authorize a wake. */
  async applyExecution(sessionID: string, execution: MissionExecutionV3 | undefined, retryRead = false): Promise<void | "unavailable"> {
    if (!execution?.agent && !execution?.model) return
    const info = await this.sessionInfo(Session.ID.make(sessionID), retryRead)
    if (!info || info.id !== sessionID) return "unavailable"
    if (await this.switchExecution(info, execution)) return "unavailable"
  }

  private async switchExecution(
    info: Session.Info, execution: MissionExecutionV3, check?: () => Promise<"ready" | "blocked" | "unavailable" | "manual-goal">,
  ): Promise<void | "blocked" | "unavailable" | "manual-goal" | "refused"> {
    const id = info.id
    const { agent, model } = executionCreateFields(execution)
    if (agent && info.agent !== agent) {
      const gate = check && await check()
      if (gate && gate !== "ready") return gate
      if (!await this.runSafe(this.ctx.session.switchAgent({ sessionID: id, agent }).pipe(Effect.as(true)), false)) return "refused"
    }
    if (model && (info.model?.providerID !== model.providerID || info.model?.id !== model.id || info.model?.variant !== model.variant)) {
      const gate = check && await check()
      if (gate && gate !== "ready") return gate
      if (!await this.runSafe(this.ctx.session.switchModel({ sessionID: id, model }).pipe(Effect.as(true)), false)) return "refused"
    }
  }

  /** One retry for an unavailable read and one for a concurrent idle. Tree
   * reservations already coalesce their own hooks and invalidate via current. */
  async idleActivity(missionID: string, sessionID: string, goal: Goal.State | null, current?: () => boolean) {
    const read = { renewed: false }
    const key = `${this.store.projectToken}:${missionID}`
    if (!current) idleReads.set(key, read)
    try {
      let failed = false
      const sample = async () => {
        const activity = await this.sessionActivity(sessionID)
        if (activity !== "unavailable" || failed || (current && !current())) return activity
        failed = true
        return this.sessionActivity(sessionID)
      }
      let activity = await sample()
      if (read.renewed) activity = await sample()
      if (activity === "unavailable" || (current && !current())) return
      const retried = failed || read.renewed
      if (retried) {
        // A replacement may have appeared while the second session read was in flight.
        const live = await this.readGoal(sessionID)
        if (live === "unavailable" || (current && !current())) return
        // A hook can overtake a paused goal's removal. Settle the live outcome,
        // never the failure from the obsolete snapshot or a replacement goal.
        if (read.renewed && !live) goal = live
        else if (live?.id !== goal?.id || live?.status !== goal?.status || live?.updatedAt !== goal?.updatedAt) return
      }
      return { ...activity, notified: read.renewed, retried, goal }
    } finally {
      if (!current) idleReads.delete(key)
    }
  }

  async verifiedSession(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string, retryRead = false): Promise<Session.Info | "unavailable"> {
    const info = await this.sessionInfo(Session.ID.make(sessionID), retryRead)
    if (!info || (expectedDirectory !== undefined && info.location?.directory !== expectedDirectory)) return "unavailable"
    return this.verifySessionInfo(info, sessionID, owner)
  }

  private async verifySessionInfo(info: Session.Info, sessionID: string, owner?: MissionDocV3): Promise<Session.Info | "unavailable"> {
    const marker = info.metadata?.["codenomad.mission"]
    if (owner) {
      if (info.id !== sessionID || !ownedByProject(info.projectID, info.location?.directory, owner.projectID, owner.projectCanonical)) {
        return "unavailable"
      }
      if (sessionID === owner.sessionID && owner.adoptedMarkerID) {
        if (coordinatorMarkerID(marker) !== owner.adoptedMarkerID) return "unavailable"
      } else if (marker !== undefined && (!Predicate.isObject(marker) || marker.missionID !== owner.id)) return "unavailable"
    }
    if (owner && info.parentID) {
      // A migrated coordinator may itself be a child of the parent Mission's coordinator.
      const expected = sessionID !== owner.sessionID ? owner.sessionID
        : owner.nativeParentSessionID !== undefined ? owner.nativeParentSessionID
        : owner.parentID && (await this.store.get(owner.parentID))?.sessionID
      if (info.parentID !== expected) return "unavailable"
    }
    return info
  }

  /** An event may be the only delivery to a surviving Location. Retry the
   * session read once, never a failed identity check or the event itself. */
  async ownsEventSession(sessionID: string, owner: MissionDocV3, directory: string) {
    return await this.verifiedSession(sessionID, owner, directory, true) !== "unavailable"
  }

  sameCoordinator(before: MissionDocV3, after: MissionDocV3) {
    return before.sessionID === after.sessionID && before.adoptedMarkerID === after.adoptedMarkerID
      && before.nativeParentSessionID === after.nativeParentSessionID
  }

  /** Whether the session is executing (its latest execution started after the previous one ended), and when it last went idle. */
  async sessionActivity(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string): Promise<{
    busy: boolean; busyAt?: number; idleAt?: number; outcome?: Session.Info["outcome"]
  } | "unavailable"> {
    const info = await this.verifiedSession(sessionID, owner, expectedDirectory)
    if (info === "unavailable") return info
    return this.activity(info)
  }

  private activity(info: Session.Info) {
    const busyAt = info.time.busy === undefined ? undefined : DateTime.toEpochMillis(info.time.busy)
    const idleAt = info.time.idle === undefined ? undefined : DateTime.toEpochMillis(info.time.idle)
    return { busy: busyAt !== undefined && (idleAt === undefined || busyAt > idleAt), busyAt, idleAt, outcome: info.outcome }
  }

  terminalOutcome(doc: MissionDocV3, activity: { idleAt?: number; busyAt?: number; outcome?: Session.Info["outcome"] }) {
    const start = this.openingStart(doc, activity.busyAt)
    // Resume acknowledges any earlier failure or interruption.
    if (activity.idleAt === undefined || activity.idleAt <= Math.max(start, doc.autonomy!.since)
      || (activity.busyAt ?? start) < start || (activity.busyAt ?? start) > activity.idleAt) return
    if (activity.outcome === "failed" || activity.outcome === "interrupted") return activity.outcome
  }

  async interruptAssignedSession(sessionID: string, owner: MissionDocV3, retryBusy = false) {
    const info = await this.verifiedSession(sessionID, owner, undefined, true)
    if (info === "unavailable") return false
    const before = this.activity(info)
    if (sessionID === owner.sessionID) markGoalControl(this.store.projectToken, owner.id, "interrupt")
    if (!retryBusy || !before.busy) return this.interruptSession(sessionID)
    if (await this.interruptSession(sessionID)) return true
    // The failed pass still holds the assignment reservation. Retry only
    // while the same native execution and its parent are both verified.
    const current = await this.sessionActivity(sessionID, owner)
    if (current === "unavailable" || !current.busy || current.busyAt !== before.busyAt) return false
    return this.interruptSession(sessionID)
  }

  async interruptSession(sessionID: string): Promise<boolean> {
    const result = await this.runSafe(this.ctx.session.interrupt({ sessionID: Session.ID.make(sessionID) }), undefined)
    if (!result) return false
    if (result.interrupted) return true
    // A previous attempt can already have interrupted this session.
    const activity = await this.sessionActivity(sessionID)
    return activity !== "unavailable" && !activity.busy
  }

  removeSession(sessionID: string): Promise<void> {
    return this.runSafe(
      this.ctx.session.remove({ sessionID: Session.ID.make(sessionID) }).pipe(Effect.as(undefined)),
      undefined,
    )
  }
}
