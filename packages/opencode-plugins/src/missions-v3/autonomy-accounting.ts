import { setImmediate, setTimeout as delay } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import {
  ERROR_PASS_SUMMARY, INACTIVITY_PASS_SUMMARY, MissionBudgetExhausted, QUOTA_PASS_SUMMARY,
  deliveredTurn, deliveries, pendingEvents, pendingUsage, unconfirmedUsage, withPendingUsage,
  type Enqueue, type ExecutionEvent, type PendingEvent, type Terminal, type Usage,
} from "./autonomy-state"
import {
  chargedState, decideUsageAttribution, isValidUsageDelta, matchesUsage, preserveAccounting, usageSettled,
} from "./budget-attribution"
import type { MissionNativeBridge } from "./runtime-helpers"
import { withMissionLifecycleLock } from "./runtime-locks"
import { MISSION_SUMMARY_MAX, activeRun, trimText, type Autonomy, type MissionDocV3 } from "./schema"
import type { MissionStoreV3 } from "./store"

export async function interruptWorkers(
  native: MissionNativeBridge, doc: MissionDocV3,
  owns: (doc: MissionDocV3, sid: string) => boolean, retryBusy = false,
) {
  for (const n of doc.nodes) {
    if (n.kind !== "task" || n.status !== "running" || !n.sessionID || n.sessionID === doc.sessionID) continue
    if (owns(doc, n.sessionID)) await native.interruptAssignedSession(n.sessionID, doc, retryBusy)
  }
}

/** Reserve the workers before cancellation retires their assignments. */
export async function failAutonomousPass(
  store: MissionStoreV3, native: MissionNativeBridge, doc: MissionDocV3,
  ts: number, phase: Autonomy["phase"], summary?: string, failedScheduleID?: string,
) {
  if (!doc.autonomy) throw new Error("Mission is not autonomous")
  const runID = activeRun(doc)?.id
  const { waiting, retryAt, backgroundAt, pendingPrompt, ...state } = doc.autonomy
  const settled = await store.withReadRetry().withControlSessions([doc], async (owns, [current]) => {
    const closed = await store.update(doc.id, undefined, cur => {
      const merged = withPendingUsage(store.projectToken, deliveredTurn(store.projectToken, cur) ?? cur)
      if (!merged.autonomy || merged.status !== "running" || merged.sessionID !== doc.sessionID || activeRun(merged)?.id !== runID ||
        (doc.pendingInstruction && (native.interrupted(doc) || !isDeepStrictEqual(merged.pendingInstruction, doc.pendingInstruction)))) {
        throw new Error("Mission pass changed")
      }
      const { waiting: _w, retryAt: _r, backgroundAt: _b, pendingPrompt: _p, ...fresh } = merged.autonomy
      const nextState = preserveAccounting(fresh, {
        ...fresh, stalls: Math.max(fresh.stalls, state.stalls),
        progress: state.progress ?? fresh.progress, tokens: state.tokens, cost: state.cost, phase, since: ts,
      })
      return {
        ...merged, status: merged.schedules.some(s => s.enabled) ? "idle" : "failed",
        autonomy: nextState,
        nodes: merged.nodes.map(n => n.kind === "task" && n.status === "running"
          ? { ...n, status: "cancelled", updatedAt: ts } : n),
        schedules: merged.schedules.map(s => s.id === failedScheduleID ? { ...s, lastOutcome: "failed" } : s),
        runs: merged.runs.map(r => r.id === runID ? { ...r, status: "failed", endedAt: ts, summary } : r),
      }
    }, "retry")
    native.cancelPrompts(doc.id)
    await interruptWorkers(native, current!, owns, true)
    return closed
  })
  return native.reconcileAutomations(settled)
}

export interface AutonomyAccountingHost {
  readonly store: MissionStoreV3
  readonly native: MissionNativeBridge
  readonly now: () => number
  readonly emit: (doc: MissionDocV3, before?: MissionDocV3) => void
  readonly signal?: AbortSignal
  readonly retryDelayMs: number
  readonly pauseBudget: (doc: MissionDocV3) => Promise<unknown>
  readonly track: (doc: MissionDocV3) => void
  readonly repairDelivery: (doc: MissionDocV3) => Promise<MissionDocV3 | undefined>
  readonly save: (doc: MissionDocV3, change: Autonomy | ((current: Autonomy) => Autonomy), status?: MissionDocV3["status"], policy?: "retry") => Promise<MissionDocV3>
  readonly suspend: (doc: MissionDocV3, phase: Autonomy["phase"]) => Promise<MissionDocV3>
  readonly failOrSuspend: (doc: MissionDocV3, phase: Autonomy["phase"], reason: string) => Promise<MissionDocV3>
  readonly schedule: (doc: MissionDocV3, retry?: "timer" | "idle") => void
  readonly terminalDecision: (doc: MissionDocV3) => MissionDocV3 | undefined
}

export class AutonomyAccounting {
  private readonly owners = new Map<string, { id: string; runID?: string }>()
  private readonly accounts = new Map<string, {
    runs: Map<string, string | undefined>
    owned?: Promise<{ accepted: boolean; busyAt?: number }>
    opening?: { owner: MissionDocV3; messageID: string }
  }>()

  constructor(private readonly host: AutonomyAccountingHost) {}

  clear() {
    this.owners.clear()
    this.accounts.clear()
  }

  trackOwner(doc: MissionDocV3) {
    if (!doc.sessionID) return
    if (doc.status === "running") this.owners.set(doc.sessionID, { id: doc.id, runID: activeRun(doc)?.id })
    else if (this.owners.get(doc.sessionID)?.id === doc.id) this.owners.delete(doc.sessionID)
  }

  forgetOwner(doc: MissionDocV3) {
    if (doc.sessionID && this.owners.get(doc.sessionID)?.id === doc.id) this.owners.delete(doc.sessionID)
    if (doc.sessionID && this.accounts.get(doc.sessionID)?.runs.has(doc.id)) this.accounts.delete(doc.sessionID)
  }

  // The context hook already resolved native descendants and the Mission tree.
  bindUsage(sid: string, owner: MissionDocV3, docs: readonly MissionDocV3[], step: boolean) {
    const accounts = new Map<string, string | undefined>()
    let node: MissionDocV3 | undefined = owner
    const visited = new Set<string>()
    while (node && !visited.has(node.id)) {
      visited.add(node.id)
      if (withPendingUsage(this.host.store.projectToken, node).autonomy?.phase === "budget") {
        if (node.autonomy?.phase !== "budget") void this.host.pauseBudget(node)
        throw new MissionBudgetExhausted("Mission token budget exhausted")
      }
      if (node.autonomy && node.status === "running") accounts.set(node.id, activeRun(node)?.id)
      const parent: string | null = node.parentID
      node = parent ? docs.find(d => d.id === parent) : undefined
    }
    // Tool lookups in the same step must not replace its original binding.
    // Keep an explicit rejection so accounting cannot fall back to a later owner.
    if (!step && this.accounts.has(sid)) return
    // Start the check here, but let the context hook return: a native
    // verification can itself be waiting for this execution.
    const current = deliveredTurn(this.host.store.projectToken, owner) ?? owner
    const owns = current.autonomy && current.sessionID === sid && accounts.has(current.id)
    let busyAt: number | undefined
    const owned = owns
      ? this.host.native.ownsExecution(current, this.host.now(), false, at => { busyAt = at })
        .then(accepted => ({ accepted: accepted === true, busyAt }), () => ({ accepted: false, busyAt: undefined }))
      : undefined
    const opening = owns && current.autonomy?.turns === 0 && current.pendingInstruction
      ? { owner: current, messageID: current.pendingInstruction.messageID } : undefined
    if (accounts.size || step) this.accounts.set(sid, { runs: accounts, owned, opening })
  }

  // Capture the affected passes before yielding to the event FIFO. A child
  // step can exhaust its parent's budget before the child report arrives.
  queueUsage(enqueue: Enqueue, sid: string, created: number, tokens: number, cost: number, eventKey?: string) {
    const owner = this.owners.get(sid)
    const binding = this.accounts.get(sid)
    this.accounts.delete(sid)
    if (!isValidUsageDelta(tokens, cost)) return
    const accounts = binding?.runs ?? (owner && new Map([[owner.id, owner.runID]]))
    if (!accounts?.size) return
    const done = enqueue(async () => {
      const checked = binding?.owned ? await binding.owned : undefined
      if (checked && !checked.accepted) return
      const opening = binding?.opening && checked?.busyAt !== undefined
        ? { ...binding.opening, busyAt: checked.busyAt } : undefined
      const exhausted = await this.charge(sid, accounts, !!binding, created, tokens, cost, opening, eventKey)
      for (const doc of exhausted) await this.host.pauseBudget(doc)
    })
    return this.trackEvent({ project: this.host.store.projectToken, sessionID: sid, created, accounts, done })
  }

  private async charge(
    sid: string, accounts: ReadonlyMap<string, string | undefined>, bound: boolean,
    created: number, tokens: number, cost: number,
    opening?: { owner: MissionDocV3; messageID: string; busyAt: number }, eventKey?: string,
  ) {
    const exhausted: MissionDocV3[] = []
    for (const [id, runID] of accounts) {
      let rejected = false
      await withMissionLifecycleLock(this.host.store.projectToken, id, async () => {
        const readAccount = async () => {
          const stored = await this.host.store.get(id)
          const doc = stored && (deliveredTurn(this.host.store.projectToken, stored) ?? stored)
          const pending = doc && unconfirmedUsage(this.host.store.projectToken, doc)
          const merged = doc ? withPendingUsage(this.host.store.projectToken, doc) : undefined
          const state = merged?.autonomy
          const run = bound && state?.phase === "finished" ? merged?.runs.find(r => r.id === merged.reportedRunID)
            : merged && (activeRun(merged) ?? merged.runs.at(-1))
          const openingRejected = Boolean(opening && id === opening.owner.id && merged && state && !run?.shell
            && runID === run?.id && this.host.native.sameCoordinator(opening.owner, merged) && state.turns === 0
            && (merged.pendingInstruction?.messageID === opening.messageID || state.openingSince !== undefined)
            && opening.busyAt < this.host.native.openingStart(merged, opening.busyAt))
          return { doc, pending, decision: decideUsageAttribution({
            doc: merged, sid, runID, bound, created, tokens, cost, eventKey, openingRejected, pendingKeys: pending?.eventKeys,
          }) }
        }
        let { doc, pending, decision } = await readAccount()
        if (decision.action === "reject") { if (decision.stopAncestors) rejected = true; return }
        if (decision.action === "dedup") return
        // A Location can see an end without the context hook. Only this
        // fallback needs a live check; a bound final step can arrive late.
        if (!bound) {
          if (!doc || await this.host.native.ownsExecution(doc, created) !== true) return
          ;({ doc, pending, decision } = await readAccount())
          if (decision.action !== "charge") return
        }
        if (!doc) return
        const { usage } = decision
        const key = `${this.host.store.projectToken}:${id}`
        let charged: MissionDocV3
        try {
          charged = await this.writeUsage(doc, usage, "retry")
          if (pending && pendingUsage.get(key) === pending) pendingUsage.delete(key)
        } catch {
          // Keep this account only. The next ancestor must still receive its
          // own charge, even if this Location unloads before confirmation.
          pendingUsage.set(key, usage)
          await setImmediate()
          if (this.host.signal?.aborted) return
          const current = await this.host.store.get(id).catch(() => undefined)
          if (!current || !matchesUsage(current, usage)) return
          const resolved = await this.recoverUsage(current).catch(() => undefined)
          if (!resolved) return
          charged = resolved
        }
        if (charged.autonomy?.phase === "budget") exhausted.push(charged)
      }, "after-control")
      if (rejected) break
    }
    return exhausted
  }

  // Called with this Mission's lifecycle lock, including on a peer's startup.
  async recoverUsage(doc: MissionDocV3) {
    const usage = unconfirmedUsage(this.host.store.projectToken, doc)
    const state = doc.autonomy
    if (!usage || !state) return doc
    if (usageSettled(state, usage)) {
      this.host.track(doc)
      return doc
    }
    // Both the accounting write and the verified terminal write may have
    // failed. Replay the decision only on its original, still-active turn.
    const { terminal } = usage
    if (terminal && doc.status === "running" && state.phase === terminal.phase && state.since === terminal.since
      && state.turns === terminal.turns && state.attempts === terminal.attempts) {
      const current = withPendingUsage(this.host.store.projectToken, doc)
      if (current.autonomy?.phase !== "budget") return this.settleEvent(current, terminal)
    }
    return this.writeUsage(doc, usage, "confirm")
  }

  private async writeUsage(doc: MissionDocV3, usage: Usage, policy: "retry" | "confirm") {
    const saved = await this.host.store.update(doc.id, undefined, cur => {
      if (!matchesUsage(cur, usage)) throw new Error("Mission pass changed")
      const current = deliveredTurn(this.host.store.projectToken, cur) ?? cur
      if (!current.autonomy) throw new Error("Mission pass changed")
      return { ...current, autonomy: chargedState(current.autonomy, usage) }
    }, policy)
    this.host.emit(saved, doc)
    return saved
  }

  hasTrackedOwner(sid: string): boolean {
    return this.owners.has(sid)
  }

  // Claim the detailed event before its FIFO handler can wait behind a
  // generic session.get on this or another Location's lifecycle lock.
  queueEvent(
    enqueue: Enqueue, sessionID: string, created: number, event: ExecutionEvent, message?: string,
    coordinator?: Promise<MissionDocV3 | undefined>,
  ) {
    const done = enqueue(() => this.event(sessionID, created, event, message, coordinator))
    return this.trackEvent({ project: this.host.store.projectToken, sessionID, created, done })
  }

  trackEvent(pending: PendingEvent) {
    pendingEvents.add(pending)
    return pending.done.finally(() => { pendingEvents.delete(pending) })
  }

  pendingEvent(doc: MissionDocV3) {
    if (!doc.autonomy) return
    // Let the FIFO reject an older execution before replaying this hook.
    // Its busy timestamp fences the replay, not the queued event.
    const start = Math.max(doc.autonomy.since, this.host.native.openingStart(doc))
    for (const event of pendingEvents) {
      if (event.project !== this.host.store.projectToken) continue
      if (event.accounts) {
        if (event.accounts.has(doc.id) && event.accounts.get(doc.id) === activeRun(doc)?.id) return event
      } else if (event.sessionID === doc.sessionID && event.created >= start) return event
    }
  }

  private async event(
    sid: string, created: number, event: ExecutionEvent, message?: string,
    coordinator?: Promise<MissionDocV3 | undefined>,
  ) {
    // A different Location can start a draft before this Location sees its first context hook.
    const id = this.owners.get(sid)?.id
    const observed = id
      ? await this.host.store.eventCoordinator({ id })
      : await (coordinator ?? this.host.store.eventCoordinator({ sessionID: sid }))
    // A provisional wake can advance `since` and then restore it. Check
    // the timestamp only once the lifecycle transition has settled.
    if (!observed?.autonomy || observed.sessionID !== sid) return
    await this.applyEvent(observed, created, event, message)
  }

  async applyEvent(
    observed: MissionDocV3, created: number, event: ExecutionEvent, message?: string,
    retry?: { start: number; remaining: number },
  ): Promise<void> {
    const { id, sessionID: sid } = observed
    await withMissionLifecycleLock(this.host.store.projectToken, id, async () => {
      if (deliveries.has(`${this.host.store.projectToken}:${id}`)) {
        const stored = await this.host.store.get(id, true)
        if (stored?.autonomy && stored.status === "running") await this.host.repairDelivery(stored)
      }
      // Check identity against the resolved event owner, but keep the raw stored
      // document for opening ownership and persistence (never leak a synthetic pin).
      let stored: MissionDocV3 | undefined
      const doc = await this.host.store.eventCoordinator({ id }, (owner, raw) => { stored = raw; return owner })
      const state = stored?.autonomy
      const run = stored && activeRun(stored)
      if (!doc || !stored || !state || run?.shell || run?.id !== activeRun(observed)?.id ||
        !this.host.native.sameCoordinator(observed, doc) ||
        state.phase === "budget" || stored.status !== "running" || stored.sessionID !== sid ||
        created < Math.max(state.since, run?.startedAt ?? 0) || this.host.signal?.aborted) return
      // An explicit interruption revokes the pass even during admission.
      if (event !== "interrupt") {
        // A queue acknowledgement can publish dispatch as `since` during
        // the delay. Compare the effective boundary on both sides of it.
        const start = this.host.native.openingStart(stored)
        if (retry && (start !== retry.start || state.turns !== observed.autonomy?.turns
          || (state.phase !== "working" && state.phase !== "children"))) return
        const accepted = await this.host.native.ownsExecution(stored, created, !!retry, undefined, doc.nativeParentSessionID)
        const remaining = retry?.remaining ?? 2
        if (accepted === "unavailable" && remaining > 0 && sid) {
          // Keep the terminal ahead of a generic idle without holding the
          // lifecycle lock or blocking another session's accounting queue.
          const target = doc
          const done = delay(Math.min(this.host.retryDelayMs, 200), undefined, { signal: this.host.signal, ref: false })
            .then(() => this.applyEvent(target, created, event, message, { start, remaining: remaining - 1 }))
            .catch(error => { if (!this.host.signal?.aborted) console.warn("Mission terminal verification failed", error) })
          void this.trackEvent({ project: this.host.store.projectToken, sessionID: sid, created, done })
        }
        if (accepted !== true) return
      }
      const decision = this.host.terminalDecision(stored)
      if (!decision) return
      const { since, turns, phase, attempts } = state
      const retryAt = event === "quota" && attempts < 3 ? this.host.now() + 60_000 * 4 ** attempts : undefined
      const terminal = { since, turns, phase, attempts, event, retryAt, message: message && trimText(message, MISSION_SUMMARY_MAX) }
      const usage = unconfirmedUsage(this.host.store.projectToken, stored)
      if (usage) usage.terminal = terminal
      await this.settleEvent(decision, terminal)
    }, "after-control")
  }

  private async settleEvent(doc: MissionDocV3, { event, retryAt, message }: Terminal) {
    if (retryAt !== undefined) {
      const state = doc.autonomy
      if (!state) return doc
      const saved = await this.host.save(doc, { ...state, phase: "quota", attempts: state.attempts + 1, retryAt }, doc.status, "retry")
      this.host.schedule(saved)
      return saved
    }
    if (event === "interrupt") return this.host.suspend(doc, "interrupted")
    if (event === "inactivity") return this.host.failOrSuspend(doc, "interrupted", INACTIVITY_PASS_SUMMARY)
    return this.host.failOrSuspend(doc, "error", message?.trim() || (event === "quota" ? QUOTA_PASS_SUMMARY : ERROR_PASS_SUMMARY))
  }
}
