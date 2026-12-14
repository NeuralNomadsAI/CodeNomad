import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { setImmediate, setTimeout as delay } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import { Effect } from "effect"
import type { Plugin } from "@opencode/plugin/effect"
import { firstLaunchStatus, isRunningShellPass, lastPassOutcome, type MissionNativeBridge } from "./runtime-helpers"
import { hubSlot } from "./runtime-hub"
import { calendarCheck, idleReads, nextObservation, withMissionLifecycleLock, type IdleCapture, type IdleHandoff, type IdleTarget } from "./runtime-locks"
import { MISSION_SUMMARY_MAX, activeRun, trimText, type Autonomy, type MissionDocV3 } from "./schema"
import { requireRevision, type MissionStoreV3 } from "./store"

const STALLED_PASS_SUMMARY = "Stopped after five turns without task progress"
const ERROR_PASS_SUMMARY = "Coordinator execution failed"
const DELIVERY_PASS_SUMMARY = "The continuation could not be delivered to the coordinator conversation"
const QUOTA_PASS_SUMMARY = "Provider quota retries exhausted"
const INACTIVITY_PASS_SUMMARY = "Coordinator execution timed out for inactivity"
type ExecutionEvent = "interrupt" | "inactivity" | "quota" | "error"

// The lifecycle lock serializes Locations, but a successful native enqueue
// can outlive both storage attempts and the Location that sent it.
export type DeliveryOwner = Pick<MissionDocV3, "sessionID" | "adoptedMarkerID" | "nativeParentSessionID" | "parentID"> & {
  inherited?: string | null
}

export function deliveryOwner(doc: MissionDocV3): DeliveryOwner {
  const { sessionID, adoptedMarkerID, nativeParentSessionID, parentID } = doc
  return { sessionID, adoptedMarkerID, nativeParentSessionID, parentID }
}

// The first move pins the old parent's session, or null for a root.
// Only accept the pin witnessed by the original admission.
export function sameDeliveryOwner(doc: MissionDocV3, owner: DeliveryOwner) {
  if (doc.sessionID !== owner.sessionID || doc.adoptedMarkerID !== owner.adoptedMarkerID) return false
  if (owner.nativeParentSessionID !== undefined) return doc.nativeParentSessionID === owner.nativeParentSessionID
  if (doc.nativeParentSessionID === undefined) return doc.parentID === owner.parentID
  return doc.nativeParentSessionID === (owner.parentID === null ? null : owner.inherited)
}

type TurnIdentity = DeliveryOwner & {
  runID?: string
  before: Pick<Autonomy, "phase" | "turns" | "since" | "retryAt" | "pendingPrompt">
}
type DeliveryReceipt = TurnIdentity & {
  revision: number
  after: Pick<Autonomy, "turns" | "since" | "stalls" | "progress" | "sharedBusyAt">
}
type Enqueue = (work: () => Promise<void>) => Promise<void>
type IdleObservation = { busyAt?: number; hook?: boolean; handoff?: (doc: MissionDocV3) => void }
type Terminal = Pick<Autonomy, "since" | "turns" | "phase" | "attempts"> & {
  event: ExecutionEvent; message?: string; retryAt?: number
}
type Usage = Pick<Autonomy, "tokens" | "cost"> & Pick<MissionDocV3, "sessionID" | "revision"> & {
  runID?: string; terminal?: Terminal
}
type PendingEvent = {
  project: string; sessionID: string; created: number; done: Promise<void>
  accounts?: ReadonlyMap<string, string | undefined>
}
const deliveries = hubSlot("autonomy.deliveries", () => new Map<string, DeliveryReceipt>())
const pendingEvents = hubSlot("autonomy.pendingEvents", () => new Set<PendingEvent>())
const pendingUsage = hubSlot("autonomy.pendingUsage", () => new Map<string, Usage>())

// Absolute totals make a lost write acknowledgement safe to confirm. A
// reporting step can arrive after its coordinator has closed the pass.
function matchesUsage(doc: MissionDocV3, usage: Usage) {
  const run = doc.autonomy?.phase === "finished" ? doc.runs.find(r => r.id === doc.reportedRunID) : activeRun(doc)
  return doc.autonomy && doc.status !== "stopped" && doc.sessionID === usage.sessionID
    && doc.revision >= usage.revision && !run?.shell && run?.status !== "stopped" && run?.id === usage.runID
}

function chargedState(state: Autonomy, usage: Usage): Autonomy {
  const tokens = Math.max(state.tokens, usage.tokens)
  const exhausted = state.phase !== "finished" && state.tokenBudget !== undefined && tokens - (state.budgetBase ?? 0) >= state.tokenBudget
  return { ...state, tokens, cost: Math.max(state.cost, usage.cost), phase: exhausted ? "budget" : state.phase }
}

function unconfirmedUsage(project: string, doc: MissionDocV3) {
  const usage = pendingUsage.get(`${project}:${doc.id}`)
  return usage && matchesUsage(doc, usage) ? usage : undefined
}

export function withPendingUsage(project: string, doc: MissionDocV3) {
  const usage = unconfirmedUsage(project, doc)
  return usage ? { ...doc, autonomy: chargedState(doc.autonomy!, usage) } : doc
}

function matchesTurn(doc: MissionDocV3, receipt: TurnIdentity) {
  const { before } = receipt
  const state = doc.autonomy
  return state && doc.status === "running" && sameDeliveryOwner(doc, receipt) && receipt.runID === activeRun(doc)?.id
    && before.phase === state.phase && before.retryAt === state.retryAt && before.since === state.since && before.turns === state.turns
    && before.pendingPrompt === state.pendingPrompt
}

// Use the accepted turn for ownership reads and fold it into the next
// write. Only publication of the saved document retires its receipt.
export function deliveredTurn(project: string, doc: MissionDocV3): MissionDocV3 | undefined {
  const receipt = deliveries.get(`${project}:${doc.id}`)
  if (!receipt || doc.revision < receipt.revision || doc.pendingInstruction || !matchesTurn(doc, receipt)) return
  const { waiting, retryAt, backgroundAt, pendingPrompt, openingSince, ...working } = doc.autonomy!
  return { ...doc, autonomy: { ...working, ...receipt.after, phase: "working" } }
}

export function newPass(now: number, tokenBudget?: number): Autonomy {
  return { phase: "working", turns: 0, stalls: 0, attempts: 0, tokens: 0, cost: 0, since: now,
    ...(tokenBudget === undefined ? {} : { tokenBudget }) }
}

// A finish identifies its wait by this stamp, even across Locations.
export function renewedBackgroundAt(state: Autonomy, now: number) {
  return state.backgroundAt === undefined ? now : Math.max(now, state.backgroundAt + 1)
}

export { activeRun }

export function pendingText(doc: MissionDocV3) {
  const state = doc.autonomy
  if (!doc.pendingInstruction && state?.since === 0 && state.turns === 0) return state.pendingPrompt
}

// Give a text-only opening a stable native identity before resetting
// autonomy on Resume, or before a blocked admission suspends the branch.
export function openingInstruction(doc: MissionDocV3): MissionDocV3["pendingInstruction"] {
  const text = pendingText(doc)
  if (text === undefined || !doc.sessionID) return doc.pendingInstruction
  const run = activeRun(doc)
  if (!run || run.shell) return
  return { sessionID: doc.sessionID, runID: run.id, messageID: SessionMessage.ID.create(), text }
}

// A coordinator may already have requested a child wait when the native
// acknowledgement is lost. Settle that receipt without losing the wait.
export function canSettleOpening(doc: MissionDocV3): doc is MissionDocV3 & { autonomy: Autonomy } {
  return doc.autonomy?.phase === "working" || (!!doc.pendingInstruction && doc.autonomy?.phase === "children")
}

/** A running scheduled pass, by its record, even when its last schedule was disabled meanwhile. */
export function isScheduledPass(mission: MissionDocV3): boolean {
  const run = activeRun(mission)
  if (run?.shell) return false
  return mission.schedules.some(s => s.enabled) || !!run &&
    (mission.calendarPass === true || run.trigger === "schedule" || mission.launchLimit !== undefined || mission.launchEndsAt !== undefined)
}

// Neither a new timestamp nor a differently worded progress message proves progress.
function progress(doc: MissionDocV3) {
  const resolved = doc.nodes.filter(n => n.status === "completed").length
  const started = doc.nodes.filter(n => n.status === "running" || n.status === "completed").length
  return { resolved, started }
}

export class MissionBudgetExhausted extends Error {}

async function interruptWorkers(native: MissionNativeBridge, doc: MissionDocV3,
  owns: (doc: MissionDocV3, sid: string) => boolean, retryBusy = false) {
  for (const n of doc.nodes) {
    if (n.kind !== "task" || n.status !== "running" || !n.sessionID || n.sessionID === doc.sessionID) continue
    if (owns(doc, n.sessionID)) await native.interruptAssignedSession(n.sessionID, doc, retryBusy)
  }
}

/** Reserve the workers before cancellation retires their assignments. */
export async function failAutonomousPass(store: MissionStoreV3, native: MissionNativeBridge, doc: MissionDocV3,
  ts: number, phase: Autonomy["phase"], summary?: string, failedScheduleID?: string) {
  const runID = activeRun(doc)?.id
  const { waiting, retryAt, backgroundAt, pendingPrompt, ...state } = doc.autonomy!
  const settled = await store.withReadRetry().withControlSessions([doc], async (owns, [current]) => {
    const closed = await store.update(doc.id, undefined, cur => {
      if (cur.status !== "running" || cur.sessionID !== doc.sessionID || activeRun(cur)?.id !== runID ||
        (doc.pendingInstruction && (native.interrupted(doc) || !isDeepStrictEqual(cur.pendingInstruction, doc.pendingInstruction)))) {
        throw new Error("Mission pass changed")
      }
      return {
        ...cur, status: cur.schedules.some(s => s.enabled) ? "idle" : "failed",
        autonomy: { ...state, phase, since: ts },
        nodes: cur.nodes.map(n => n.kind === "task" && n.status === "running"
          ? { ...n, status: "cancelled", updatedAt: ts } : n),
        schedules: cur.schedules.map(s => s.id === failedScheduleID ? { ...s, lastOutcome: "failed" } : s),
        runs: cur.runs.map(r => r.id === runID ? { ...r, status: "failed", endedAt: ts, summary } : r),
      }
    }, "retry")
    native.cancelPrompts(doc.id)
    await interruptWorkers(native, current!, owns, true)
    return closed
  })
  return native.reconcileAutomations(settled)
}

function hasTaskWork(doc: MissionDocV3) {
  return doc.nodes.some(n => n.kind === "task" && (n.status === "running" || n.status === "ready"))
}

export class MissionAutonomy {
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>()
  private readonly owners = new Map<string, { id: string; runID?: string }>()
  private readonly accounts = new Map<string, {
    runs: Map<string, string | undefined>
    owned?: Promise<{ accepted: boolean; busyAt?: number }>
    opening?: { owner: MissionDocV3; messageID: string }
  }>()
  private readonly watchedTurns = new Map<string, Pick<Autonomy, "since" | "turns" | "retryAt">>()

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
    signal?.addEventListener("abort", () => {
      for (const timer of this.timers.values()) clearTimeout(timer)
      for (const map of [this.timers, this.owners, this.accounts, this.watchedTurns]) map.clear()
    }, { once: true })
  }

  // The context hook already resolved native descendants and the Mission tree.
  bindUsage(sid: string, owner: MissionDocV3, docs: readonly MissionDocV3[], step: boolean) {
    const accounts = new Map<string, string | undefined>()
    let node: MissionDocV3 | undefined = owner
    const visited = new Set<string>()
    while (node && !visited.has(node.id)) {
      visited.add(node.id)
      if (withPendingUsage(this.store.projectToken, node).autonomy?.phase === "budget") {
        if (node.autonomy?.phase !== "budget") void this.pause.budget(node)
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
    const current = deliveredTurn(this.store.projectToken, owner) ?? owner
    const owns = current.autonomy && current.sessionID === sid && accounts.has(current.id)
    let busyAt: number | undefined
    const owned = owns
      ? this.native.ownsExecution(current, this.now(), false, at => { busyAt = at })
        .then(accepted => ({ accepted: accepted === true, busyAt }), () => ({ accepted: false, busyAt: undefined }))
      : undefined
    const opening = owns && current.autonomy?.turns === 0 && current.pendingInstruction
      ? { owner: current, messageID: current.pendingInstruction.messageID } : undefined
    if (accounts.size || step) this.accounts.set(sid, { runs: accounts, owned, opening })
  }

  track(doc: MissionDocV3) {
    if (!doc.autonomy || !doc.sessionID) return
    this.native.releaseOpening(doc)
    if (!this.watching(doc)) this.watchedTurns.delete(doc.id)
    if (doc.status === "running") this.owners.set(doc.sessionID, { id: doc.id, runID: activeRun(doc)?.id })
    else this.owners.delete(doc.sessionID)
    if (doc.status !== "running" || doc.autonomy.phase !== "quota") this.cancel(doc.id)
    const key = `${this.store.projectToken}:${doc.id}`
    const usage = pendingUsage.get(key)
    if (usage && doc.revision >= usage.revision && (!matchesUsage(doc, usage)
      || (doc.autonomy.tokens >= usage.tokens && doc.autonomy.cost >= usage.cost))) pendingUsage.delete(key)
    const receipt = deliveries.get(key)
    if (receipt && doc.revision >= receipt.revision && !matchesTurn(doc, receipt)) deliveries.delete(key)
  }

  private cancel(id: string) {
    clearTimeout(this.timers.get(id))
    this.timers.delete(id)
  }

  private async save(doc: MissionDocV3, change: Autonomy | ((current: Autonomy) => Autonomy), status = doc.status, policy?: "retry") {
    const store = doc.autonomy?.phase === "children" || (typeof change === "function" || change.phase === "children") ? this.store.withReadRetry(2) : this.store
    let updated = await store.update(doc.id, undefined, cur => {
      const run = activeRun(cur)
      if (!cur.autonomy || cur.status !== doc.status || cur.sessionID !== doc.sessionID || run?.id !== activeRun(doc)?.id) {
        throw new Error("Mission pass changed")
      }
      const autonomy = typeof change === "function" ? change(deliveredTurn(this.store.projectToken, cur)?.autonomy ?? cur.autonomy) : change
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
    const { waiting, retryAt, backgroundAt, pendingPrompt, ...state } = doc.autonomy!
    // The opening receipt can arrive after this suspension. Resume needs the
    // execution start, not the timestamp at which we processed the interrupt.
    if (phase === "interrupted") this.native.cancelPrompts(doc.id, "pause")
    return this.save(doc, { ...state, phase }, "paused")
  }

  private async failOrSuspend(doc: MissionDocV3, phase: Autonomy["phase"], reason: string) {
    if (!isScheduledPass(doc)) return this.suspend(doc, phase)
    const summary = trimText(reason, MISSION_SUMMARY_MAX)
    const updated = await failAutonomousPass(this.store, this.native, doc, this.now(), phase, summary)
    this.emit(updated, doc)
    if (updated.parentID) await this.syncParent({ ...updated, status: "failed" }, summary)
    return updated
  }

  private async wake(doc: MissionDocV3, text: string, state = doc.autonomy!, sharedBusyAt?: number, priorBackgroundAt?: number, inheritedHandoff?: (doc: MissionDocV3) => void) {
    const hook = sharedBusyAt === undefined ? undefined : { busyAt: sharedBusyAt, hook: true }
    if (!doc.sessionID || this.signal?.aborted || doc.status !== "running" || this.native.interrupted(doc) || this.deferDecision(doc, hook)) {
      if (this.signal?.aborted) inheritedHandoff?.(doc); return
    }
    const stalled = state.stalls >= 5
    const { waiting, retryAt, backgroundAt, pendingPrompt, openingSince, sharedBusyAt: _shared, ...working } = state
    const turns = state.turns + (pendingPrompt === undefined ? 1 : 0)
    // Reserve child continuations before admission for ancestor releases.
    // An opening keeps its text until acceptance, even on a child.
    const next = doc.parentID && !stalled && pendingPrompt === undefined
      ? await this.save(doc, { ...working, phase: "working", since: this.now(), turns, sharedBusyAt }, doc.status, "retry") : undefined
    const restore = () => next && this.save(next, doc.autonomy!, doc.status, "retry")
    // Closing a stalled pass needs the same ancestry and native outcome
    // checks as a wake, but must never switch the coordinator's profile.
    const target = stalled ? { ...doc, profiles: undefined } : next ?? doc
    const checkOutcome = stalled || state.phase === "children" ? doc : undefined
    const owner = next ? undefined : deliveryOwner(doc)
    // Scope reentrant capture only to admission and its work check; bound per reader instance.
    const key = `${this.store.projectToken}:${doc.id}`, runID = activeRun(doc)?.id
    const sameTurn = (seen: MissionDocV3, base?: MissionDocV3) =>
      !!base?.autonomy && seen.autonomy?.turns === base.autonomy.turns && seen.autonomy.since === base.autonomy.since
    let reentrant: { owned: boolean; at: number; observed: number } | undefined
    const readers = new Map<object, { replay: (handoff?: IdleHandoff) => void; alive: () => boolean }>()
    const admissionRead = {
      renewed: false,
      onIdle: (owned: boolean, at: number, replay: (handoff?: IdleHandoff) => void, capture?: IdleCapture) => {
        const seen = capture?.mission
        if (seen && (seen.id !== doc.id || seen.sessionID !== doc.sessionID || activeRun(seen)?.id !== runID
          || (!sameTurn(seen, doc) && !sameTurn(seen, next)))) return false
        reentrant = { owned, at, observed: capture?.observed ?? nextObservation() }
        const reader = capture?.reader ?? replay
        readers.delete(reader); readers.set(reader, { replay, alive: capture?.alive ?? (() => true) })
        return true
      },
    }
    const replayPeer = (restored: MissionDocV3, reconcileBusyAt?: number) => {
      if (!reentrant || !restored.sessionID || !restored.autonomy) return false
      const targetDoc: IdleTarget = { missionID: restored.id, sessionID: restored.sessionID, runID: activeRun(restored)?.id, turns: restored.autonomy.turns, since: restored.autonomy.since }
      const entries = [...readers.values()]
      for (let i = entries.length - 1; i >= 0; i--) if (entries[i]!.alive()) { entries[i]!.replay({ ...reentrant, target: targetDoc, reconcileBusyAt }); return true }
      return false
    }
    const ownRead = !idleReads.has(key)
    let admission: Awaited<ReturnType<MissionNativeBridge["autonomousAdmission"]>>
    let renewedWork: number | "unavailable" | "abort" | undefined
    if (ownRead) idleReads.set(key, admissionRead)
    try {
      admission = await this.native.autonomousAdmission(target, { since: state.since, waiting: checkOutcome, sharedBusyAt, owner })
      if (admission === "ready" && !this.signal?.aborted && !this.native.interrupted(doc) && !this.deferDecision(doc, hook)) {
        while (reentrant?.owned) {
          const signal = reentrant
          const accepted = await this.native.acceptsOpeningSignal(doc, signal.at)
          if (this.signal?.aborted || this.native.interrupted(doc) || this.deferDecision(doc, hook)) { renewedWork = "abort"; break }
          if (reentrant !== signal) continue
          if (accepted === true) { renewedWork = signal.at; break }
          if (accepted === "unavailable") { renewedWork = "unavailable"; break }
          break
        }
      }
    } finally {
      if (ownRead && idleReads.get(key) === admissionRead) idleReads.delete(key)
    }
    if (this.signal?.aborted || admission === "blocked" || admission === "changed"
      || this.native.interrupted(doc) || this.deferDecision(doc, hook) || renewedWork === "abort") {
      const restored = await restore(), current = restored ?? doc
      if (!replayPeer(current) && this.signal?.aborted) inheritedHandoff?.(current)
      return restored
    }
    if (admission === "ended") {
      const restored = await restore() ?? doc
      const handoff = (current: MissionDocV3) => { if (!replayPeer(current, sharedBusyAt)) inheritedHandoff?.(current) }
      if (this.signal?.aborted) { handoff(restored); return }
      await this.reconcile(restored, { busyAt: sharedBusyAt, handoff })
      return
    }
    if (admission === "failed" || admission === "interrupted") return this.settleOutcome(doc, admission)
    if (admission === "refused") return this.failOrSuspend(doc, "error", DELIVERY_PASS_SUMMARY)
    if ((admission === "unavailable" || renewedWork === "unavailable") && state.phase === "quota") {
      const restored = await restore(), current = restored ?? doc
      if (!replayPeer(current) && this.signal?.aborted) inheritedHandoff?.(current)
      return "unavailable" as const
    }
    if (admission !== "ready" || renewedWork === "unavailable") return this.suspend(await restore() ?? doc, "blocked")
    if (typeof renewedWork === "number") {
      const prior = priorBackgroundAt !== undefined ? { ...doc.autonomy!, backgroundAt: priorBackgroundAt } : doc.autonomy!
      return this.save(next ?? doc, { ...doc.autonomy!, backgroundAt: renewedBackgroundAt(prior, renewedWork) }, doc.status, "retry")
    }
    if (stalled) return this.failOrSuspend({ ...doc, autonomy: state }, "stalled", STALLED_PASS_SUMMARY)
    const since = this.now()
    const sent = await this.native.runSafe(this.ctx.session.synthetic({
      sessionID: Session.ID.make(doc.sessionID), text,
      metadata: { missionID: doc.id, runID: activeRun(doc)?.id, turn: turns },
    }).pipe(Effect.as(true)), false)
    if (!sent) return this.signal?.aborted ? restore() : this.failOrSuspend(doc, "error", DELIVERY_PASS_SUMMARY)
    if (!owner) return next
    const before = doc.autonomy!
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
    const state = doc.autonomy!
    if (doc.status !== "running" || state.phase !== "working" || hasTaskWork(doc)) return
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
  async recordOpeningBackground(doc: MissionDocV3, background: boolean, pausedWait?: number) {
    const instruction = doc.pendingInstruction
    // A concurrent write may have installed a wait since the hook's snapshot.
    if (!instruction) return doc
    let recorded = false
    const updated = await this.store.update(doc.id, undefined, cur => {
      if (!this.native.sameOpeningTurn(doc, cur, pausedWait)) return cur
      const backgroundAt = background ? renewedBackgroundAt(cur.autonomy!, this.now()) : undefined
      recorded = true
      return { ...cur, autonomy: { ...cur.autonomy!, backgroundAt } }
    }, "retry")
    this.emit(updated)
    return recorded ? undefined : updated
  }

  // Called under the same lifecycle lock as pause, stop and final reports.
  async idle(doc: MissionDocV3, background = false, unavailable = false, sharedBusyAt?: number, retryClear = false, handoff?: (doc: MissionDocV3) => void) {
    if (unconfirmedUsage(this.store.projectToken, doc)) {
      const current = await this.beforeDecision(doc)
      if (!current) { if (this.signal?.aborted) handoff?.(doc); return }
      doc = current
    }
    if (unavailable) {
      if (!doc.pendingInstruction && doc.autonomy?.phase === "working") return this.suspend(doc, "blocked")
      return
    }
    if (doc.pendingInstruction) {
      if (background || doc.autonomy?.backgroundAt !== undefined) await this.recordOpeningBackground(doc, background)
      return
    }
    doc = await this.repairDelivery(doc) ?? doc
    const state = doc.autonomy!
    const quotaSettled = state.phase === "quota" && !this.timers.has(doc.id) && (state.retryAt ?? 0) <= this.now()
    if (doc.status !== "running" || (state.phase !== "working" && state.phase !== "children" && !quotaSettled)) return
    // OpenCode's completion notice wakes this session, even across a Location reload.
    if (background) return this.save(doc, current => ({ ...current, backgroundAt: renewedBackgroundAt(current, this.now()) }))
    let priorWait: number | undefined
    if (state.backgroundAt !== undefined) {
      priorWait = state.backgroundAt
      const { backgroundAt, ...rest } = state
      const cleared = await this.save(doc, rest, doc.status, "retry").catch(error => {
        if (retryClear) return undefined
        throw error
      })
      if (!cleared) return "clear-unavailable" as const
      doc = cleared
    }
    const text = pendingText(doc)
    if (text !== undefined) return this.wake(doc, text, state, sharedBusyAt, priorWait, handoff)
    if (state.phase === "children") return this.checkChildren(doc)
    if (await this.waitForChildren(doc)) return
    const result = await this.advance(doc, sharedBusyAt, undefined, priorWait, handoff)
    // A deadline that found a busy session handed admission to this hook.
    // Keep its single delayed verification if the live reads failed here.
    if (result === "unavailable") return this.schedule(doc, "idle")
    return result
  }

  private advance(doc: MissionDocV3, sharedBusyAt?: number, notice?: string, priorBackgroundAt?: number, handoff?: (doc: MissionDocV3) => void) {
    const state = doc.autonomy!
    const { resolved, started } = progress(doc)
    const advanced = !state.progress || resolved > state.progress.resolved || started > state.progress.started
    const stalls = advanced ? 0 : state.stalls + 1
    const proposed = { ...state, stalls, progress: {
      resolved: Math.max(state.progress?.resolved ?? 0, resolved),
      started: Math.max(state.progress?.started ?? 0, started),
    } }
    return this.wake(doc, notice ?? (stalls >= 2
      ? "No task advanced. Change strategy, record concrete results, or report the blocker with tools.mission.report."
      : "Continue the Mission from its current plan. Record task outcomes and finish with tools.mission.report."), proposed, sharedBusyAt, priorBackgroundAt, handoff)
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
    if (doc.pendingInstruction) return
    if (unconfirmedUsage(this.store.projectToken, doc)) {
      const current = await this.beforeDecision(doc)
      if (!current) return
      doc = current
    }
    const delivered = await this.repairDelivery(doc)
    if (delivered) return delivered
    if (doc.autonomy!.backgroundAt !== undefined) return
    if (hasTaskWork(doc)) return reporting ? undefined : this.advanceAfterWait(doc)
    let released = false
    for (const id of doc.autonomy!.waiting ?? []) {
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
    if (current?.autonomy?.phase !== "children" || current.status !== "running" || current.sessionID !== doc.sessionID
      || activeRun(current)?.id !== activeRun(doc)?.id) return
    if (hasTaskWork(current)) return reporting ? undefined : this.advanceAfterWait(current)
    if (!released) return
    return this.advanceAfterWait(current, "Sub-Mission state changed. Read the updated plan and results with tools.mission.read before continuing.")
  }

  private async advanceAfterWait(doc: MissionDocV3, notice?: string) {
    const activity = doc.autonomy!.sharedBusyAt !== undefined && await this.native.sessionActivity(doc.sessionID!, doc)
    if (activity === "unavailable") return this.suspend(doc, "blocked")
    const shared = activity && activity.busy && activity.busyAt === doc.autonomy!.sharedBusyAt ? activity.busyAt : undefined
    const result = await this.advance(doc, shared, notice)
    return result === "unavailable" ? undefined : result
  }

  private async repairDelivery(doc: MissionDocV3) {
    const delivered = deliveredTurn(this.store.projectToken, doc)
    if (delivered) return this.save(doc, delivered.autonomy!, doc.status, "retry")
  }

  private schedule(doc: MissionDocV3, retry?: "timer" | "idle") {
    this.cancel(doc.id)
    const at = doc.autonomy!.retryAt!
    const runID = activeRun(doc)?.id
    const matches = (current: MissionDocV3 | undefined) => current?.status === "running"
      && current.sessionID === doc.sessionID && current.adoptedMarkerID === doc.adoptedMarkerID
      && current.nativeParentSessionID === doc.nativeParentSessionID && activeRun(current)?.id === runID
      && current.autonomy?.phase === "quota" && current.autonomy.retryAt === at
      && current.autonomy.turns === doc.autonomy!.turns && current.autonomy.since === doc.autonomy!.since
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
  queueUsage(enqueue: Enqueue, sid: string, created: number, tokens: number, cost: number) {
    const owner = this.owners.get(sid)
    const binding = this.accounts.get(sid)
    this.accounts.delete(sid)
    const accounts = binding?.runs ?? (owner && new Map([[owner.id, owner.runID]]))
    if (!accounts?.size) return
    const done = enqueue(async () => {
      const checked = binding?.owned ? await binding.owned : undefined
      if (checked && !checked.accepted) return
      const opening = binding?.opening && checked?.busyAt !== undefined
        ? { ...binding.opening, busyAt: checked.busyAt } : undefined
      const exhausted = await this.charge(sid, accounts, !!binding, created, tokens, cost, opening)
      for (const doc of exhausted) await this.pause.budget(doc)
    })
    return this.trackEvent({ project: this.store.projectToken, sessionID: sid, created, accounts, done })
  }

  private async charge(
    sid: string,
    accounts: ReadonlyMap<string, string | undefined>,
    bound: boolean,
    created: number,
    tokens: number,
    cost: number,
    opening?: { owner: MissionDocV3; messageID: string; busyAt: number },
  ) {
    const exhausted: MissionDocV3[] = []
    for (const [id, runID] of accounts) {
      let rejected = false
      await withMissionLifecycleLock(this.store.projectToken, id, async () => {
        const stored = await this.store.get(id)
        const doc = stored && (deliveredTurn(this.store.projectToken, stored) ?? stored)
        const state = doc?.autonomy
        // Shell passes keep the previous coordinator's accounting. Only its
        // bound final step can charge it, never a later coordinator pass.
        const finalStep = bound && state?.phase === "finished"
        // The report names the coordinator even when a command was appended
        // later without a shell marker. A subsequent report replaces that ID.
        const run = finalStep ? doc?.runs.find(r => r.id === doc.reportedRunID)
          : doc && (activeRun(doc) ?? doc.runs.at(-1))
        // An opening bound before its message timestamp was published can prove
        // to predate the refined boundary once confirmation records it.
        if (opening && id === opening.owner.id && doc && state && !run?.shell
          && runID === run?.id && this.native.sameCoordinator(opening.owner, doc)
          && state.turns === 0 && (doc.pendingInstruction?.messageID === opening.messageID || state.openingSince !== undefined)
          && opening.busyAt < this.native.openingStart(doc, opening.busyAt)) {
          rejected = true
          return
        }
        if (!doc || !state || run?.shell || created < (run?.startedAt ?? state.since)) return
        if (runID !== run?.id || (!bound && doc.sessionID !== sid)) return
        // The reporting tool can finish the pass before its step usage arrives.
        if (finalStep ? !run || run.status === "stopped" || doc.status === "stopped" : doc.status !== "running") return
        // A Location can see an end without the context hook. Only this
        // fallback needs a live check; a bound final step can arrive late.
        if (!bound && await this.native.ownsExecution(doc, created) !== true) return
        const base = withPendingUsage(this.store.projectToken, doc).autonomy!
        const usage = { runID, sessionID: doc.sessionID, revision: doc.revision, tokens: base.tokens + tokens, cost: base.cost + cost }
        let charged: MissionDocV3
        try {
          charged = await this.writeUsage(doc, usage, "retry")
        } catch {
          // Keep this account only. The next ancestor must still receive its
          // own charge, even if this Location unloads before confirmation.
          pendingUsage.set(`${this.store.projectToken}:${id}`, usage)
          await setImmediate()
          if (this.signal?.aborted) return
          const current = await this.store.get(id).catch(() => undefined)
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

  private async beforeDecision(doc: MissionDocV3) {
    // A child's budget pause can publish its link inside this same FIFO.
    // Only a later independent wake may retry an unresolved charge.
    if (this.pendingEvent(doc)) return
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
  async recoverUsage(doc: MissionDocV3) {
    const usage = unconfirmedUsage(this.store.projectToken, doc)
    if (!usage) return doc
    if (doc.autonomy!.tokens >= usage.tokens && doc.autonomy!.cost >= usage.cost) {
      this.track(doc)
      return doc
    }
    // Both the accounting write and the verified terminal write may have
    // failed. Replay the decision only on its original, still-active turn.
    const { terminal } = usage
    const state = doc.autonomy!
    if (terminal && doc.status === "running" && state.phase === terminal.phase && state.since === terminal.since
      && state.turns === terminal.turns && state.attempts === terminal.attempts) {
      const current = withPendingUsage(this.store.projectToken, doc)
      if (current.autonomy?.phase !== "budget") return this.settleEvent(current, terminal)
    }
    return this.writeUsage(doc, usage, "confirm")
  }

  private async writeUsage(doc: MissionDocV3, usage: Usage, policy: "retry" | "confirm") {
    const saved = await this.store.update(doc.id, undefined, cur => {
      if (!matchesUsage(cur, usage)) throw new Error("Mission pass changed")
      const current = deliveredTurn(this.store.projectToken, cur) ?? cur
      return { ...current, autonomy: chargedState(current.autonomy!, usage) }
    }, policy)
    this.emit(saved, doc)
    return saved
  }

  // Claim the detailed event before its FIFO handler can wait behind a
  // generic session.get on this or another Location's lifecycle lock.
  queueEvent(enqueue: Enqueue, sessionID: string, created: number, event: ExecutionEvent, message?: string) {
    const done = enqueue(() => this.event(sessionID, created, event, message))
    return this.trackEvent({ project: this.store.projectToken, sessionID, created, done })
  }

  private trackEvent(pending: PendingEvent) {
    pendingEvents.add(pending)
    return pending.done.finally(() => { pendingEvents.delete(pending) })
  }

  private pendingEvent(doc: MissionDocV3) {
    // Let the FIFO reject an older execution before replaying this hook.
    // Its busy timestamp fences the replay, not the queued event.
    const start = Math.max(doc.autonomy!.since, this.native.openingStart(doc))
    for (const event of pendingEvents) {
      if (event.project !== this.store.projectToken) continue
      if (event.accounts) {
        if (event.accounts.has(doc.id) && event.accounts.get(doc.id) === activeRun(doc)?.id) return event
      } else if (event.sessionID === doc.sessionID && event.created >= start) return event
    }
  }

  private deferDecision(doc: MissionDocV3, observation?: IdleObservation) {
    const pending = this.pendingEvent(doc)
    if (!pending) return !!unconfirmedUsage(this.store.projectToken, doc)
    // The FIFO itself needs this lifecycle lock. Return to the hook now;
    // only a still-current turn may retry after a stale event or partial charge.
    const { id } = doc
    const turn = { ...deliveryOwner(doc), runID: activeRun(doc)?.id, before: doc.autonomy! }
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

  private async event(sid: string, created: number, event: ExecutionEvent, message?: string) {
    // A different Location can start a draft before this Location sees its first context hook.
    const id = this.owners.get(sid)?.id
    const observed = await this.store.eventCoordinator(id ? { id } : { sessionID: sid })
    // A provisional wake can advance `since` and then restore it. Check
    // the timestamp only once the lifecycle transition has settled.
    if (!observed?.autonomy || observed.sessionID !== sid) return
    await this.applyEvent(observed, created, event, message)
  }

  async applyEvent(observed: MissionDocV3, created: number, event: ExecutionEvent, message?: string,
    retry?: { start: number; remaining: number }): Promise<void> {
    const { id, sessionID: sid } = observed
    await withMissionLifecycleLock(this.store.projectToken, id, async () => {
      if (deliveries.has(`${this.store.projectToken}:${id}`)) {
        const stored = await this.store.get(id, true)
        if (stored?.autonomy && stored.status === "running") await this.repairDelivery(stored)
      }
      const doc = await this.store.eventCoordinator({ id })
      const state = doc?.autonomy
      const run = doc && activeRun(doc)
      if (!doc || !state || run?.shell || run?.id !== activeRun(observed)?.id ||
        !this.native.sameCoordinator(observed, doc) ||
        state.phase === "budget" || doc.status !== "running" || doc.sessionID !== sid ||
        created < Math.max(state.since, run?.startedAt ?? 0) || this.signal?.aborted) return
      // An explicit interruption revokes the pass even during admission.
      if (event !== "interrupt") {
        // A queue acknowledgement can publish dispatch as `since` during
        // the delay. Compare the effective boundary on both sides of it.
        const start = this.native.openingStart(doc)
        if (retry && (start !== retry.start || state.turns !== observed.autonomy?.turns
          || (state.phase !== "working" && state.phase !== "children"))) return
        const accepted = await this.native.ownsExecution(doc, created, !!retry)
        const remaining = retry?.remaining ?? 2
        if (accepted === "unavailable" && remaining > 0 && sid) {
          // Keep the terminal ahead of a generic idle without holding the
          // lifecycle lock or blocking another session's accounting queue.
          const target = doc
          const done = delay(Math.min(this.retryDelayMs, 200), undefined, { signal: this.signal, ref: false })
            .then(() => this.applyEvent(target, created, event, message, { start, remaining: remaining - 1 }))
            .catch(error => { if (!this.signal?.aborted) console.warn("Mission terminal verification failed", error) })
          void this.trackEvent({ project: this.store.projectToken, sessionID: sid, created, done })
        }
        if (accepted !== true) return
      }
      const decision = this.terminalDecision(doc)
      if (!decision) return
      const { since, turns, phase, attempts } = state
      const retryAt = event === "quota" && attempts < 3 ? this.now() + 60_000 * 4 ** attempts : undefined
      const terminal = { since, turns, phase, attempts, event, retryAt, message: message && trimText(message, MISSION_SUMMARY_MAX) }
      const usage = unconfirmedUsage(this.store.projectToken, doc)
      if (usage) usage.terminal = terminal
      await this.settleEvent(decision, terminal)
    }, "after-control")
  }

  private async settleEvent(doc: MissionDocV3, { event, retryAt, message }: Terminal) {
    if (retryAt !== undefined) {
      const state = doc.autonomy!
      const saved = await this.save(doc, { ...state, phase: "quota", attempts: state.attempts + 1, retryAt }, doc.status, "retry")
      this.schedule(saved)
      return saved
    }
    if (event === "interrupt") return this.suspend(doc, "interrupted")
    if (event === "inactivity") return this.failOrSuspend(doc, "interrupted", INACTIVITY_PASS_SUMMARY)
    return this.failOrSuspend(doc, "error", message?.trim() || (event === "quota" ? QUOTA_PASS_SUMMARY : ERROR_PASS_SUMMARY))
  }

  private settleOutcome(doc: MissionDocV3, outcome: "failed" | "interrupted") {
    return outcome === "failed" ? this.failOrSuspend(doc, "error", ERROR_PASS_SUMMARY) : this.suspend(doc, "interrupted")
  }

  private settleActivity(doc: MissionDocV3, activity: { idleAt?: number; busyAt?: number; outcome?: Session.Info["outcome"] }, handoff?: (doc: MissionDocV3) => void) {
    if (pendingText(doc) !== undefined) return this.idle(doc, false, false, undefined, false, handoff)
    const outcome = this.native.terminalOutcome(doc, activity)
    return outcome ? this.settleOutcome(doc, outcome) : this.idle(doc, false, false, undefined, false, handoff)
  }

  private watch(doc: MissionDocV3, busyAt: number) {
    const { turns, since, retryAt } = doc.autonomy!
    this.watchedTurns.set(doc.id, { turns, since, retryAt })
    this.watchBusy(doc, busyAt)
  }

  private watching(doc: MissionDocV3) {
    const watched = this.watchedTurns.get(doc.id)
    const state = doc.autonomy
    return watched && state && doc.status === "running" && watched.turns === state.turns
      && watched.since === state.since && watched.retryAt === state.retryAt
      && (state.phase === "working" || state.phase === "children" || (state.phase === "quota" && state.retryAt !== undefined))
  }

  async confirmIdle(doc: MissionDocV3, busyAt: number, current: () => boolean) {
    if (!this.watching(doc)) return "done" as const
    const state = doc.autonomy!
    if (await this.repairDelivery(doc)) return "done" as const
    const activity = await this.native.sessionActivity(doc.sessionID!, doc)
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
    if (doc.status !== "running" || !doc.sessionID) return
    if (unconfirmedUsage(this.store.projectToken, doc)) {
      const current = await this.beforeDecision(doc)
      if (!current) { if (this.signal?.aborted) observation?.handoff?.(doc); return }
      doc = current
    }
    const repaired = await this.repairDelivery(doc)
    if (repaired) doc = repaired
    else if (this.signal?.aborted) { observation?.handoff?.(doc); return }
    const state = doc.autonomy!
    const boot = this.now() - process.uptime() * 1000
    if (state.phase === "quota" && state.retryAt) {
      if (doc.pendingInstruction) doc = await this.save(doc, state, doc.status, "retry")
      return this.schedule(doc)
    }
    if (state.backgroundAt !== undefined && state.backgroundAt >= boot) return
    if (state.phase !== "working" && state.phase !== "children") return
    const activity = await this.native.sessionActivity(doc.sessionID!, doc)
    if (this.signal?.aborted) { observation?.handoff?.(doc); return }
    if (activity === "unavailable") return "unavailable"
    if (observation && activity.busyAt !== observation.busyAt) return
    if (this.deferDecision(doc, observation ?? activity)) return
    const start = this.native.openingStart(doc, activity.busyAt)
    const since = state.turns || state.sharedBusyAt !== undefined ? state.since : start
    if (activity.busy && (activity.busyAt ?? Infinity) >= boot) {
      if (activity.busyAt !== undefined && activity.busyAt >= start) {
        if (observation?.hook) return this.idle(doc, false, false, activity.busyAt, false, observation.handoff)
        this.watch(doc, activity.busyAt)
      }
      if (state.phase === "children") return this.checkChildren(doc)
      return
    }
    if (state.phase === "children") return this.settleActivity(doc, activity, observation?.handoff)
    if (pendingText(doc) !== undefined) return this.idle(doc, false, false, undefined, false, observation?.handoff)
    if (since >= boot && ((activity.idleAt ?? 0) <= since || (activity.busyAt ?? start) < start)) return
    await this.settleActivity(doc, activity, observation?.handoff)
  }
}
