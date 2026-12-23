import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import type { Plugin } from "@opencode/plugin/effect"
import { AutonomyAccounting, failAutonomousPass, interruptWorkers } from "./autonomy-accounting"
import {
  DELIVERY_PASS_SUMMARY, ERROR_PASS_SUMMARY, MissionBudgetExhausted, STALLED_PASS_SUMMARY,
  activeRun, canSettleOpening, deliveredTurn, deliveries, deliveryOwner, hasTaskWork,
  isScheduledPass, matchesTurn, newPass, openingInstruction, pendingText, pendingUsage,
  progress, renewedBackgroundAt, sameDeliveryOwner, unconfirmedUsage, withPendingUsage,
  type DeliveryOwner, type Enqueue, type ExecutionEvent, type IdleObservation,
} from "./autonomy-state"
import { matchesUsage, preserveAccounting, usageSettled } from "./budget-attribution"
import {
  decideAutonomyIdle, decideAutonomyReconcileActivity, decideAutonomyReconcilePre, decideAutonomyWakeOutcome,
  hasActiveAutonomyPass,
} from "./delivery-decision"
import { createIdleCapture } from "./idle-handoff"
import type { MissionNativeBridge } from "./runtime-helpers"
import { calendarCheck, idleReads, nextObservation, withMissionLifecycleLock } from "./runtime-locks"
import { firstLaunchStatus, isRunningShellPass, lastPassOutcome } from "./schedule-rules"
import { MISSION_SUMMARY_MAX, isTerminalMissionStatus, trimText, type Autonomy, type MissionDocV3 } from "./schema"
import { requireRevision, type MissionStoreV3 } from "./store"

export {
  MissionBudgetExhausted, activeRun, canSettleOpening, deliveredTurn, deliveryOwner,
  failAutonomousPass, isScheduledPass, newPass, openingInstruction, pendingText,
  renewedBackgroundAt, sameDeliveryOwner, withPendingUsage, type DeliveryOwner,
}

export class MissionAutonomy {
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>()
  private readonly watchedTurns = new Map<string, Pick<Autonomy, "since" | "turns" | "retryAt">>()
  private readonly accounting: AutonomyAccounting

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly native: MissionNativeBridge,
    private readonly now: () => number,
    private readonly emit: (doc: MissionDocV3, before?: MissionDocV3) => void,
    private readonly pause: { tree: (doc: MissionDocV3) => Promise<unknown>; budget: (doc: MissionDocV3) => Promise<unknown> },
    private readonly syncParent: (child: MissionDocV3, summary?: string, check?: { remaining: boolean; inline: boolean }) => Promise<void>,
    private readonly watchBusy: (doc: MissionDocV3, busyAt: number) => void,
    private readonly signal?: AbortSignal,
    private readonly retryDelayMs = 5_000,
  ) {
    this.accounting = new AutonomyAccounting({
      store, native, now, emit, signal, retryDelayMs,
      pauseBudget: doc => this.pause.budget(doc),
      track: doc => this.track(doc),
      repairDelivery: doc => this.repairDelivery(doc),
      save: (doc, change, status, policy) => this.save(doc, change, status, policy),
      suspend: (doc, phase) => this.suspend(doc, phase),
      failOrSuspend: (doc, phase, reason) => this.failOrSuspend(doc, phase, reason),
      schedule: (doc, retry) => this.schedule(doc, retry),
      terminalDecision: doc => this.terminalDecision(doc),
    })
    signal?.addEventListener("abort", () => {
      for (const timer of this.timers.values()) clearTimeout(timer)
      this.timers.clear()
      this.watchedTurns.clear()
      this.accounting.clear()
    }, { once: true })
  }

  // The context hook already resolved native descendants and the Mission tree.
  bindUsage(sid: string, owner: MissionDocV3, docs: readonly MissionDocV3[], step: boolean) {
    this.accounting.bindUsage(sid, owner, docs, step)
  }

  track(doc: MissionDocV3) {
    if (!doc.autonomy || !doc.sessionID) return
    this.native.releaseOpening(doc)
    if (!this.watching(doc)) this.watchedTurns.delete(doc.id)
    this.accounting.trackOwner(doc)
    if (doc.status !== "running" || doc.autonomy.phase !== "quota") this.cancel(doc.id)
    const key = `${this.store.projectToken}:${doc.id}`
    const usage = pendingUsage.get(key)
    if (usage && doc.revision >= usage.revision && (!matchesUsage(doc, usage)
      || usageSettled(doc.autonomy, usage))) pendingUsage.delete(key)
    const receipt = deliveries.get(key)
    if (receipt && doc.revision >= receipt.revision && !matchesTurn(doc, receipt)) deliveries.delete(key)
  }

  forget(doc: MissionDocV3) {
    this.native.releaseOpening(doc, true)
    this.watchedTurns.delete(doc.id)
    this.cancel(doc.id)
    this.accounting.forgetOwner(doc)
    const key = `${this.store.projectToken}:${doc.id}`
    pendingUsage.delete(key)
    deliveries.delete(key)
  }

  private cancel(id: string) {
    clearTimeout(this.timers.get(id))
    this.timers.delete(id)
  }

  private async save(doc: MissionDocV3, change: Autonomy | ((current: Autonomy) => Autonomy), status = doc.status, policy?: "retry") {
    const store = doc.autonomy?.phase === "children" || (typeof change === "function" || change.phase === "children") ? this.store.withReadRetry(2) : this.store
    let updated = await store.update(doc.id, undefined, cur => {
      const run = activeRun(cur)
      if (!cur.autonomy || isTerminalMissionStatus(cur.status) || cur.status !== doc.status
        || cur.sessionID !== doc.sessionID || run?.id !== activeRun(doc)?.id) {
        throw new Error("Mission pass changed")
      }
      const base = withPendingUsage(this.store.projectToken, deliveredTurn(this.store.projectToken, cur) ?? cur).autonomy ?? cur.autonomy
      const proposed = typeof change === "function" ? change(base) : change
      const autonomy = preserveAccounting(base, proposed)
      // A verified provider cooldown supersedes the opening receipt, even
      // when the prompt acknowledgement has not returned yet.
      const pendingInstruction = autonomy.phase === "quota" ? undefined
        : status === "paused" ? openingInstruction(cur) : cur.pendingInstruction
      return { ...cur, status, pendingInstruction, autonomy: pendingInstruction && cur.autonomy?.openingSince !== undefined
        ? { ...autonomy, openingSince: cur.autonomy.openingSince } : autonomy }
    }, policy)
    if (status === "paused") {
      // The opening can still be awaiting native admission outside this lock.
      this.native.cancelPrompts(doc.id, "pause")
      updated = await this.pauseWorkers(updated)
    }
    this.emit(updated, doc)
    if (status === "paused" && updated.nodes.some(n => n.kind === "mission")) {
      // The caller holds this Mission's lock. Descendant controls may call back into it.
      void this.pause.tree(updated).catch(error => console.warn("Mission pause cascade failed", error))
    }
    if (updated.parentID && status === "paused") await this.syncParent(updated)
    return updated
  }

  async pauseWorkers(doc: MissionDocV3) {
    // The pause is committed. Failure to verify a worker must not suppress
    // publication, descendant controls or the parent's wake.
    const updated = await this.native.syncAutomations(doc, undefined, "retry").catch(error => {
      console.warn("Mission calendar suspension failed", error)
      return doc
    })
    await this.store.withControlSessions([updated], (owns, [current]) => interruptWorkers(this.native, current!, owns)).catch(error => console.warn("Mission worker suspension failed", error))
    return updated
  }

  private async suspend(doc: MissionDocV3, phase: Autonomy["phase"]) {
    if (!hasActiveAutonomyPass(doc)) return doc
    const { waiting, retryAt, backgroundAt, pendingPrompt, ...state } = doc.autonomy
    // The opening receipt can arrive after this suspension. Resume needs the
    // execution start, not the timestamp at which we processed the interrupt.
    if (phase === "interrupted") this.native.cancelPrompts(doc.id, "pause")
    return this.save(doc, { ...state, phase }, "paused")
  }

  private async failOrSuspend(doc: MissionDocV3, phase: Autonomy["phase"], reason: string) {
    if (!hasActiveAutonomyPass(doc)) return doc
    if (!isScheduledPass(doc)) return this.suspend(doc, phase)
    const summary = trimText(reason, MISSION_SUMMARY_MAX)
    const updated = await failAutonomousPass(this.store, this.native, doc, this.now(), phase, summary)
    this.emit(updated, doc)
    if (updated.parentID) await this.syncParent({ ...updated, status: "failed" }, summary)
    return updated
  }

  private async wake(
    doc: MissionDocV3, text: string, state = doc.autonomy, sharedBusyAt?: number,
    priorBackgroundAt?: number, initiatingObserved?: number, initiator?: object,
  ) {
    const hook = sharedBusyAt === undefined ? undefined : { busyAt: sharedBusyAt, hook: true }
    if (!hasActiveAutonomyPass(doc) || !state || this.signal?.aborted || this.native.interrupted(doc) || this.deferDecision(doc, hook)) return
    const stalled = state.stalls >= 5
    const { waiting, retryAt, backgroundAt, pendingPrompt, openingSince, sharedBusyAt: _shared, ...working } = state
    const turns = state.turns + (pendingPrompt === undefined ? 1 : 0)
    // Reserve child continuations before admission for ancestor releases.
    // An opening keeps its text until acceptance, even on a child.
    const next = doc.parentID && !stalled && pendingPrompt === undefined
      ? await this.save(doc, { ...working, phase: "working", since: this.now(), turns, sharedBusyAt }, doc.status, "retry") : undefined
    const restore = () => next && this.save(next, doc.autonomy, doc.status, "retry")
    // Closing a stalled pass needs the same ancestry and native outcome
    // checks as a wake, but must never switch the coordinator's profile.
    const target = stalled ? { ...doc, profiles: undefined } : next ?? doc
    const checkOutcome = stalled || state.phase === "children" ? doc : undefined
    const owner = next ? undefined : deliveryOwner(doc)
    // Scope reentrant capture only to admission and its work check; bound per reader instance.
    const key = `${this.store.projectToken}:${doc.id}`
    const capture = createIdleCapture(doc, next, initiatingObserved ?? -Infinity, initiator, nextObservation, owner)
    const ownRead = !idleReads.has(key)
    let admission: Awaited<ReturnType<MissionNativeBridge["autonomousAdmission"]>>
    let renewedWork: number | "unavailable" | "abort" | undefined
    if (ownRead) idleReads.set(key, capture.read)
    try {
      admission = await this.native.autonomousAdmission(target, { since: state.since, waiting: checkOutcome, sharedBusyAt, owner })
      if (admission === "ready" && !this.signal?.aborted && !this.native.interrupted(doc) && !this.deferDecision(doc, hook)) {
        while (capture.latest()?.owned) {
          const signal = capture.latest()!
          const accepted = await this.native.acceptsOpeningSignal(doc, signal.at)
          if (this.signal?.aborted || this.native.interrupted(doc) || this.deferDecision(doc, hook)) { renewedWork = "abort"; break }
          if (capture.latest() !== signal) continue
          if (accepted === true) { renewedWork = signal.at; break }
          if (accepted === "unavailable") { renewedWork = "unavailable"; break }
          break
        }
      }
    } finally {
      if (ownRead && idleReads.get(key) === capture.read) idleReads.delete(key)
    }
    const aborted = Boolean(this.signal?.aborted)
    const interrupted = this.native.interrupted(doc)
    const deferred = !aborted && admission !== "blocked" && admission !== "changed" && !interrupted && renewedWork !== "abort" && this.deferDecision(doc, hook)
    const verdict = decideAutonomyWakeOutcome({ aborted, interrupted, deferred, admission, renewedWork, phase: state.phase, stalled })
    if (verdict.action === "restore-and-replay") {
      const restored = await restore()
      capture.replay(restored ?? doc)
      return restored
    }
    if (verdict.action === "restore-and-reconcile") {
      const restored = await restore() ?? doc
      // Pick one live owner before reconciliation so ended + peer never runs twice or loses owned=true.
      if (capture.replay(restored, sharedBusyAt)) return
      await this.reconcile(restored, { busyAt: sharedBusyAt })
      return
    }
    if (verdict.action === "settle-outcome") return this.settleOutcome(doc, verdict.outcome)
    if (verdict.action === "fail-or-suspend") {
      return this.failOrSuspend(verdict.phase === "stalled" ? { ...doc, autonomy: state } : doc, verdict.phase,
        verdict.phase === "stalled" ? STALLED_PASS_SUMMARY : DELIVERY_PASS_SUMMARY)
    }
    if (verdict.action === "quota-unavailable") {
      const restored = await restore()
      capture.replay(restored ?? doc)
      return "unavailable" as const
    }
    if (verdict.action === "suspend-blocked") return this.suspend(await restore() ?? doc, "blocked")
    if (verdict.action === "record-renewed-background") {
      const prior = priorBackgroundAt !== undefined ? { ...doc.autonomy, backgroundAt: priorBackgroundAt } : doc.autonomy
      return this.save(next ?? doc, { ...doc.autonomy, backgroundAt: renewedBackgroundAt(prior, verdict.at) }, doc.status, "retry")
    }
    const since = this.now()
    const sent = await this.native.runSafe(this.ctx.session.synthetic({
      sessionID: Session.ID.make(doc.sessionID), text,
      metadata: { missionID: doc.id, runID: activeRun(doc)?.id, turn: turns },
    }).pipe(Effect.as(true)), false)
    if (!sent) return this.signal?.aborted ? restore() : this.failOrSuspend(doc, "error", DELIVERY_PASS_SUMMARY)
    if (!owner) return next
    const before = doc.autonomy
    deliveries.set(`${this.store.projectToken}:${doc.id}`, {
      ...owner, revision: doc.revision, runID: activeRun(doc)?.id,
      before: { phase: before.phase, turns: before.turns, since: before.since, retryAt: before.retryAt, pendingPrompt: before.pendingPrompt },
      after: { since, turns, stalls: working.stalls, progress: working.progress, sharedBusyAt },
    })
    return this.save(doc, { ...working, phase: "working", since, turns, sharedBusyAt }, doc.status, "retry")
  }

  private async canAdvance(parentID: string, child: MissionDocV3, status: string) {
    // Only a pre-launch failure can be superseded by a registration.
    const reopen = status === "failed" && firstLaunchStatus(child) === "ready"
    if (!reopen && !["pending", "ready", "running"].includes(status)) return false
    if (child.status === "idle") {
      const track = calendarCheck(this.store.projectToken, parentID, child, this.signal, () => {
        void this.childChanged(parentID).catch(() => undefined)
      })
      if (!track) return true
      return this.native.hasFutureLaunch(child, async (checked, remaining) => {
        if (checked !== child) this.emit(checked)
        const projected = firstLaunchStatus(checked, remaining)
        if (projected && projected !== status && !(status === "pending" && projected === "ready")) {
          await this.syncParent(checked, undefined, { remaining, inline: true })
        } else if (checked !== child && !remaining) {
          await this.syncParent({ ...checked, status: lastPassOutcome(checked) ?? "failed" }, undefined, { remaining, inline: true })
        }
      }, false, track)
    }
    if (child.status !== "running") return false
    if (activeRun(child)?.shell) return isRunningShellPass(child) || this.native.hasFutureLaunch(child)
    if (child.autonomy) return true
    return child.goal?.childWait ? !child.goal.childWait.interrupted : child.goal?.status === "active"
  }

  async reportWait(doc: MissionDocV3) {
    if (!hasActiveAutonomyPass(doc)) return doc
    await this.waitForChildren(doc, true)
    // Link repairs and task changes can commit during either child check.
    // The coordinator is still working, so release a stale wait without a wake.
    const current = requireRevision(doc.id, await this.store.withReadRetry(2).get(doc.id))
    if (current.status !== "running" || current.autonomy?.phase !== "children" || !hasTaskWork(current)
      || current.sessionID !== doc.sessionID || activeRun(current)?.id !== activeRun(doc)?.id
      || current.coordinatorReportID !== doc.coordinatorReportID) return current
    return this.save(current, { ...current.autonomy, phase: "working", waiting: undefined })
  }

  private async waitForChildren(doc: MissionDocV3, reporting = false) {
    if (!hasActiveAutonomyPass(doc)) return
    const state = doc.autonomy
    if (state.phase !== "working" || hasTaskWork(doc)) return
    const waiting: string[] = []
    for (const n of doc.nodes) {
      if (n.kind !== "mission") continue
      const child = await this.store.get(n.childMissionID)
      if (child?.parentID === doc.id && child.sessionID === n.sessionID && await this.canAdvance(doc.id, child, n.status)) {
        waiting.push(child.id)
      }
    }
    if (waiting.length) {
      const saved = await this.save(doc, current => ({ ...current, phase: "children", waiting }))
      return await this.checkChildren(saved, reporting) ?? saved
    }
  }

  // The prompt can await this hook during Resume. Merge just the wait
  // state under the project lock, without starting a turn before delivery.
  async recordOpeningBackground(doc: MissionDocV3, background: boolean, pausedWait?: number, owner?: DeliveryOwner) {
    const instruction = doc.pendingInstruction
    // A concurrent write may have installed a wait since the hook's snapshot.
    if (!doc.autonomy || !instruction) return doc
    let recorded = false
    const updated = await this.store.update(doc.id, undefined, cur => {
      if (!cur.autonomy || !this.native.sameOpeningTurn(doc, cur, pausedWait, owner)) return cur
      const backgroundAt = background ? renewedBackgroundAt(cur.autonomy, this.now()) : undefined
      recorded = true
      return { ...cur, autonomy: { ...cur.autonomy, backgroundAt } }
    }, "retry")
    this.emit(updated)
    return recorded ? undefined : updated
  }

  // Called under the same lifecycle lock as pause, stop and final reports.
  async idle(doc: MissionDocV3, background = false, unavailable = false, sharedBusyAt?: number, retryClear = false, observed?: number, initiator?: object) {
    if (!doc.autonomy) return
    if (unconfirmedUsage(this.store.projectToken, doc)) {
      const current = await this.beforeDecision(doc)
      if (!current) return
      doc = current
    }
    if (!hasActiveAutonomyPass(doc)) return
    if (unavailable) {
      if (!doc.pendingInstruction && doc.autonomy.phase === "working") return this.suspend(doc, "blocked")
      return
    }
    if (doc.pendingInstruction) {
      if (background || doc.autonomy.backgroundAt !== undefined) await this.recordOpeningBackground(doc, background)
      return
    }
    doc = await this.repairDelivery(doc) ?? doc
    const decision = decideAutonomyIdle({ doc, background, unavailable: false, hasQuotaTimer: this.timers.has(doc.id), now: this.now() })
    if (decision.action === "noop" || decision.action === "suspend-blocked") return
    if (decision.action === "record-opening-background") { await this.recordOpeningBackground(doc, decision.background); return }
    // OpenCode's completion notice wakes this session, even across a Location reload.
    if (decision.action === "record-background") return this.save(doc, current => ({ ...current, backgroundAt: renewedBackgroundAt(current, this.now()) }))
    const state = doc.autonomy
    if (!state) return
    let priorWait: number | undefined
    if (decision.clearBackground) {
      priorWait = state.backgroundAt
      const { backgroundAt, ...rest } = state
      const cleared = await this.save(doc, rest, doc.status, "retry").catch(error => {
        if (retryClear) return undefined
        throw error
      })
      if (!cleared) return "clear-unavailable" as const
      doc = cleared
    }
    if (decision.action === "deliver-pending-text") return this.wake(doc, decision.text, state, sharedBusyAt, priorWait, observed, initiator)
    if (decision.action === "check-children") return this.checkChildren(doc)
    if (await this.waitForChildren(doc)) return
    const result = await this.advance(doc, sharedBusyAt, undefined, priorWait, observed, initiator)
    // A deadline that found a busy session handed admission to this hook.
    // Keep its single delayed verification if the live reads failed here.
    if (result === "unavailable") return this.schedule(doc, "idle")
    return result
  }

  private advance(doc: MissionDocV3, sharedBusyAt?: number, notice?: string, priorBackgroundAt?: number, observed?: number, initiator?: object) {
    if (!hasActiveAutonomyPass(doc)) return
    const state = doc.autonomy
    const { resolved, started } = progress(doc)
    const advanced = !state.progress || resolved > state.progress.resolved || started > state.progress.started
    const stalls = advanced ? 0 : state.stalls + 1
    const proposed = { ...state, stalls, progress: {
      resolved: Math.max(state.progress?.resolved ?? 0, resolved),
      started: Math.max(state.progress?.started ?? 0, started),
    } }
    return this.wake(doc, notice ?? (stalls >= 2
      ? "No task advanced. Change strategy, record concrete results, or finish as failed naming what is missing with tools.mission.report when no path remains."
      : "Continue the Mission from its current plan. Record task outcomes and finish with tools.mission.report."), proposed, sharedBusyAt, priorBackgroundAt, observed, initiator)
  }

  async childChanged(parentID: string, failure?: { parentRevision: number; child: MissionDocV3 }) {
    return withMissionLifecycleLock(this.store.projectToken, parentID, async () => {
      const doc = await this.store.withReadRetry(2).get(parentID)
      if (doc?.status !== "running" || doc.autonomy?.phase !== "children") return false
      const resumed = await this.checkChildren(doc, false, failure?.parentRevision === doc.revision ? failure.child : undefined)
      return resumed?.status === "running" && resumed.autonomy?.phase === "working"
    })
  }

  private async checkChildren(doc: MissionDocV3, reporting = false, failed?: MissionDocV3): Promise<MissionDocV3 | undefined> {
    // Recognition rechecks this wait after clearing the opening receipt.
    if (doc.pendingInstruction || !hasActiveAutonomyPass(doc)) return
    if (unconfirmedUsage(this.store.projectToken, doc)) {
      const current = await this.beforeDecision(doc)
      if (!current) return
      doc = current
    }
    const delivered = await this.repairDelivery(doc)
    if (delivered) return delivered
    if (!hasActiveAutonomyPass(doc) || doc.autonomy.backgroundAt !== undefined) return
    if (hasTaskWork(doc)) return reporting ? undefined : this.advanceAfterWait(doc)
    let released = false
    for (const id of doc.autonomy.waiting ?? []) {
      const child = await this.store.get(id)
      const node = doc.nodes.find(n => n.kind === "mission" && n.childMissionID === id)
      const absent = failed?.id === id && failed.revision === child?.revision && node?.status === "failed"
      if (!absent && child?.parentID === doc.id && node && child.sessionID === node.sessionID
        && await this.canAdvance(doc.id, child, node.status)) continue
      released = true
      break
    }
    if (reporting && !released) return
    const current = await this.store.withReadRetry(2).get(doc.id)
    if (!current || !hasActiveAutonomyPass(current) || current.autonomy.phase !== "children" || current.sessionID !== doc.sessionID
      || activeRun(current)?.id !== activeRun(doc)?.id) return
    if (hasTaskWork(current)) return reporting ? undefined : this.advanceAfterWait(current)
    if (!released) return
    return this.advanceAfterWait(current, "Sub-Mission state changed. Read the updated plan and results with tools.mission.read before continuing.")
  }

  private async advanceAfterWait(doc: MissionDocV3, notice?: string) {
    if (!hasActiveAutonomyPass(doc)) return
    const activity = doc.autonomy.sharedBusyAt !== undefined && await this.native.sessionActivity(doc.sessionID, doc)
    if (activity === "unavailable") return this.suspend(doc, "blocked")
    const shared = activity && activity.busy && activity.busyAt === doc.autonomy.sharedBusyAt ? activity.busyAt : undefined
    const result = await this.advance(doc, shared, notice)
    return result === "unavailable" ? undefined : result
  }

  private async repairDelivery(doc: MissionDocV3) {
    const delivered = deliveredTurn(this.store.projectToken, doc)
    if (delivered?.autonomy) return this.save(doc, delivered.autonomy, doc.status, "retry")
  }

  private schedule(doc: MissionDocV3, retry?: "timer" | "idle") {
    this.cancel(doc.id)
    if (!hasActiveAutonomyPass(doc) || doc.autonomy.retryAt === undefined) return
    const at = doc.autonomy.retryAt
    const runID = activeRun(doc)?.id
    const { turns: expectedTurns, since: expectedSince } = doc.autonomy
    const matches = (current: MissionDocV3 | undefined) => current?.status === "running"
      && current.sessionID === doc.sessionID && current.adoptedMarkerID === doc.adoptedMarkerID
      && current.nativeParentSessionID === doc.nativeParentSessionID && activeRun(current)?.id === runID
      && current.autonomy?.phase === "quota" && current.autonomy.retryAt === at
      && current.autonomy.turns === expectedTurns && current.autonomy.since === expectedSince
    const timer = setTimeout(() => {
      this.timers.delete(doc.id)
      void withMissionLifecycleLock(this.store.projectToken, doc.id, async () => {
        const snapshot = await this.store.get(doc.id)
        if (!snapshot || !matches(snapshot) || this.signal?.aborted) return
        const latest = unconfirmedUsage(this.store.projectToken, snapshot) ? await this.beforeDecision(snapshot) : snapshot
        if (!latest?.sessionID || !matches(latest) || this.signal?.aborted) return
        const delivered = await this.repairDelivery(latest)
        if (delivered) {
          await this.reconcile(delivered)
          return
        }
        const activity = await this.native.sessionActivity(latest.sessionID, latest)
        if (this.signal?.aborted) return
        if (activity === "unavailable") return "unavailable"
        if (activity.busy && activity.busyAt !== undefined && activity.busyAt >= this.now() - process.uptime() * 1000) {
          // The hook may already have returned while this timer was armed.
          // Keep the deadline bound to the execution until idle is published.
          return this.watch(latest, activity.busyAt)
        }
        const result = retry === "idle" ? await this.advance(latest)
          : await this.wake(latest, "Retry the interrupted Mission step after the provider cooldown.")
        if (result === "unavailable") return result
      }, "after-control").catch(() => "unavailable").then(async result => {
        if (!result || this.signal?.aborted) return
        if (!retry) {
          if (!this.timers.has(doc.id)) this.schedule(doc, "timer")
          return
        }
        // Exhausted verification may settle this deadline, never send again.
        await withMissionLifecycleLock(this.store.projectToken, doc.id, async () => {
          const current = await this.store.get(doc.id).catch(() => this.store.forFailedDelivery(doc.id).get(doc.id))
          if (!current || !matches(current) || this.signal?.aborted || this.native.interrupted(current)) return
          if (await this.repairDelivery(current)) return
          if (await this.store.verifyWakePath(current, async () => true) !== true || this.signal?.aborted) return
          const decision = this.terminalDecision(current)
          if (decision) await this.failOrSuspend(decision, "error", DELIVERY_PASS_SUMMARY)
        }, "after-control")
      }).catch(error => console.warn("Mission quota settlement failed", error))
    }, retry ? this.retryDelayMs : Math.max(0, at - this.now()))
    this.timers.set(doc.id, timer)
  }

  // Capture the affected passes before yielding to the event FIFO. A child
  // step can exhaust its parent's budget before the child report arrives.
  queueUsage(enqueue: Enqueue, sid: string, created: number, tokens: number, cost: number, eventKey?: string) {
    return this.accounting.queueUsage(enqueue, sid, created, tokens, cost, eventKey)
  }

  private async beforeDecision(doc: MissionDocV3) {
    // A child's budget pause can publish its link inside this same FIFO.
    // Only a later independent wake may retry an unresolved charge.
    if (this.accounting.pendingEvent(doc)) return
    const current = await this.recoverUsage(doc).catch(() => undefined)
    if (current?.status !== "running" || current.autonomy?.attempts !== doc.autonomy?.attempts) return
    if (current.autonomy?.phase === "budget") return void this.pause.budget(current)
    return current
  }

  // A verified terminal event owns its FIFO entry. Fold a partial charge
  // into its write; an exhausted pass must instead pause the whole tree.
  terminalDecision(doc: MissionDocV3) {
    const current = withPendingUsage(this.store.projectToken, doc)
    if (current.autonomy?.phase !== "budget") return current
    // The tree control needs the lifecycle lock held by this decision.
    void this.pause.budget(current)
  }

  // Called with this Mission's lifecycle lock, including on a peer's startup.
  recoverUsage(doc: MissionDocV3) {
    return this.accounting.recoverUsage(doc)
  }

  hasTrackedOwner(sid: string): boolean {
    return this.accounting.hasTrackedOwner(sid)
  }

  // Claim the detailed event before its FIFO handler can wait behind a
  // generic session.get on this or another Location's lifecycle lock.
  queueEvent(
    enqueue: Enqueue, sessionID: string, created: number, event: ExecutionEvent, message?: string,
    coordinator?: Promise<MissionDocV3 | undefined>,
  ) {
    return this.accounting.queueEvent(enqueue, sessionID, created, event, message, coordinator)
  }

  private deferDecision(doc: MissionDocV3, observation?: IdleObservation) {
    if (!doc.autonomy) return false
    const pending = this.accounting.pendingEvent(doc)
    if (!pending) return !!unconfirmedUsage(this.store.projectToken, doc)
    // The FIFO itself needs this lifecycle lock. Return to the hook now;
    // only a still-current turn may retry after a stale event or partial charge.
    const { id } = doc
    const turn = { ...deliveryOwner(doc), runID: activeRun(doc)?.id, before: doc.autonomy }
    void pending.done.then(() => withMissionLifecycleLock(this.store.projectToken, id, async () => {
      const current = await this.store.get(id)
      if (this.signal?.aborted || !current?.autonomy || !matchesTurn(current, turn) || unconfirmedUsage(this.store.projectToken, current)
        || current.pendingInstruction || current.autonomy.backgroundAt !== undefined) return
      if (observation) await this.reconcile(current, observation)
      else if (current.autonomy.phase === "quota") this.schedule(current)
      else if (!await this.repairDelivery(current)) await this.idle(current)
    }, "after-control")).catch(error => console.warn("Mission deferred decision failed", error))
    return true
  }

  applyEvent(
    observed: MissionDocV3, created: number, event: ExecutionEvent, message?: string,
    retry?: { start: number; remaining: number },
  ): Promise<void> {
    return this.accounting.applyEvent(observed, created, event, message, retry)
  }

  private settleOutcome(doc: MissionDocV3, outcome: "failed" | "interrupted") {
    return outcome === "failed" ? this.failOrSuspend(doc, "error", ERROR_PASS_SUMMARY) : this.suspend(doc, "interrupted")
  }

  private settleActivity(doc: MissionDocV3, activity: { idleAt?: number; busyAt?: number; outcome?: Session.Info["outcome"] }) {
    if (pendingText(doc) !== undefined) return this.idle(doc)
    const outcome = this.native.terminalOutcome(doc, activity)
    return outcome ? this.settleOutcome(doc, outcome) : this.idle(doc)
  }

  private watch(doc: MissionDocV3, busyAt: number) {
    if (!doc.autonomy) return
    const { turns, since, retryAt } = doc.autonomy
    this.watchedTurns.set(doc.id, { turns, since, retryAt })
    this.watchBusy(doc, busyAt)
  }

  private watching(doc: MissionDocV3) {
    const watched = this.watchedTurns.get(doc.id)
    if (!watched || !hasActiveAutonomyPass(doc)) return false
    const state = doc.autonomy
    return watched.turns === state.turns && watched.since === state.since && watched.retryAt === state.retryAt
      && (state.phase === "working" || state.phase === "children" || (state.phase === "quota" && state.retryAt !== undefined))
  }

  async confirmIdle(doc: MissionDocV3, busyAt: number, current: () => boolean) {
    if (!this.watching(doc) || !doc.autonomy || !doc.sessionID) return "done" as const
    const state = doc.autonomy
    if (await this.repairDelivery(doc)) return "done" as const
    const activity = await this.native.sessionActivity(doc.sessionID, doc)
    if (!current() || this.signal?.aborted) return "done" as const
    if (activity === "unavailable") return "unavailable" as const
    if (activity.busyAt !== busyAt) return "done" as const
    if (activity.busy || activity.idleAt === undefined) return "pending" as const
    if ((state.turns || state.sharedBusyAt !== undefined) && activity.idleAt <= state.since) return "pending" as const
    if (unconfirmedUsage(this.store.projectToken, doc)) {
      const recovered = await this.beforeDecision(doc)
      if (!recovered || !current() || this.signal?.aborted) return "done" as const
      doc = recovered
    }
    if (this.deferDecision(doc, activity)) return "done" as const
    if (state.phase === "quota") await this.idle(doc)
    else await this.settleActivity(doc, activity)
    this.watchedTurns.delete(doc.id)
    return "done" as const
  }

  async reconcile(doc: MissionDocV3, observation?: IdleObservation) {
    this.track(doc)
    if (!hasActiveAutonomyPass(doc)) return
    if (unconfirmedUsage(this.store.projectToken, doc)) {
      const current = await this.beforeDecision(doc)
      if (!current) return
      doc = current
    }
    doc = await this.repairDelivery(doc) ?? doc
    const boot = this.now() - process.uptime() * 1000
    const pre = decideAutonomyReconcilePre(doc, boot)
    if (pre.action === "noop") return
    if (pre.action === "schedule-quota") {
      if (pre.clearPendingInstruction && doc.autonomy) doc = await this.save(doc, doc.autonomy, doc.status, "retry")
      return this.schedule(doc)
    }
    const activity = await this.native.sessionActivity(doc.sessionID!, doc)
    const aborted = Boolean(this.signal?.aborted)
    const decision = decideAutonomyReconcileActivity({
      doc, activity, observation, boot, aborted,
      start: activity === "unavailable" ? 0 : this.native.openingStart(doc, activity.busyAt),
      deferred: !aborted && activity !== "unavailable" && (!observation || activity.busyAt === observation.busyAt) && this.deferDecision(doc, observation ?? activity),
    })
    if (decision.action === "noop") return
    if (decision.action === "unavailable") return "unavailable"
    if (decision.action === "idle-shared") return this.idle(doc, false, false, decision.busyAt)
    if (decision.action === "watch-busy") { this.watch(doc, decision.busyAt); return decision.checkChildren ? this.checkChildren(doc) : undefined }
    if (decision.action === "check-children") return this.checkChildren(doc)
    if (decision.action === "idle") return this.idle(doc)
    if (activity !== "unavailable") await this.settleActivity(doc, activity)
  }
}
