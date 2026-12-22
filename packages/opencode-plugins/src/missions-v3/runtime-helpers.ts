import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Automation } from "@opencode/schema/automation"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { DateTime, Effect } from "effect"
import { newPass, sameDeliveryOwner, type DeliveryOwner } from "./autonomy-state"
import { hasActiveAutonomyPass, hasSettledWork } from "./delivery-decision"
import { moveCoordinatorSession } from "./coordinator-move"
import { MissionGoalBridge, type ArmGoalResult } from "./goal-bridge"
import { clearLiveBackground, preserveInherited } from "./opening-ack"
import type { OpeningBrief } from "./opening-brief"
import { MissionOpeningTracker } from "./opening-tracker"
import { buildOpeningPrompt } from "./runtime-format"
import { MissionInstructionDriver, type PromptMissionOutcome } from "./runtime-instruction"
import {
  childInterrupts, pendingPrompts, withMissionLifecycleLock, type OpeningIdle, type TreeReplay,
} from "./runtime-locks"
import { type CalendarPlan } from "./schedule-rules"
import { MissionScheduleSync } from "./schedule-sync"
import {
  type Autonomy,
  type MissionDocV3,
  type MissionExecutionV3,
  type MissionScheduleV3,
} from "./schema"
import { MissionSessionBridge } from "./session-bridge"
import { MissionStoreError, openingDispatches, type MissionStoreV3 } from "./store"

export * from "./runtime-format"
export {
  isRestartResumable, issuedGoal, openingBinding, matchesOpening, goalSnapshot,
  type ArmGoalResult,
} from "./goal-bridge"
export {
  oneShotDeadline, isRunningShellPass, lastPassOutcome, dueCallers, firstLaunchStatus,
  matchesRegistrationName, newScheduleGeneration, reactivatedSchedules, type DueCaller,
} from "./schedule-rules"

type BeginPass = (runID: string | undefined, now: number, tokenBudget?: number) => Autonomy

export class MissionNativeBridge {
  private readonly goalBridge: MissionGoalBridge
  private readonly scheduleSync: MissionScheduleSync
  private readonly sessions: MissionSessionBridge
  private readonly openings: MissionOpeningTracker
  private readonly instructions: MissionInstructionDriver

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly now: () => number,
    private readonly signal?: AbortSignal,
  ) {
    const runSafe = <A>(effect: Effect.Effect<A, unknown>, fallback: A, signal = this.signal) =>
      this.runSafe(effect, fallback, signal)
    this.goalBridge = new MissionGoalBridge(
      ctx, store, now, runSafe,
      (sessionID, execution, retryRead) => this.applyExecution(sessionID, execution, retryRead), signal,
    )
    this.scheduleSync = new MissionScheduleSync(
      ctx, store, now, runSafe, sessionID => this.removeSession(sessionID), signal,
    )
    this.sessions = new MissionSessionBridge(
      ctx, store, runSafe, sessionID => this.readGoal(sessionID),
      (doc, busyAt, created) => this.openingStart(doc, busyAt, created), signal,
    )
    this.openings = new MissionOpeningTracker(
      ctx, store, runSafe, sessionID => this.readGoal(sessionID), this.sessions, signal,
    )
    this.instructions = new MissionInstructionDriver({
      ctx, store, openings: this.openings, sessions: this.sessions, now, signal,
      runSafe,
      readGoal: sessionID => this.readGoal(sessionID),
      verifiedSession: (sessionID, owner, expectedDirectory, retryRead) => this.verifiedSession(sessionID, owner, expectedDirectory, retryRead),
      interrupted: (doc, since) => this.interrupted(doc, since),
      openingStart: (doc, busyAt, created) => this.openingStart(doc, busyAt, created),
      purgeOpening: doc => this.purgeOpening(doc),
      autonomousBrief: (doc, text, emit) => this.autonomousBrief(doc, text, emit),
      sameCoordinator: (a, b) => this.sameCoordinator(a, b),
      sameOpeningTurn: (before, current, pausedWait, owner) => this.sameOpeningTurn(before, current, pausedWait, owner),
      autonomousAdmission: (doc, options) => this.autonomousAdmission(doc, options),
      clearOpeningReservation: runID => this.clearOpeningReservation(runID),
      promptMission: (mission, text, retry, replay, brief, owner, onInvalidate) =>
        this.promptMission(mission, text, retry, replay, brief, owner, onInvalidate),
    })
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
    return this.goalBridge.readGoal(sessionID)
  }

  sendGoalCommand(sessionID: string, text: string): Promise<boolean> {
    return this.goalBridge.sendGoalCommand(sessionID, text)
  }

  observeActivation(mission: MissionDocV3, live: Goal.State): Promise<ArmGoalResult> {
    return this.goalBridge.observeActivation(mission, live)
  }

  noteForeignActivation(mission: MissionDocV3, live: Goal.State): Promise<MissionDocV3 | undefined> {
    return this.goalBridge.noteForeignActivation(mission, live)
  }

  checkChildWake(doc: MissionDocV3, active: Goal.State) {
    return this.goalBridge.checkChildWake(doc, active)
  }

  repairChildWake(doc: MissionDocV3, active: Goal.State) {
    return this.goalBridge.repairChildWake(doc, active)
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

  armGoal(
    mission: MissionDocV3,
    prefetchedLive?: Goal.State | null | "unavailable",
    recovery?: { boot?: string },
    adoptActive = false,
  ): Promise<ArmGoalResult> {
    return this.goalBridge.armGoal(mission, prefetchedLive, recovery, adoptActive)
  }

  readControlGoal(mission: MissionDocV3) {
    return this.goalBridge.readControlGoal(mission)
  }

  controlGoal(
    mission: MissionDocV3, live: Goal.State | null | undefined,
    control: { action: "stop" } | { action: "pause"; onSent(sessionID: string, goalID: string): void },
  ) {
    return this.goalBridge.controlGoal(mission, live, control)
  }

  clearGoalCommand(mission: MissionDocV3, expected?: string | Goal.State | null) {
    return this.goalBridge.clearGoalCommand(mission, expected)
  }

  clearGoal(mission: MissionDocV3, expected?: string | Goal.State | null, retryOnFailure = false): Promise<MissionDocV3> {
    return this.goalBridge.clearGoal(mission, expected, retryOnFailure)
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
    onChecked?: (doc: MissionDocV3, remaining: boolean) => Promise<void>,
    locked = false,
    onDeferred?: (done: Promise<unknown>) => void,
  ) {
    return this.scheduleSync.hasFutureLaunch(child, onChecked, locked, onDeferred)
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

  moveCoordinator(
    mission: MissionDocV3, sessionID: string, inventory: readonly Automation.Info[],
    caller?: { scheduleID: string; origin?: string },
    repaired?: (doc: MissionDocV3) => Promise<void>,
  ): Promise<MissionDocV3> {
    return moveCoordinatorSession(this.store, this.scheduleSync, mission, sessionID, inventory, caller, repaired)
  }

  pendingGoalClear(doc: MissionDocV3, replay?: TreeReplay): MissionDocV3["pendingGoalClear"] {
    return this.goalBridge.pendingGoalClear(doc, replay)
  }

  finishGoalClear(mission: MissionDocV3): Promise<MissionDocV3> {
    return this.goalBridge.finishGoalClear(mission)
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

  interrupted(doc: MissionDocV3, since = doc.autonomy?.since) {
    if (since === undefined) return false
    for (const event of childInterrupts) {
      if (event.projectToken === this.store.projectToken && event.sessionID === doc.sessionID && event.created >= since) return true
    }
    return false
  }

  async autonomousAdmission(doc: MissionDocV3, options: {
    since?: number; waiting?: MissionDocV3; sharedBusyAt?: number; owner?: DeliveryOwner
  } = {}) {
    if (!doc.autonomy) return "blocked"
    const { since = doc.autonomy.since, waiting, sharedBusyAt, owner } = options
    const { sessionID } = doc
    if (!sessionID || this.signal?.aborted || hasSettledWork(doc)) return "blocked"
    const checked = await this.store.assertCoordinator(doc).catch(error =>
      error instanceof MissionStoreError && error.code === "conflict" ? (owner ? "changed" as const : "blocked" as const) : "unavailable" as const)
    if (typeof checked === "string") return checked
    if (owner && (!sameDeliveryOwner(checked.current, owner)
      || (doc.pendingInstruction && !isDeepStrictEqual(checked.current.pendingInstruction, doc.pendingInstruction)))) {
      return "changed"
    }
    if (owner) preserveInherited(owner, checked.inherited)
    if (checked.current.status !== "running" || !checked.current.autonomy || hasSettledWork(checked.current)) {
      clearLiveBackground(this.store.projectToken, doc)
      return "blocked"
    }
    return this.store.verifyWakePath(checked.current, async () => {
      const info = await this.verifiedSession(sessionID, checked.current, undefined, true)
      if (info === "unavailable") return info
      const dispatch = doc.pendingInstruction && openingDispatches.get(doc.pendingInstruction.messageID)
      if (dispatch?.confirmed && dispatch.background) {
        const busyAt = info.time.busy !== undefined && DateTime.toEpochMillis(info.time.busy)
        if (busyAt !== dispatch.background.busyAt) clearLiveBackground(this.store.projectToken, doc)
      }
      if (this.interrupted(doc, since)) {
        clearLiveBackground(this.store.projectToken, doc)
        return "blocked" as const
      }
      const checkExecution = (session: Session.Info) => {
        const activity = this.sessions.activity(session)
        if (activity.busyAt !== sharedBusyAt) return "changed" as const
        if (!activity.busy) return "ended" as const
      }
      if (sharedBusyAt !== undefined) {
        const denied = checkExecution(info)
        if (denied) return denied
      }
      // A child report may beat the terminal event to the parent's lock.
      if (waiting) {
        const outcome = this.terminalOutcome(waiting, this.sessions.activity(info))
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
        const denied = await this.sessions.switchExecution(info, profile, checkGoal)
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
    if (!hasActiveAutonomyPass(doc) || await this.autonomousAdmission(doc) !== "ready") return false
    return this.runSafe(this.ctx.session.prompt({
      sessionID: Session.ID.make(doc.sessionID), text: buildOpeningPrompt(doc, "Resume"), delivery: "queue",
    }).pipe(Effect.as(true)), false)
  }

  failedDelivery(missionID: string) {
    const store = this.store.forFailedDelivery(missionID)
    return { store, native: new MissionNativeBridge(this.ctx, store, this.now, this.signal) }
  }

  openingStart(doc: MissionDocV3, busyAt?: number, created?: number) {
    return this.openings.openingStart(doc, busyAt, created)
  }

  releaseOpening(doc: MissionDocV3, force = false) {
    return this.openings.releaseOpening(doc, force)
  }

  private purgeOpening(doc: MissionDocV3) {
    this.openings.releaseOpening(doc, true)
  }

  autonomousBrief(doc: MissionDocV3, text: string, emit: (doc: MissionDocV3) => void) {
    return this.openings.autonomousBrief(doc, text, emit)
  }

  sameOpeningTurn(before: MissionDocV3, current: MissionDocV3, pausedWait?: number, owner?: DeliveryOwner) {
    return this.openings.sameOpeningTurn(before, current, pausedWait, owner)
  }

  matchesOpeningCompletion(
    before: MissionDocV3, current: MissionDocV3, busyAt?: number,
    options: { owned?: boolean; wait?: number; allowCleared?: boolean; pausedWait?: number; owner?: DeliveryOwner } = { wait: before.autonomy?.backgroundAt },
  ) {
    return this.openings.matchesOpeningCompletion(before, current, busyAt, options)
  }

  ownsExecution(doc: MissionDocV3, created: number, deferred = false, observe?: (busyAt: number) => void, resolvedParent?: string | null) {
    return this.openings.ownsExecution(doc, created, deferred, observe, resolvedParent)
  }

  acceptsOpeningSignal(doc: MissionDocV3, created?: number, idle?: OpeningIdle, deferred = false, observe?: (busyAt: number) => void) {
    return this.openings.acceptsOpeningSignal(doc, created, idle, deferred, observe)
  }

  retryOpeningStart(doc: MissionDocV3, options: { owned?: boolean; wait?: number; allowCleared?: boolean } = {}) {
    return this.openings.retryOpeningStart(doc, options)
  }

  /** After dispatch or recognition, retries can only confirm the same message. */
  restoreInstruction(
    observed: MissionDocV3, replay: TreeReplay | undefined,
    emit: (doc: MissionDocV3) => void, retry: (next: TreeReplay) => Promise<void>, mode: "recover" | "release" | "confirm",
    readFailure: "retry" | "rollback",
  ) {
    return this.instructions.restoreInstruction(observed, replay, emit, retry, mode, readFailure)
  }

  /** A native control read can await the launch itself. Recheck the pass
   * during replay, when the reservation's actual outcome is visible. */
  promptMission(
    mission: MissionDocV3, text: string, retry: (replay: TreeReplay) => Promise<unknown>, replay?: TreeReplay, brief?: OpeningBrief,
    owner?: DeliveryOwner, onInvalidate?: () => void,
  ): Promise<PromptMissionOutcome> {
    return this.instructions.promptMission(mission, text, retry, replay, brief, owner, onInvalidate)
  }

  applyExecution(sessionID: string, execution: MissionExecutionV3 | undefined, retryRead = false): Promise<void | "unavailable"> {
    return this.sessions.applyExecution(sessionID, execution, retryRead)
  }

  idleActivity(missionID: string, sessionID: string, goal: Goal.State | null, current?: () => boolean) {
    return this.sessions.idleActivity(missionID, sessionID, goal, current)
  }

  verifiedSession(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string, retryRead = false): Promise<Session.Info | "unavailable"> {
    return this.sessions.verifiedSession(sessionID, owner, expectedDirectory, retryRead)
  }

  ownsEventSession(sessionID: string, owner: MissionDocV3, directory: string) {
    return this.sessions.ownsEventSession(sessionID, owner, directory)
  }

  sameCoordinator(before: MissionDocV3, after: MissionDocV3) {
    return this.sessions.sameCoordinator(before, after)
  }

  sessionActivity(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string): Promise<{
    busy: boolean; busyAt?: number; idleAt?: number; outcome?: Session.Info["outcome"]
  } | "unavailable"> {
    return this.sessions.sessionActivity(sessionID, owner, expectedDirectory)
  }

  terminalOutcome(doc: MissionDocV3, activity: { idleAt?: number; busyAt?: number; outcome?: Session.Info["outcome"] }) {
    return this.sessions.terminalOutcome(doc, activity)
  }

  interruptAssignedSession(sessionID: string, owner: MissionDocV3, retryBusy = false) {
    return this.sessions.interruptAssignedSession(sessionID, owner, retryBusy)
  }

  interruptSession(sessionID: string): Promise<boolean> {
    return this.sessions.interruptSession(sessionID)
  }

  removeSession(sessionID: string): Promise<void> {
    return this.sessions.removeSession(sessionID)
  }
}
