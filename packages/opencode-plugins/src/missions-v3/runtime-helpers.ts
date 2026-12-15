import { setImmediate } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Automation } from "@opencode/schema/automation"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { DateTime, Effect, Scheduler } from "effect"
import { activeRun, canSettleOpening, deliveryOwner, newPass, sameDeliveryOwner, type DeliveryOwner } from "./autonomy"
import { moveCoordinatorSession } from "./coordinator-move"
import { MissionGoalBridge, issuedGoal, matchesOpening, type ArmGoalResult } from "./goal-bridge"
import {
  applyConfirmOpening, classifyOpeningOwner, clearLiveBackground, preserveInherited, retainOpeningProof, validAckBackground,
} from "./opening-ack"
import { OpeningBrief } from "./opening-brief"
import { MissionOpeningTracker } from "./opening-tracker"
import { type Withdrawals } from "./registration-batches"
import { buildOpeningPrompt } from "./runtime-format"
import {
  childInterrupts, deferForTree, nextObservation, pendingPrompts,
  openingReadKey, openingReads, withMissionLifecycleLock,
  type OpeningIdle, type TreeReplay,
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
import { MissionAncestorConflict, MissionStoreError, openingDispatches, type MissionStoreV3 } from "./store"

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
  ): Promise<ArmGoalResult> {
    return this.goalBridge.armGoal(mission, prefetchedLive, recovery)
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
    mission: MissionDocV3, sessionID: string, inventory: readonly Automation.Info[], withdrawals: Withdrawals,
    caller?: { scheduleID: string; origin?: string },
  ): Promise<MissionDocV3> {
    return moveCoordinatorSession(this.store, this.scheduleSync, mission, sessionID, inventory, withdrawals, caller)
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
      error instanceof MissionStoreError && error.code === "conflict" ? (owner ? "changed" as const : "blocked" as const) : "unavailable" as const)
    if (typeof checked === "string") return checked
    if (owner && (!sameDeliveryOwner(checked.current, owner)
      || (doc.pendingInstruction && !isDeepStrictEqual(checked.current.pendingInstruction, doc.pendingInstruction)))) {
      return "changed"
    }
    if (owner) preserveInherited(owner, checked.inherited)
    if (checked.current.status !== "running" || checked.current.pendingStopSessionIDs) {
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
    if (await this.autonomousAdmission(doc) !== "ready") return false
    return this.runSafe(this.ctx.session.prompt({
      sessionID: Session.ID.make(doc.sessionID!), text: buildOpeningPrompt(doc, "Resume"), delivery: "queue",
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

  ownsExecution(doc: MissionDocV3, created: number, deferred = false, observe?: (busyAt: number) => void) {
    return this.openings.ownsExecution(doc, created, deferred, observe)
  }

  acceptsOpeningSignal(doc: MissionDocV3, created?: number, idle?: OpeningIdle, deferred = false, observe?: (busyAt: number) => void) {
    return this.openings.acceptsOpeningSignal(doc, created, idle, deferred, observe)
  }

  retryOpeningStart(doc: MissionDocV3, options: { owned?: boolean; wait?: number; allowCleared?: boolean } = {}) {
    return this.openings.retryOpeningStart(doc, options)
  }

  /** After dispatch or recognition, retries can only confirm the same message. */
  async restoreInstruction(
    observed: MissionDocV3, replay: TreeReplay | undefined,
    emit: (doc: MissionDocV3) => void, retry: (next: TreeReplay) => Promise<void>, mode: "recover" | "release" | "confirm",
    readFailure: "retry" | "rollback",
  ) {
    const { id } = observed
    const saved = observed.pendingInstruction!
    const observedOwner = deliveryOwner(observed)
    preserveInherited(observedOwner, this.openings.openingAck(observed)?.inherited)
    const samePass = (cur: MissionDocV3 | undefined): cur is MissionDocV3 =>
      cur?.status === "running" && cur.sessionID === saved.sessionID
      && activeRun(cur)?.id === saved.runID && sameDeliveryOwner(cur, observedOwner)
    const active = (cur: MissionDocV3 | undefined): cur is MissionDocV3 =>
      samePass(cur) && isDeepStrictEqual(cur.pendingInstruction, saved)
    const alreadyConfirmed = (cur: MissionDocV3 | undefined): cur is MissionDocV3 =>
      samePass(cur) && !cur.pendingInstruction
    // A release may be the only wake. Retry its reads within the shared
    // budget; an explicit Resume can roll back before dispatch instead.
    const initial = await this.store.get(id, true).catch(error => {
      if (!openingDispatches.has(saved.messageID) && (readFailure === "rollback" || !observed.autonomy || error instanceof MissionStoreError)) throw error
      return "unavailable" as const
    })
    if (initial === "unavailable") return { unavailable: observed, readFailed: true }
    if (alreadyConfirmed(initial)) return { delivered: initial, confirmed: true as const }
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
      const fresh = await this.store.get(id, true).catch(() => "unavailable" as const)
      if (fresh === "unavailable") return { unavailable: doc }
      if (alreadyConfirmed(fresh)) return { delivered: fresh, confirmed: true as const }
      if (!active(fresh)) return
      doc = fresh
    }
    const ack = this.openings.openingAck(doc)
    const owner = deliveryOwner(doc)
    preserveInherited(owner, ack?.inherited)
    const ackBackground = doc.autonomy ? validAckBackground(doc, ack, (d, b, c) => this.openingStart(d, b, c), this.interrupted(doc)) : undefined
    if (ack?.background && !ackBackground) ack.background = undefined
    const pending = openingDispatches.get(saved.messageID)
    // Keep sampling a joined context while its activity is unresolved.
    // openingMessage retains read.proof even if publication disappears.
    const proof = pending?.confirmed && !read?.proof ? pending : ack
      ?? (doc.acknowledgedOpeningID === saved.messageID ? { created: pending?.created } : undefined)
    let poppedIdle: OpeningIdle | undefined
    if (read && ack?.idle) {
      if (!read.idle || ack.idle.observed > read.idle.observed) read.idle = poppedIdle = ack.idle
      ack.idle = undefined
    }
    const recognize = (created?: number, at?: number) => {
      const recognized = this.openings.recognizeOpening(saved.messageID, created, at)
      if (ackBackground && !recognized.background && !recognized.idle && !this.interrupted(doc)) {
        recognized.background = { ...ackBackground }
      }
      return recognized
    }
    let attested = false, confirmed = false, invalidated = false
    const inspect = async () => {
      const message = await this.openings.openingMessage(doc, saved, attested ? owner : undefined)
      return message && pendingIdle() ? "unavailable" as const : message
    }
    try {
      if (read && proof) read.proof = { created: read.proof?.created ?? proof.created }
      if (proof && read?.idle) {
        // The final retry can pause the pass. Make the receipt durable on
        // that path even when every check of the idle fails.
        if (ack) recognize(ack.created, ack.at)
        const checked = await this.store.assertCoordinator(doc).catch(() => undefined)
        if (!checked) return { unavailable: doc }
        if (!this.sameOpeningTurn(doc, checked.current, undefined, owner)) {
          const state = classifyOpeningOwner(doc, checked.current, owner)
          if (state === "invalid") invalidated = true
          else if (state === "paused") clearLiveBackground(this.store.projectToken, doc)
          return { unavailable: doc }
        }
        doc = checked.current
        preserveInherited(owner, checked.inherited)
        attested = true
        if (proof.created !== undefined) {
          await this.openings.recordOpeningIdles(doc, read)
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
        const delivery = await this.promptMission(doc, saved.text, retry, replay, brief, owner, () => { invalidated = true })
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
            if (!this.sameOpeningTurn(doc, cur, undefined, owner)) return cur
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
        recognize(message.created, ack?.at)
        const check = await this.autonomousAdmission({ ...doc, profiles: undefined }, { owner })
        if (check === "changed") { invalidated = true; return replay ? { blocked: doc } : undefined }
        if (check === "unavailable" || (check === "blocked" && this.signal?.aborted)) return { unavailable: doc }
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
      let waitSince = read?.waitSince ?? this.openings.openingAck(doc)?.waitSince ?? ack?.waitSince
      const resolveWaitSince = async (target: MissionDocV3) => {
        waitSince = read?.waitSince ?? this.openings.openingAck(target)?.waitSince ?? ack?.waitSince
        if (waitSince !== undefined || target.autonomy?.backgroundAt === undefined) return true
        const info = await this.verifiedSession(saved.sessionID, target, undefined, true)
        if (info === "unavailable" || pendingIdle() || read?.result) return false
        waitSince = read?.waitSince ?? Math.min(target.autonomy.backgroundAt, this.sessions.activity(info).busyAt ?? Infinity)
        return true
      }
      if (created !== undefined && !await resolveWaitSince(doc)) return { unavailable: doc }
      let delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince, owner)
      if (delivered && typeof delivered === "object" && "verify" in delivered) {
        doc = delivered.verify
        if (!await resolveWaitSince(doc)) return { unavailable: doc }
        delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince, owner)
        if (delivered && typeof delivered === "object" && "verify" in delivered) return { unavailable: doc }
      }
      if (delivered === "unavailable") return { unavailable: doc }
      if (delivered === "held") return
      if (!delivered) { invalidated = true; return }
      // Capture the committed confirmation so any in-flight or replacement
      // idle still attached to this read replays against it.
      confirmed = true
      if (read) {
        read.confirmed = delivered
        const info = openingDispatches.get(saved.messageID)
        read.openingSince = info?.created ?? info?.at ?? read.openingSince
      }
      return { delivered }
    } finally {
      if (confirmed || invalidated || !doc.autonomy) { if (read) read.retainIdle = undefined }
      else retainOpeningProof({
        projectToken: this.store.projectToken, doc, saved, read, initialAck: ack, poppedIdle, owner,
        interrupted: this.interrupted(doc), openingStart: (d, b, c) => this.openingStart(d, b, c),
      })
    }
  }

  private async confirmInstruction(doc: MissionDocV3, saved: NonNullable<MissionDocV3["pendingInstruction"]>,
    emit: (doc: MissionDocV3) => void, hold: boolean, dispatchAt?: number, created?: number, waitSince?: number, owner?: DeliveryOwner) {
    if (!doc.autonomy && this.signal?.aborted) return
    // Resume acknowledges earlier outcomes, even while the original
    // dispatch is still shared. Its execution can predate that Resume.
    const since = Math.max(doc.autonomy?.since ?? 0, dispatchAt ?? 0)
    let verify: MissionDocV3 | undefined
    const updated = await this.store.confirmOpening(doc.id, cur => applyConfirmOpening({
      doc, cur, saved, hold, since, dispatchAt, created, waitSince,
      sameCoordinator: (a, b) => this.sameCoordinator(a, b),
      sameOpeningTurn: (a, b) => this.sameOpeningTurn(a, b, undefined, owner),
      openingStart: (d, b, c) => this.openingStart(d, b, c),
      interrupted: d => this.interrupted(d),
      onVerify: c => { verify = c },
    }), cur => this.interrupted(cur)).catch(error => {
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
    if (doc.autonomy && (owner ? sameDeliveryOwner(updated, owner) : this.sameCoordinator(doc, updated))) {
      const state = classifyOpeningOwner(doc, updated, owner)
      if (state === "paused") clearLiveBackground(this.store.projectToken, doc)
      if (state !== "invalid") return "held" as const
    }
  }

  /** A native control read can await the launch itself. Recheck the pass
   * during replay, when the reservation's actual outcome is visible. */
  async promptMission(
    mission: MissionDocV3, text: string, retry: (replay: TreeReplay) => Promise<unknown>, replay?: TreeReplay, brief?: OpeningBrief,
    owner?: DeliveryOwner, onInvalidate?: () => void,
  ): Promise<"queued" | "cancelled" | "deferred" | "revoked" | "refused" | "unavailable" | "manual-goal"> {
    const freshRunID = brief && mission.autonomy && !mission.pendingInstruction ? activeRun(mission)?.id : undefined
    if (!mission.sessionID || mission.status !== "running") {
      this.clearOpeningReservation(freshRunID)
      onInvalidate?.()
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
      if (admission === undefined) {
        onInvalidate?.()
        return mission.autonomy && brief?.signal.reason === "pause" ? "revoked" : "cancelled"
      }
      if (typeof admission === "object" && (owner || onInvalidate)) {
        const cur = admission.current
        if (owner && cur && sameDeliveryOwner(cur, owner) && "inherited" in admission) preserveInherited(owner, admission.inherited)
        const state = cur ? classifyOpeningOwner(mission, cur, owner) : "invalid"
        if (state === "invalid") onInvalidate?.()
        else if (state === "paused") clearLiveBackground(this.store.projectToken, mission)
      }
      if (mission.autonomy && brief?.signal.reason === "pause") return "revoked"
      if (admission === "refused" || admission === "unavailable") {
        handoff = !this.signal?.aborted
        return admission
      }
      const { current, suspendedCalendar } = admission
      if (current?.status !== "running" || current.sessionID !== mission.sessionID
        || activeRun(current)?.id !== activeRun(mission)?.id) return "cancelled"
      const signal = this.signal ? AbortSignal.any([controller.signal, this.signal]) : controller.signal
      const sessionID = Session.ID.make(mission.sessionID)
      const saved = mission.pendingInstruction
      const restoring = saved && brief?.messageID === saved.messageID
      if (brief && current.autonomy) {
        if (!canSettleOpening(current) || !isDeepStrictEqual(current.pendingInstruction, saved)) {
          onInvalidate?.()
          return "cancelled"
        }
        const check = await this.autonomousAdmission(current, { owner })
        if (check === "changed") onInvalidate?.()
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
          const denied = await this.sessions.switchExecution(info, profile, checkGoal)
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
        const inherited = owner?.inherited ?? ("inherited" in admission ? admission.inherited : undefined)
        if (key) openingDispatches.set(key, { at: this.now(), monotonicAt: nextObservation(), inherited })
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
        let accepted = await this.openings.recognizesOpening(opening, signal)
        if (!accepted && !signal.aborted) {
          await setImmediate()
          accepted = await this.openings.recognizesOpening(opening, signal)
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
