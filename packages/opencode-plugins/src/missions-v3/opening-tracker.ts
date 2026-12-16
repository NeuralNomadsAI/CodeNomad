import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { DateTime, Effect } from "effect"
import { activeRun, deliveryOwner, pendingText, sameDeliveryOwner, type DeliveryOwner } from "./autonomy-state"
import {
  adoptOpeningIdle, classifyOpeningAuthority, openingAcknowledgements, preserveInherited, purgeOpeningReads, readOpeningAck, writeOpeningAck,
  type OpeningAck,
} from "./opening-ack"
import { OpeningBrief } from "./opening-brief"
import {
  openingReadKey, openingReads, releaseOpeningRead,
  type OpeningIdle, type OpeningRead,
} from "./runtime-locks"
import { type MissionDocV3 } from "./schema"
import { type MissionSessionBridge } from "./session-bridge"
import { MissionStoreError, openingDispatches, type MissionStoreV3 } from "./store"

export { type OpeningAck } from "./opening-ack"

type RunSafe = <A>(effect: Effect.Effect<A, unknown>, fallback: A, signal?: AbortSignal) => Promise<A>

type OpeningDispatchFact = NonNullable<ReturnType<typeof openingDispatches.get>>
export type OpeningIdleSample = number | false | "unavailable" | { readonly busyAt: number }
export type OpeningIdleOutcome =
  | { readonly kind: "unproved" }
  | { readonly kind: "unavailable" }
  | { readonly kind: "record"; readonly start: number }
  | { readonly kind: "reject" }

/** Monotonic dispatch fence: only a dated proof earlier than `dispatch.at` can claim a pre-dispatch observation. */
export function fencedByOpeningDispatch(
  observed: number,
  dispatch: Pick<OpeningDispatchFact, "at" | "monotonicAt"> | undefined,
  provedCreated: number | undefined,
): boolean {
  return dispatch?.monotonicAt !== undefined && observed < dispatch.monotonicAt
    && !(provedCreated !== undefined && dispatch.at !== undefined && provedCreated < dispatch.at)
}

/** Whether an opening check still needs `session.context` before verifying session activity. */
export function needsOpeningContext(dispatchAt: number | undefined, provedCreated: number | undefined, confirmed = false): boolean {
  return dispatchAt === undefined && provedCreated === undefined && !confirmed
}

/** Decide whether a verified opening idle sample records activity, stays unproved/unavailable, or rejects stale work. */
export function decideOpeningIdleOutcome(input: {
  readonly idleAt: number
  readonly idleObserved: number
  readonly sample: OpeningIdleSample
  readonly beforeDispatch?: Pick<OpeningDispatchFact, "at" | "monotonicAt">
  readonly afterDispatch?: Pick<OpeningDispatchFact, "at" | "monotonicAt">
  readonly provedCreated?: number
  readonly latestBoundary: number
}): OpeningIdleOutcome {
  // The owner lookup may straddle a requeue in the same millisecond.
  // Only a dated original message can claim the earlier observation.
  if (
    fencedByOpeningDispatch(input.idleObserved, input.beforeDispatch, input.provedCreated)
    || fencedByOpeningDispatch(input.idleObserved, input.afterDispatch, input.provedCreated)
  ) {
    return { kind: "unproved" }
  }
  if (input.sample === "unavailable") return { kind: "unavailable" }
  if (input.sample === false) return { kind: "reject" }
  if (typeof input.sample === "object") {
    const start = input.sample.busyAt
    if (start < input.latestBoundary || input.idleAt < start) return { kind: "reject" }
    return { kind: "record", start }
  }
  const start = input.provedCreated !== undefined ? input.latestBoundary : Math.max(input.sample, input.latestBoundary)
  if (input.idleAt < start) return { kind: "reject" }
  return { kind: "record", start }
}

export class MissionOpeningTracker {
  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly runSafe: RunSafe,
    private readonly readGoal: (sessionID: string) => Promise<Goal.State | null | "unavailable">,
    private readonly sessions: MissionSessionBridge,
    private readonly signal?: AbortSignal,
  ) {}

  openingAck(doc: MissionDocV3): OpeningAck | undefined {
    return readOpeningAck(this.store.projectToken, doc)
  }

  rememberOpening(doc: MissionDocV3, at?: number, created?: number, idle?: OpeningIdle, owner?: DeliveryOwner) {
    writeOpeningAck(this.store.projectToken, doc, { at, created, idle, owner })
  }

  openingStart(doc: MissionDocV3, busyAt?: number, created?: number) {
    const state = doc.autonomy
    if (!state) return 0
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

  releaseOpening(doc: MissionDocV3, force = false) {
    const key = `${this.store.projectToken}:${doc.id}`
    const ack = openingAcknowledgements.get(key)
    if (ack && (force || doc.revision >= ack.revision)) {
      if (force || !this.openingAck(doc)) openingAcknowledgements.delete(key)
      else if (doc.status !== "running" || doc.autonomy?.phase === "interrupted") ack.background = undefined
    }
    if (force) {
      purgeOpeningReads(this.store.projectToken, doc.id)
      if (doc.pendingInstruction) openingDispatches.delete(doc.pendingInstruction.messageID)
      for (const item of doc.runs) openingDispatches.delete(item.id)
      return
    }
    const state = doc.autonomy
    // The retry lock ends at suspension. Keep an unresolved completion
    // with its exact receipt so explicit Resume can verify it again.
    const saved = doc.pendingInstruction
    const run = activeRun(doc)
    const keepNewer = (read: OpeningRead) => (read.revision ?? 0) > doc.revision
    if (!ack || doc.revision >= ack.revision) {
      if (doc.status !== "running" && doc.status !== "paused") {
        purgeOpeningReads(this.store.projectToken, doc.id, (_k, read) => keepNewer(read))
      } else if (doc.status === "running") {
        if (saved) {
          const liveKey = openingReadKey(this.store.projectToken, doc.id, saved)
          purgeOpeningReads(this.store.projectToken, doc.id, (readKey, read) => readKey === liveKey || keepNewer(read))
        } else if (state && state.turns > 0) {
          purgeOpeningReads(this.store.projectToken, doc.id, (_k, read) => keepNewer(read))
        } else if (run && doc.sessionID) {
          const passPrefix = `${JSON.stringify([this.store.projectToken, doc.id, doc.sessionID, run.id]).slice(0, -1)},`
          purgeOpeningReads(this.store.projectToken, doc.id, (readKey, read) => readKey.startsWith(passPrefix) || keepNewer(read))
        }
      }
    }
    if (doc.status === "paused" && saved && doc.acknowledgedOpeningID === saved.messageID && state?.backgroundAt !== undefined) {
      const read = openingReads.get(openingReadKey(this.store.projectToken, doc.id, saved))
      const retained = this.openingAck(doc)?.idle
      const idle = read?.idle && (!retained || read.idle.observed >= retained.observed) ? read.idle : retained
      if (idle && !idle.owned && (!ack || doc.revision >= ack.revision)) {
        idle.pausedWait ??= state.backgroundAt
        this.rememberOpening(doc, undefined, read?.proof?.created, idle)
      }
    }
    if (!openingDispatches.size) return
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

  async recognizesOpening(saved: { sessionID: string; messageID: string }, signal = this.signal) {
    const sessionID = Session.ID.make(saved.sessionID)
    const messages = await this.runSafe(this.ctx.session.context({ sessionID }), undefined, signal)
    return messages?.some(message => message.id === saved.messageID)
  }

  // A coordinator can enter a child wait before the opening is acknowledged.
  // This still permits settling the receipt, never dispatching a new prompt.
  sameOpeningTurn(before: MissionDocV3, current: MissionDocV3, pausedWait?: number, owner?: DeliveryOwner) {
    const state = current.autonomy
    const sameOwner = owner ? sameDeliveryOwner(current, owner) : this.sessions.sameCoordinator(before, current)
    return current.status === "running" && (state?.phase === "working" || state?.phase === "children")
      && state.turns === before.autonomy?.turns
      // Resume changes since, but preserves the exact acknowledged wait.
      && (pausedWait === undefined ? state.since === before.autonomy.since
        : state.backgroundAt === pausedWait && !!before.pendingInstruction && current.acknowledgedOpeningID === before.pendingInstruction.messageID)
      && sameOwner && activeRun(current)?.id === activeRun(before)?.id
      && isDeepStrictEqual(current.pendingInstruction, before.pendingInstruction)
  }

  matchesOpeningCompletion(
    before: MissionDocV3, current: MissionDocV3, busyAt?: number,
    options: { owned?: boolean; wait?: number; allowCleared?: boolean; pausedWait?: number; owner?: DeliveryOwner } = { wait: before.autonomy?.backgroundAt },
  ) {
    const state = current.autonomy
    const waitMatches = options.owned
      || state?.backgroundAt === options.wait
      || (options.allowCleared && state?.backgroundAt === undefined)
    const sameOwner = options.owner ? sameDeliveryOwner(current, options.owner) : this.sessions.sameCoordinator(before, current)
    return !!before.pendingInstruction && !current.pendingInstruction && current.status === "running"
      && sameOwner && activeRun(current)?.id === before.pendingInstruction.runID
      && (state?.phase === "working" || state?.phase === "children") && state.turns === before.autonomy?.turns
      && waitMatches
      && busyAt !== undefined && busyAt >= this.openingStart(current)
      // Resume keeps the original execution. Fence only a boundary that
      // actually moved while this hook was checking its session.
      && (state.since === before.autonomy.since || busyAt >= state.since
        || (options.pausedWait !== undefined && (state.backgroundAt === options.pausedWait
          || (options.allowCleared && state.backgroundAt === undefined))))
  }

  async openingMessage(doc: MissionDocV3, saved: NonNullable<MissionDocV3["pendingInstruction"]>, attested?: DeliveryOwner) {
    const key = openingReadKey(this.store.projectToken, doc.id, saved)
    const read: OpeningRead = openingReads.get(key) ?? {}
    // Delivery and its timestamp can be published separately. Every reader
    // keeps the exact receipt while looking for a more precise boundary.
    const ack = this.openingAck(doc)
    if (ack || doc.acknowledgedOpeningID === saved.messageID) read.proof = { created: read.proof?.created ?? ack?.created }
    const pending = read.result
    if (pending) {
      // Resume may join after recognition, while the idle still checks
      // the session. Publish the original boundary before confirmation.
      if (read.restoring && read.proof && doc.autonomy) {
        if (attested) {
          const current = await this.store.get(doc.id).catch(() => "unavailable" as const)
          const authority = classifyOpeningAuthority(doc, current, { owner: attested, sameCoordinator: (a, b) => this.sessions.sameCoordinator(a, b) })
          if (authority === "deleted") { this.releaseOpening(doc, true); return }
          if (authority === "invalid") { this.releaseOpening(current as MissionDocV3); return }
          if (authority === "confirmed") { this.releaseOpening(current as MissionDocV3); return pending }
          if (openingReads.get(key) !== read || !read.proof) return
          this.recognizeOpening(saved.messageID, read.proof.created, ack?.at)
          this.rememberOpening(doc, undefined, read.proof.created, undefined, attested)
        } else {
          this.recognizeOpening(saved.messageID, read.proof.created, ack?.at)
        }
      }
      return pending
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
      if (openingReads.get(key) !== read) return
      // The exact message can disappear before the idle's session check or
      // wait write finishes. Neither operation determines delivery.
      if (doc.autonomy) {
        let alreadyConfirmed = false
        if (!read.restoring || attested) {
          const current = await this.store.get(doc.id).catch(() => "unavailable" as const)
          const authority = classifyOpeningAuthority(doc, current, { owner: attested, sameCoordinator: (a, b) => this.sessions.sameCoordinator(a, b) })
          if (authority === "deleted") {
            this.releaseOpening(doc, true)
            read.proof = undefined
            return
          }
          if (authority === "invalid") {
            this.releaseOpening(current as MissionDocV3)
            read.proof = undefined
            if (!read.confirmed) {
              const staleIdle = read.idle
              const staleUnproved = read.unproved
              read.idle = read.unproved = undefined
              staleIdle?.discard(false)
              staleUnproved?.discard(false)
            }
            return
          }
          if (authority === "confirmed") {
            this.releaseOpening(current as MissionDocV3)
            alreadyConfirmed = true
          }
          if (openingReads.get(key) !== read) return
        }
        read.proof = proof
        if (!alreadyConfirmed) {
          if (read.restoring) {
            this.recognizeOpening(saved.messageID, proof.created, ack?.at)
            if (attested) this.rememberOpening(doc, undefined, proof.created, undefined, attested)
          } else this.rememberOpening(doc, undefined, proof.created, undefined, attested)
        }
      } else {
        read.proof = proof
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
    read.revision = Math.max(read.revision ?? 0, doc.revision)
    read.result = Promise.resolve().then(lookup)
    openingReads.set(key, read)
    try { return await read.result }
    finally {
      read.result = undefined
      const retain = !read.confirmed && read.proof && doc.autonomy
        ? (idle: OpeningIdle) => {
            if (this.openingAck(doc)) this.rememberOpening(doc, undefined, read.proof!.created, idle, attested)
          }
        : undefined
      releaseOpeningRead(key, read, this.signal?.aborted, retain)
    }
  }

  // Reentrant hooks return to the native reader. Verify each replacement
  // against its own execution unless another reader already took it over.
  async recordOpeningIdles(doc: MissionDocV3, read: OpeningRead) {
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
    const messageID = doc.pendingInstruction!.messageID
    const initialDispatch = openingDispatches.get(messageID)
    const initialProof = initialDispatch?.created ?? read.proof?.created ?? this.openingAck(doc)?.created
    if (!read.proof && initialDispatch?.at === undefined && initialProof === undefined && !read.confirmed && read.openingSince === undefined) return
    const boundary = read.confirmed
      ? this.openingStart(read.confirmed)
      : Math.max(this.openingStart(doc, undefined, initialProof), read.openingSince ?? 0)
    const sample = await this.verifiedOpeningStart(doc, boundary, false, false, undefined, read, undefined, initialProof)
    if (this.signal?.aborted || read.idle !== idle) return
    const afterDispatch = openingDispatches.get(messageID)
    const ack = this.openingAck(doc)
    const provedCreated = afterDispatch?.created ?? read.proof?.created ?? ack?.created ?? initialDispatch?.created
    const busyAt = typeof sample === "object" ? sample.busyAt : undefined
    const latestBoundary = read.confirmed
      ? this.openingStart(read.confirmed, busyAt)
      : doc.autonomy?.sharedBusyAt !== undefined || provedCreated !== undefined
        ? this.openingStart(doc, busyAt, provedCreated)
        : Math.max(boundary, this.openingStart(doc, busyAt), read.openingSince ?? 0)
    const outcome = decideOpeningIdleOutcome({
      idleAt: idle.at,
      idleObserved: idle.observed,
      sample,
      beforeDispatch: initialDispatch,
      afterDispatch,
      provedCreated,
      latestBoundary,
    })
    if (outcome.kind === "unproved") {
      if (read.unproved && read.unproved !== idle) read.unproved.discard(false)
      read.unproved = idle
      read.idle = undefined
      return
    }
    if (outcome.kind === "unavailable") {
      idle.start = "unavailable"
      return
    }
    if (outcome.kind === "record") {
      idle.start = outcome.start
      if (read.confirmed) return
      const recorded = await idle.record(idle.pausedWait).catch(() => undefined)
      if (recorded === undefined) return
      read.recorded = recorded
      if (recorded) {
        // backgroundAt dates the write. Keep the actual execution start
        // until a late creation timestamp can validate that wait.
        read.waitSince = idle.owned && busyAt !== undefined ? busyAt : undefined
        const currentAck = this.openingAck(doc)
        if (currentAck) {
          currentAck.waitSince = read.waitSince
          currentAck.background = undefined
        }
        const liveDispatch = openingDispatches.get(messageID)
        const latestProof = liveDispatch?.created ?? read.proof?.created ?? currentAck?.created ?? afterDispatch?.created ?? initialDispatch?.created
        if (liveDispatch && !fencedByOpeningDispatch(idle.observed, liveDispatch, latestProof)) {
          liveDispatch.background = undefined
          liveDispatch.idle = true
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

  recognizeOpening(messageID: string, created?: number, at?: number) {
    const dispatch = openingDispatches.get(messageID) ?? { at }
    dispatch.refused = false
    dispatch.confirmed = true
    dispatch.created = created ?? dispatch.created
    openingDispatches.set(messageID, dispatch)
    return dispatch
  }

  private finishOpeningCheck(key: string, read: OpeningRead, doc?: MissionDocV3, owner?: DeliveryOwner) {
    read.checks = (read.checks ?? 1) - 1
    if (read.checks) return false
    read.drained?.()
    read.drained = undefined
    const retain = !read.confirmed && read.proof && doc?.autonomy
      ? (idle: OpeningIdle) => {
          if (this.openingAck(doc) || (doc.pendingInstruction && openingDispatches.has(doc.pendingInstruction.messageID))) {
            this.rememberOpening(doc, undefined, read.proof!.created, idle, owner)
          }
        }
      : undefined
    return releaseOpeningRead(key, read, this.signal?.aborted, retain)
  }

  async ownsExecution(
    doc: MissionDocV3, created: number, deferred = false, observe?: (busyAt: number) => void, resolvedParent?: string | null,
  ) {
    const saved = doc.pendingInstruction
    if (!saved) return this.acceptsOpeningSignal(doc, created, undefined, deferred, observe, resolvedParent)
    // Both session.get and Goal.get can await an idle hook while the step
    // or terminal event holds the lifecycle lock. Join through both checks.
    const key = openingReadKey(this.store.projectToken, doc.id, saved)
    const read: OpeningRead = openingReads.get(key) ?? {}
    read.revision = Math.max(read.revision ?? 0, doc.revision)
    read.checks = (read.checks ?? 0) + 1
    openingReads.set(key, read)
    try {
      const accepted = await this.acceptsOpeningSignal(doc, created, undefined, deferred, observe, resolvedParent)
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

  private async relayReservedOpeningIdle(
    key: string,
    doc: MissionDocV3,
    saved: NonNullable<MissionDocV3["pendingInstruction"]>,
    read: OpeningRead,
    initialCreated: number | undefined,
    onRelease: () => void,
  ): Promise<"confirm" | false> {
    const dispatch = openingDispatches.get(saved.messageID)
    const ack = this.openingAck(doc)
    const relayed = !!ack || doc.acknowledgedOpeningID === saved.messageID
    const relayedProof = dispatch?.created ?? read.proof?.created ?? ack?.created ?? initialCreated
    if (relayed || relayedProof !== undefined) read.proof = { created: relayedProof }
    if (this.signal?.aborted) return false
    if (ack?.idle) {
      adoptOpeningIdle(read, ack.idle, "gt")
      ack.idle = undefined
    }
    read.recorded = false
    let handedOff = false
    try {
      if (needsOpeningContext(dispatch?.at, read.proof?.created, Boolean(read.confirmed))) await this.openingMessage(doc, saved)
      else await this.recordOpeningIdles(doc, read)
    } finally {
      onRelease()
      handedOff = this.finishOpeningCheck(key, read, doc)
    }
    if (!handedOff && !read.restoring && read.proof) return "confirm" as const
    return false
  }

  private async handleOpeningSignalIdle(params: {
    key: string
    doc: MissionDocV3
    saved: NonNullable<MissionDocV3["pendingInstruction"]>
    idle: OpeningIdle
    reserved: OpeningRead | undefined
    ack: ReturnType<MissionOpeningTracker["openingAck"]>
    dispatch: ReturnType<typeof openingDispatches.get>
    initialCreated: number | undefined
    recognized: boolean
    attested: DeliveryOwner | undefined
  }): Promise<"confirm" | "recorded" | false> {
    const { key, doc, saved, idle, ack, dispatch, initialCreated, recognized, attested } = params
    let activeReserved = params.reserved
    try {
      // A native read can await this hook in another Location. Register
      // even the first idle until its session check and write have settled.
      const read: OpeningRead = activeReserved ?? openingReads.get(key) ?? {}
      let candidate = idle
      if (activeReserved?.idle && activeReserved.idle.observed > candidate.observed) candidate = activeReserved.idle
      if (ack?.idle) {
        if (candidate.observed < ack.idle.observed) {
          if (!activeReserved) return false
          candidate = ack.idle
        }
        ack.idle = undefined
      }
      const idleProof = dispatch?.created ?? read.proof?.created ?? ack?.created ?? initialCreated
      if (recognized || idleProof !== undefined) read.proof = { created: idleProof }
      const otherChecks = (read.checks ?? 0) - (activeReserved === read ? 1 : 0)
      const joining = Boolean(read.result || read.verifying || otherChecks > 0 || (activeReserved !== read && read.idle))
      if (read.unproved && candidate.observed < read.unproved.observed) return false
      read.unproved?.discard(false)
      read.unproved = undefined
      adoptOpeningIdle(read, candidate, "gte")
      if (joining) return false
      read.recorded = false
      if (!activeReserved) {
        read.revision = Math.max(read.revision ?? 0, doc.revision)
        read.checks = 1
        openingReads.set(key, read)
        activeReserved = read
      }
      let unresolved = false, handedOff = false
      try {
        if (needsOpeningContext(dispatch?.at, read.proof?.created, Boolean(read.confirmed))) await this.openingMessage(doc, saved, attested)
        else await this.recordOpeningIdles(doc, read)
      } finally {
        unresolved = Boolean(read.idle)
        const done = activeReserved
        activeReserved = undefined
        handedOff = this.finishOpeningCheck(key, done, doc, attested)
      }
      // Hand an unresolved observation to the receipt's bounded retries.
      // Even a rejected execution can have proved the opening itself.
      if (!handedOff && !read.restoring && read.proof && (candidate !== idle || unresolved || !read.recorded)) return "confirm" as const
      return read.recorded ? "recorded" as const : false
    } finally {
      if (activeReserved) this.finishOpeningCheck(key, activeReserved, doc, attested)
    }
  }

  private async resolveOpeningSignalContext(params: {
    doc: MissionDocV3
    saved: NonNullable<MissionDocV3["pendingInstruction"]>
    dispatch: ReturnType<typeof openingDispatches.get>
    ack: ReturnType<MissionOpeningTracker["openingAck"]>
    initialCreated: number | undefined
    recognized: boolean
    start: number
    attested: DeliveryOwner | undefined
  }): Promise<{ ok: false } | { ok: true; provedCreated: number | undefined; start: number }> {
    const { doc, saved, initialCreated, attested } = params
    let { dispatch, ack, recognized, start } = params
    let provedCreated = dispatch?.created ?? ack?.created ?? initialCreated
    if (needsOpeningContext(dispatch?.at, provedCreated)) {
      const message = await this.openingMessage(doc, saved, attested)
      dispatch = openingDispatches.get(saved.messageID)
      ack = this.openingAck(doc)
      recognized = recognized || !!ack || doc.acknowledgedOpeningID === saved.messageID
      provedCreated = (message && message !== "unavailable" ? message.created : undefined)
        ?? dispatch?.created ?? ack?.created ?? provedCreated
      if (!(message && message !== "unavailable")
        && needsOpeningContext(dispatch?.at, provedCreated, recognized || Boolean(dispatch?.confirmed))) {
        return { ok: false }
      }
      start = this.openingStart(doc, undefined, provedCreated)
    }
    return { ok: true, provedCreated, start }
  }

  /** Synthetic continuations can share the opening's native execution.
   * Check the busy timestamp against dispatch on the opening turn only. */
  async acceptsOpeningSignal(
    doc: MissionDocV3, created?: number, idle?: OpeningIdle, deferred = false, observe?: (busyAt: number) => void, resolvedParent?: string | null,
  ) {
    if (!doc.sessionID || !doc.autonomy || (created !== undefined && doc.autonomy.turns !== 0 && doc.autonomy.sharedBusyAt === undefined)
      || (doc.autonomy.phase !== "working" && doc.autonomy.phase !== "children")) return true
    if (pendingText(doc) !== undefined) return created === undefined
    // A hook can even precede the initial context check. Until dispatch,
    // only a message already in the session can own that execution.
    const saved = doc.pendingInstruction
    const initialDispatch = saved ? openingDispatches.get(saved.messageID) : undefined
    let dispatch = initialDispatch
    let start = this.openingStart(doc)
    let provedCreated: number | undefined
    let attested: DeliveryOwner | undefined
    if (saved) {
      // Execution events and background work belong to the session even
      // while an ancestor blocks the next wake.
      const key = openingReadKey(this.store.projectToken, doc.id, saved)
      let ack = this.openingAck(doc)
      if (idle?.owner) preserveInherited(idle.owner, dispatch?.inherited ?? ack?.inherited)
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
            reserved.revision = Math.max(reserved.revision ?? 0, doc.revision)
            reserved.checks = 1
            openingReads.set(key, reserved)
          }
          const owner = await this.store.assertCoordinator(doc, activate ? "activate" : undefined).catch(error =>
            error instanceof MissionStoreError && error.code === "conflict" ? "invalid" as const : undefined)
          if (owner === "invalid") {
            if (reserved) { const done = reserved; reserved = undefined; this.finishOpeningCheck(key, done) }
            return false
          }
          if (!owner) {
            // Relay any authorized hook that joined our reservation while we waited.
            if (reserved?.idle && !reserved.result && reserved.checks === 1) {
              return await this.relayReservedOpeningIdle(key, doc, saved, reserved, initialDispatch?.created, () => { reserved = undefined })
            }
            return false
          }
          const inheritedParent = doc.nativeParentSessionID === undefined ? resolvedParent : undefined
          const ackOwner = ack ? { ...deliveryOwner(doc), inherited: ack.inherited ?? inheritedParent }
            : idle?.owner ?? (inheritedParent !== undefined ? { ...deliveryOwner(doc), inherited: inheritedParent } : undefined)
          if (this.sameOpeningTurn(doc, owner.current, undefined, ackOwner)) {
            doc = owner.current
            attested = deliveryOwner(owner.current)
            preserveInherited(attested, owner.inherited)
            if (idle?.owner) preserveInherited(idle.owner, owner.inherited)
          }
          dispatch = openingDispatches.get(saved.messageID)
          ack = this.openingAck(doc)
          if (idle?.owner) preserveInherited(idle.owner, dispatch?.inherited ?? ack?.inherited)
          recognized = !!ack || doc.acknowledgedOpeningID === saved.messageID
          start = this.openingStart(doc, undefined, dispatch?.created ?? ack?.created ?? initialDispatch?.created)
        }
        if (idle) {
          const ownedReserved = reserved
          reserved = undefined
          return await this.handleOpeningSignalIdle({
            key, doc, saved, idle, reserved: ownedReserved, ack, dispatch,
            initialCreated: initialDispatch?.created, recognized, attested,
          })
        }
        const resolved = await this.resolveOpeningSignalContext({
          doc, saved, dispatch, ack, initialCreated: initialDispatch?.created, recognized, start, attested,
        })
        if (!resolved.ok) return false
        provedCreated = resolved.provedCreated
        start = resolved.start
      } finally {
        if (reserved) this.finishOpeningCheck(key, reserved, doc, attested)
      }
    }
    if (start === Infinity) return false
    const boundary = await this.verifiedOpeningStart(doc, start, deferred, created === undefined, created, undefined, observe, provedCreated, attested, resolvedParent)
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

  private async verifiedOpeningStart(
    doc: MissionDocV3, start: number, deferred = false, idle = false, created?: number,
    read?: OpeningRead, observe?: (busyAt: number) => void, proved?: number, attested?: DeliveryOwner, resolvedParent?: string | null,
  ) {
    if (!doc.sessionID || start === Infinity) return false
    const verifying = read?.verifying
    const info = await this.sessions.sessionInfo(Session.ID.make(doc.sessionID), deferred ? false : "signal")
    if (this.signal?.aborted || read?.idle !== verifying) return false
    if (!info) return "unavailable" as const
    const verifyParent = doc.nativeParentSessionID === undefined ? (attested?.inherited ?? resolvedParent) : undefined
    const verifyDoc = verifyParent !== undefined ? { ...doc, nativeParentSessionID: verifyParent } : doc
    if (await this.sessions.verifySessionInfo(info, doc.sessionID, verifyDoc) === "unavailable") return false
    if (this.signal?.aborted || read?.idle !== verifying) return false
    const busyAt = info.time.busy === undefined ? undefined : DateTime.toEpochMillis(info.time.busy)
    if (busyAt !== undefined && created !== undefined && busyAt > created) return false
    const saved = doc.pendingInstruction
    const current = saved && openingReads.get(openingReadKey(this.store.projectToken, doc.id, saved))
    // Confirmation can retire the dispatch during either native read. Only
    // the exact message's creation time can prove an earlier delivery.
    const provedAt = current?.proof?.created
      ?? (saved ? openingDispatches.get(saved.messageID)?.created : undefined)
      ?? this.openingAck(doc)?.created
      ?? proved
    const boundary = doc.autonomy?.sharedBusyAt !== undefined || provedAt !== undefined
      ? this.openingStart(doc, busyAt, provedAt)
      : Math.max(start, this.openingStart(doc), current?.openingSince ?? 0)
    const activity = busyAt ?? created
    if (saved && activity !== undefined && activity < boundary) {
      const dispatch = openingDispatches.get(saved.messageID)
      if (read?.idle && dispatch && busyAt !== undefined &&
        !fencedByOpeningDispatch(read.idle.observed, dispatch, provedAt) &&
        (read.idle.owned || doc.autonomy?.backgroundAt !== undefined || dispatch.background)) {
        const owner = await this.store.assertCoordinator(doc).catch(() => undefined)
        if (!owner || this.signal?.aborted || !this.sameOpeningTurn(doc, owner.current, undefined, attested ?? read.idle.owner)) return false
        attested = deliveryOwner(owner.current)
        preserveInherited(attested, owner.inherited)
        if (read.idle.owner) preserveInherited(read.idle.owner, owner.inherited)
        if (read.idle !== verifying) return false
        const target = openingDispatches.get(saved.messageID)
        const targetProof = target?.created ?? current?.proof?.created ?? this.openingAck(doc)?.created ?? provedAt
        if (target && !fencedByOpeningDispatch(read.idle.observed, target, targetProof)) {
          target.background = { busyAt, at: read.idle.owned ? read.idle.at : undefined }
        }
      }
      // Never join our own read.
      if (current?.result || current?.proof || current?.confirmed) return false
      const message = await this.openingMessage(doc, saved, attested)
      if (message === "unavailable") return "unavailable" as const
      const existingAck = this.openingAck(doc)
      if (message && !attested && doc.autonomy && !this.signal?.aborted
        && (!existingAck || (message.created !== undefined && existingAck.created === undefined))) {
        const owner = await this.store.assertCoordinator(doc).catch(() => undefined)
        const idleOwner = read?.idle?.owner && sameDeliveryOwner(doc, read.idle.owner) ? read.idle.owner : undefined
        const expectedOwner = { ...(existingAck ?? idleOwner ?? deliveryOwner(doc)) }
        preserveInherited(
          expectedOwner,
          dispatch?.inherited ?? openingDispatches.get(saved.messageID)?.inherited ?? existingAck?.inherited ?? idleOwner?.inherited ?? resolvedParent,
        )
        if (owner && !this.signal?.aborted && this.sameOpeningTurn(doc, owner.current, undefined, expectedOwner)) {
          const verified = deliveryOwner(owner.current)
          preserveInherited(verified, owner.inherited)
          this.rememberOpening(owner.current, undefined, message.created, undefined, verified)
        }
      }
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
      const { busy, idleAt } = this.sessions.activity(info)
      if (busy || (idleAt ?? 0) > doc.autonomy.since) return { busyAt }
    }
    return busyAt
  }

  /** After dispatch or recognition, retries can only confirm the same message. */
}
