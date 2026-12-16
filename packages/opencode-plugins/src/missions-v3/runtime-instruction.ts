import { setImmediate } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import type { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { Effect, Scheduler } from "effect"
import { activeRun, canSettleOpening, deliveryOwner, sameDeliveryOwner, type DeliveryOwner } from "./autonomy-state"
import { classifyInstructionPass, decideInstructionDelivery } from "./delivery-decision"
import { issuedGoal, matchesOpening } from "./goal-bridge"
import {
  adoptOpeningIdle, classifyOpeningOwner, clearInvalidatedOpeningAck, clearLiveBackground,
  confirmOpeningInstruction, preserveInherited, retainLiveOpeningProof, validAckBackground,
} from "./opening-ack"
import { OpeningBrief } from "./opening-brief"
import type { MissionOpeningTracker } from "./opening-tracker"
import {
  deferForTree, nextObservation, pendingPrompts, openingReadKey, openingReads, withMissionLifecycleLock,
  type OpeningIdle, type OpeningRead, type TreeReplay,
} from "./runtime-locks"
import type { MissionDocV3 } from "./schema"
import type { MissionSessionBridge } from "./session-bridge"
import { MissionAncestorConflict, MissionStoreError, openingDispatches, type MissionStoreV3 } from "./store"

type SavedInstruction = NonNullable<MissionDocV3["pendingInstruction"]>
type OpeningAck = ReturnType<MissionOpeningTracker["openingAck"]>
type AdmissionOutcome = "ready" | "changed" | "unavailable" | "blocked" | "manual-goal" | "refused" | "ended" | "interrupted" | "completed" | "failed" | "stopped"

export type PromptMissionOutcome = "queued" | "cancelled" | "deferred" | "revoked" | "refused" | "unavailable" | "manual-goal"

export type RestoreInstructionResult =
  | { delivered: MissionDocV3; confirmed?: true; unavailable?: undefined; readFailed?: undefined; blocked?: undefined; refused?: undefined; unconfirmed?: undefined }
  | { unavailable: MissionDocV3; readFailed?: true; delivered?: undefined; confirmed?: undefined; blocked?: undefined; refused?: undefined; unconfirmed?: undefined }
  | { blocked: MissionDocV3; delivered?: undefined; confirmed?: undefined; unavailable?: undefined; readFailed?: undefined; refused?: undefined; unconfirmed?: undefined }
  | { refused: MissionDocV3; delivered?: undefined; confirmed?: undefined; unavailable?: undefined; readFailed?: undefined; blocked?: undefined; unconfirmed?: undefined }
  | { unconfirmed: MissionDocV3; delivered?: undefined; confirmed?: undefined; unavailable?: undefined; readFailed?: undefined; blocked?: undefined; refused?: undefined }
  | undefined

export interface MissionInstructionHost {
  readonly ctx: Plugin.Context
  readonly store: MissionStoreV3
  readonly openings: MissionOpeningTracker
  readonly sessions: MissionSessionBridge
  readonly now: () => number
  readonly signal?: AbortSignal
  runSafe<A>(effect: Effect.Effect<A, unknown>, fallback: A, signal?: AbortSignal): Promise<A>
  readGoal(sessionID: string): Promise<Goal.State | null | "unavailable">
  verifiedSession(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string, retryRead?: boolean): Promise<Session.Info | "unavailable">
  interrupted(doc: MissionDocV3, since?: number): boolean
  openingStart(doc: MissionDocV3, busyAt?: number, created?: number): number
  purgeOpening(doc: MissionDocV3): void
  autonomousBrief(doc: MissionDocV3, text: string, emit: (doc: MissionDocV3) => void): OpeningBrief
  sameCoordinator(a: MissionDocV3, b: MissionDocV3): boolean
  sameOpeningTurn(before: MissionDocV3, current: MissionDocV3, pausedWait?: number, owner?: DeliveryOwner): boolean
  autonomousAdmission(doc: MissionDocV3, options?: { owner?: DeliveryOwner }): Promise<AdmissionOutcome>
  clearOpeningReservation(runID: string | undefined): void
  promptMission(
    mission: MissionDocV3, text: string, retry: (replay: TreeReplay) => Promise<unknown>, replay?: TreeReplay, brief?: OpeningBrief,
    owner?: DeliveryOwner, onInvalidate?: () => void,
  ): Promise<PromptMissionOutcome>
}

export class MissionInstructionDriver {
  constructor(private readonly host: MissionInstructionHost) {}

  private confirmInstruction(
    doc: MissionDocV3,
    saved: SavedInstruction,
    emit: (doc: MissionDocV3) => void,
    hold: boolean,
    dispatchAt?: number,
    created?: number,
    waitSince?: number,
    owner?: DeliveryOwner,
  ) {
    return confirmOpeningInstruction({
      store: this.host.store, doc, saved, emit, hold, dispatchAt, created, waitSince, owner,
      aborted: this.host.signal?.aborted,
      sameCoordinator: (a, b) => this.host.sameCoordinator(a, b),
      sameOpeningTurn: (a, b) => this.host.sameOpeningTurn(a, b, undefined, owner),
      openingStart: (d, b, c) => this.host.openingStart(d, b, c),
      interrupted: d => this.host.interrupted(d),
      purgeOpening: d => this.host.purgeOpening(d),
    })
  }

  private async loadInstructionDoc(
    observed: MissionDocV3,
    saved: SavedInstruction,
    observedOwner: DeliveryOwner,
    readFailure: "retry" | "rollback",
  ): Promise<
    | { kind: "active"; doc: MissionDocV3 }
    | { kind: "done"; result?: { unavailable: MissionDocV3; readFailed: true } | { delivered: MissionDocV3; confirmed: true } }
  > {
    // A release may be the only wake. Retry its reads within the shared
    // budget; an explicit Resume can roll back before dispatch instead.
    const initial = await this.host.store.get(observed.id, true).catch(error => {
      if (!openingDispatches.has(saved.messageID) && (readFailure === "rollback" || !observed.autonomy || error instanceof MissionStoreError)) throw error
      return "unavailable" as const
    })
    if (initial === "unavailable") return { kind: "done", result: { unavailable: observed, readFailed: true } }
    const initialState = classifyInstructionPass(initial, saved, observedOwner)
    if (initialState === "missing") { this.host.purgeOpening(observed); return { kind: "done" } }
    if (initialState === "already-confirmed") return { kind: "done", result: { delivered: initial!, confirmed: true as const } }
    if (initialState !== "active") return { kind: "done" }
    return { kind: "active", doc: initial! }
  }

  private async drainPendingOpeningRead(
    doc: MissionDocV3,
    saved: SavedInstruction,
    observedOwner: DeliveryOwner,
    read: OpeningRead | undefined,
    pendingIdle: () => boolean | undefined,
  ): Promise<
    | { kind: "active"; doc: MissionDocV3 }
    | { kind: "done"; result?: { unavailable: MissionDocV3 } | { delivered: MissionDocV3; confirmed: true } }
  > {
    // The message lock has a single reader. An in-flight idle is neither
    // an unavailable sample nor a reason to spend a confirmation retry.
    let waited = false
    while (read?.checks && read.proof && pendingIdle()) {
      waited = true
      await new Promise<void>(resolve => { read.drained = resolve })
    }
    if (!waited) return { kind: "active", doc }
    const fresh = await this.host.store.get(doc.id, true).catch(() => "unavailable" as const)
    if (fresh === "unavailable") return { kind: "done", result: { unavailable: doc } }
    const freshState = classifyInstructionPass(fresh, saved, observedOwner)
    if (freshState === "missing") { this.host.purgeOpening(doc); return { kind: "done" } }
    if (freshState === "already-confirmed") return { kind: "done", result: { delivered: fresh!, confirmed: true as const } }
    if (freshState !== "active") return { kind: "done" }
    return { kind: "active", doc: fresh! }
  }

  private async attestPendingOpeningRead(params: {
    doc: MissionDocV3
    read: OpeningRead
    ack: OpeningAck
    owner: DeliveryOwner
    proof: { created?: number }
    recognize: (created?: number, at?: number) => unknown
    pendingIdle: () => boolean | undefined
    onDoc: (next: MissionDocV3) => void
  }): Promise<{ ok: true } | { ok: false; invalidated: boolean }> {
    const { doc, read, ack, owner, proof, recognize, pendingIdle, onDoc } = params
    // The final retry can pause the pass. Make the receipt durable on
    // that path even when every check of the idle fails.
    if (ack) recognize(ack.created, ack.at)
    const checked = await this.host.store.assertCoordinator(doc).catch(error =>
      error instanceof MissionStoreError && error.code === "conflict" ? "invalid" as const : undefined)
    if (checked === "invalid") return { ok: false, invalidated: true }
    if (!checked) return { ok: false, invalidated: false }
    if (!this.host.sameOpeningTurn(doc, checked.current, undefined, owner)) {
      const state = classifyOpeningOwner(doc, checked.current, owner)
      if (state === "paused") clearLiveBackground(this.host.store.projectToken, doc)
      return { ok: false, invalidated: state === "invalid" }
    }
    const nextDoc = checked.current
    onDoc(nextDoc)
    preserveInherited(owner, checked.inherited)
    if (proof.created !== undefined) {
      await this.host.openings.recordOpeningIdles(nextDoc, read)
      if (pendingIdle()) return { ok: false, invalidated: false }
    }
    return { ok: true }
  }

  private async dispatchPendingInstruction(params: {
    doc: MissionDocV3
    saved: SavedInstruction
    mode: "recover" | "release" | "confirm"
    driver: "autonomy" | "goal"
    replay: TreeReplay | undefined
    emit: (doc: MissionDocV3) => void
    retry: (next: TreeReplay) => Promise<void>
    owner: DeliveryOwner
    inspect: () => Promise<{ created?: number } | undefined | "unavailable">
    onInvalidate: () => void
  }): Promise<
    | { kind: "continue"; message?: { created?: number } }
    | { kind: "deleted" }
    | { kind: "return"; value?: { unavailable: MissionDocV3 } | { blocked: MissionDocV3 } | { refused: MissionDocV3 } | { unconfirmed: MissionDocV3 } }
  > {
    const { doc, saved, mode, driver, replay, emit, retry, owner, inspect, onInvalidate } = params
    const brief = driver === "autonomy"
      ? this.host.autonomousBrief(doc, saved.text, emit)
      : new OpeningBrief(SessionMessage.ID.make(saved.messageID))
    const delivery = await this.host.promptMission(doc, saved.text, retry, replay, brief, owner, onInvalidate)
    if (delivery === "unavailable") return { kind: "return", value: { unavailable: doc } }
    if (delivery === "manual-goal") return { kind: "return", value: { blocked: doc } }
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
      const retained = await this.host.store.update(doc.id, undefined, cur => {
        if (!cur.autonomy || !this.host.sameOpeningTurn(doc, cur, undefined, owner)) return cur
        return { ...cur, autonomy: { ...cur.autonomy, openingSince } }
      }, "retry").catch(error =>
        error instanceof MissionStoreError && error.code === "not-found" ? "not-found" as const : undefined)
      if (retained === "not-found") return { kind: "deleted" }
      // The shared dispatch still owns the boundary. Keep it through
      // confirmation instead of authorizing a second send on a failed write.
      if (!retained) return { kind: "return", value: { unconfirmed: doc } }
      emit(retained)
      // Unloading cancels the caller's wait, not necessarily the queued
      // message. A surviving Location must still allow publication.
      if (delivery === "cancelled" && this.host.signal?.aborted) return { kind: "return", value: { unconfirmed: doc } }
    }
    if (delivery === "refused" && doc.autonomy) {
      if (this.host.interrupted(doc)) return { kind: "return" }
      if (!dispatch) return { kind: "return", value: { refused: doc } } // Profile refused before dispatch.
      // A lost reply can precede publication. Retry the read, never the send.
      let verified = await inspect()
      if (!verified || verified === "unavailable") {
        await setImmediate()
        verified = await inspect()
      }
      if (verified === "unavailable" || !verified) return { kind: "return", value: { unconfirmed: doc } }
      return { kind: "continue", message: verified }
    }
    if (delivery !== "queued") return { kind: "return" }
    return { kind: "continue" }
  }

  private async confirmDeliveredInstruction(params: {
    doc: MissionDocV3
    saved: SavedInstruction
    emit: (doc: MissionDocV3) => void
    hold: boolean
    dispatchAt: number | undefined
    created: number | undefined
    read: OpeningRead | undefined
    ack: OpeningAck
    owner: DeliveryOwner
    pendingIdle: () => boolean | undefined
    onDoc: (next: MissionDocV3) => void
  }): Promise<{ kind: "confirmed"; doc: MissionDocV3 } | { kind: "unavailable" } | { kind: "held" } | { kind: "invalidated" }> {
    const { saved, emit, hold, dispatchAt, created, read, ack, owner, pendingIdle, onDoc } = params
    let { doc } = params
    // Work can predate the receipt itself or have survived a reload.
    // Recover its native boundary when no in-process reader observed it.
    let waitSince = read?.waitSince ?? this.host.openings.openingAck(doc)?.waitSince ?? ack?.waitSince
    const resolveWaitSince = async (target: MissionDocV3) => {
      waitSince = read?.waitSince ?? this.host.openings.openingAck(target)?.waitSince ?? ack?.waitSince
      if (waitSince !== undefined || target.autonomy?.backgroundAt === undefined) return true
      const info = await this.host.verifiedSession(saved.sessionID, target, undefined, true)
      if (info === "unavailable" || pendingIdle() || read?.result) return false
      waitSince = read?.waitSince ?? Math.min(target.autonomy.backgroundAt, this.host.sessions.activity(info).busyAt ?? Infinity)
      return true
    }
    if (created !== undefined && !await resolveWaitSince(doc)) return { kind: "unavailable" }
    let delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince, owner)
    if (delivered && typeof delivered === "object" && "verify" in delivered) {
      doc = delivered.verify
      onDoc(doc)
      if (!await resolveWaitSince(doc)) return { kind: "unavailable" }
      delivered = await this.confirmInstruction(doc, saved, emit, hold, dispatchAt, created, waitSince, owner)
      if (delivered && typeof delivered === "object" && "verify" in delivered) return { kind: "unavailable" }
    }
    if (delivered === "unavailable") return { kind: "unavailable" }
    if (delivered === "held") return { kind: "held" }
    if (!delivered) return { kind: "invalidated" }
    return { kind: "confirmed", doc: delivered }
  }

  /** After dispatch or recognition, retries can only confirm the same message. */
  async restoreInstruction(
    observed: MissionDocV3, replay: TreeReplay | undefined,
    emit: (doc: MissionDocV3) => void, retry: (next: TreeReplay) => Promise<void>, mode: "recover" | "release" | "confirm",
    readFailure: "retry" | "rollback",
  ): Promise<RestoreInstructionResult> {
    const { id } = observed
    const saved = observed.pendingInstruction
    if (!saved) return
    const observedOwner = deliveryOwner(observed)
    preserveInherited(observedOwner, this.host.openings.openingAck(observed)?.inherited)
    const loaded = await this.loadInstructionDoc(observed, saved, observedOwner, readFailure)
    if (loaded.kind === "done") return loaded.result
    let doc: MissionDocV3 = loaded.doc
    const read = openingReads.get(openingReadKey(this.host.store.projectToken, id, saved))
    // A verified finish can replay against the same persisted wait after
    // confirmation. A new wait or a joined hook still needs recording first.
    const pendingIdle = () => read?.idle && (read.idle.pausedWait !== undefined || read.verifying !== read.idle || read.idle.owned || doc.autonomy?.backgroundAt === undefined)
    const drained = await this.drainPendingOpeningRead(doc, saved, observedOwner, read, pendingIdle)
    if (drained.kind === "done") return drained.result
    doc = drained.doc
    if (read) read.revision = Math.max(read.revision ?? 0, doc.revision)
    const ack = this.host.openings.openingAck(doc)
    const owner = deliveryOwner(doc)
    preserveInherited(owner, ack?.inherited)
    const ackBackground = doc.autonomy ? validAckBackground(doc, ack, (d, b, c) => this.host.openingStart(d, b, c), this.host.interrupted(doc)) : undefined
    if (ack?.background && !ackBackground) ack.background = undefined
    const pending = openingDispatches.get(saved.messageID)
    // Keep sampling a joined context while its activity is unresolved.
    // openingMessage retains read.proof even if publication disappears.
    const proof = pending?.confirmed && !read?.proof ? pending : ack
      ?? (doc.acknowledgedOpeningID === saved.messageID ? { created: pending?.created } : undefined)
    let poppedIdle: OpeningIdle | undefined
    if (read && ack?.idle) {
      if (adoptOpeningIdle(read, ack.idle, "gt")) poppedIdle = ack.idle
      ack.idle = undefined
    }
    const recognize = (created?: number, at?: number) => {
      const recognized = this.host.openings.recognizeOpening(saved.messageID, created, at)
      if (ackBackground && !recognized.background && !recognized.idle && !this.host.interrupted(doc)) {
        recognized.background = { ...ackBackground }
      }
      return recognized
    }
    let attested = false, confirmed = false, invalidated = false, deleted = false
    const inspect = async () => {
      const message = await this.host.openings.openingMessage(doc, saved, attested ? owner : undefined)
      return message && pendingIdle() ? "unavailable" as const : message
    }
    try {
      if (read && proof) read.proof = { created: read.proof?.created ?? proof.created }
      if (doc.autonomy && proof && read?.idle) {
        const result = await this.attestPendingOpeningRead({
          doc, read, ack, owner, proof, recognize, pendingIdle, onDoc: next => { doc = next },
        })
        if (!result.ok) {
          if (result.invalidated) invalidated = true
          return { unavailable: doc }
        }
        attested = true
      }
      const sampled = proof?.created !== undefined ? { created: proof.created } : await inspect()
      const decision = decideInstructionDelivery({
        doc, mode, message: sampled, pending, readIdleObserved: read?.idle?.observed, aborted: this.host.signal?.aborted,
      })
      if (decision.action === "unavailable") return { unavailable: doc }
      if (decision.action === "invalidate") { invalidated = true; return }
      if (decision.action === "block") return { blocked: doc }
      if (decision.action === "refused") return { refused: doc }
      let message = decision.action === "confirm" ? decision.message : undefined
      if (decision.action === "dispatch") {
        const dispatched = await this.dispatchPendingInstruction({
          doc, saved, mode, driver: decision.driver, replay, emit, retry, owner, inspect,
          onInvalidate: () => { invalidated = true },
        })
        if (dispatched.kind === "deleted") {
          invalidated = true
          deleted = true
          return
        }
        if (dispatched.kind === "return") return dispatched.value
        message = dispatched.message
      }
      let hold = false
      if (message && doc.autonomy) {
        // Recognition proves delivery, not current ownership. Never change
        // profiles or send again while checking a known message.
        recognize(message.created, ack?.at)
        const check = await this.host.autonomousAdmission({ ...doc, profiles: undefined }, { owner })
        if (check === "changed") { invalidated = true; return replay ? { blocked: doc } : undefined }
        if (check === "unavailable" || (check === "blocked" && this.host.signal?.aborted)) return { unavailable: doc }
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
      if (hold && doc.acknowledgedOpeningID === saved.messageID
        && (created === undefined || created === doc.autonomy?.openingSince)) return
      const settled = await this.confirmDeliveredInstruction({
        doc, saved, emit, hold, dispatchAt, created, read, ack, owner, pendingIdle, onDoc: next => { doc = next },
      })
      if (settled.kind === "unavailable") return { unavailable: doc }
      if (settled.kind === "held") return
      if (settled.kind === "invalidated") { invalidated = true; return }
      // Capture the committed confirmation so any in-flight or replacement
      // idle still attached to this read replays against it.
      confirmed = true
      if (read) {
        read.confirmed = settled.doc
        const info = openingDispatches.get(saved.messageID)
        read.openingSince = info?.created ?? info?.at ?? read.openingSince
      }
      return { delivered: settled.doc }
    } finally {
      if (deleted) this.host.purgeOpening(doc)
      else if (invalidated && !confirmed && doc.autonomy) {
        await clearInvalidatedOpeningAck({
          projectToken: this.host.store.projectToken, doc, owner, store: this.host.store,
          purgeOpening: d => this.host.purgeOpening(d), releaseOpening: d => this.host.openings.releaseOpening(d),
        })
      }
      if (confirmed || invalidated || !doc.autonomy) { if (read) read.retainIdle = undefined }
      else await retainLiveOpeningProof({
        projectToken: this.host.store.projectToken, doc, saved, read, initialAck: ack, poppedIdle, owner,
        interrupted: this.host.interrupted(doc), openingStart: (d, b, c) => this.host.openingStart(d, b, c),
        store: this.host.store, purgeOpening: d => this.host.purgeOpening(d), releaseOpening: d => this.host.openings.releaseOpening(d),
      })
    }
  }

  private async readPromptAdmission(
    mission: MissionDocV3,
    replay: TreeReplay | undefined,
    brief: OpeningBrief | undefined,
    retry: (replay: TreeReplay) => Promise<unknown>,
    onDeferred: (deferred: boolean) => void,
  ) {
    return withMissionLifecycleLock(this.host.store.projectToken, mission.id, async () => {
      // Retry the admission read, never the opening itself.
      const doc = brief
        ? await this.host.store.get(mission.id, true).catch(() => "unavailable" as const)
        : await this.host.store.get(mission.id, !!replay)
      if (doc === "unavailable") return doc
      if (doc?.status === "running" && (doc.parentID || brief?.messageID)) {
        return this.host.store.assertCoordinator(doc, brief ? "activate" : "notify", brief).catch(error => {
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
      onDeferred(deferForTree(this.host.store.projectToken, mission.id, retry))
      return undefined
    } })
  }

  private async verifyScheduledGoalPrompt(
    current: MissionDocV3,
    saved: SavedInstruction | undefined,
    sessionID: Session.ID,
    restoring: boolean,
    suspendedCalendar: boolean,
    signal: AbortSignal,
  ): Promise<"ready" | "cancelled" | "unavailable" | "refused" | "manual-goal"> {
    if (suspendedCalendar && (current.goal?.childWait || current.pendingStopSessionIDs
      || !activeRun(current))) return "cancelled"
    // The coordinator inventory can race a replacement. Verify the goal
    // last, while the opening still watches its ancestry.
    if (restoring && !isDeepStrictEqual(current.pendingInstruction, saved)) return "cancelled"
    const goalID = restoring ? saved!.goalID : current.goal?.goalID
    const checkGoal = async () => {
      const live = await this.host.readGoal(sessionID)
      if (signal.aborted) return "blocked" as const
      if (live === "unavailable") return live
      if (live?.status !== "active" || (goalID ? live.id !== goalID : !issuedGoal(current, live) && !matchesOpening(current, live))) return "blocked" as const
      return "ready" as const
    }
    const profile = restoring && current.profiles?.coordinator
    if (profile) {
      const info = await this.host.verifiedSession(sessionID, current)
      if (info === "unavailable") return info
      const denied = await this.host.sessions.switchExecution(info, profile, checkGoal)
      if (denied) return denied === "blocked" ? "cancelled" : denied
    }
    const verified = await checkGoal()
    return verified === "blocked" ? "cancelled" : verified
  }

  private async sendPromptWithVerification(
    current: MissionDocV3,
    saved: SavedInstruction | undefined,
    sessionID: Session.ID,
    text: string,
    suspendedCalendar: boolean,
    brief: OpeningBrief | undefined,
    signal: AbortSignal,
  ): Promise<"queued" | "refused" | "revoked" | "cancelled"> {
    const prompt = this.host.ctx.session.prompt({
      sessionID, text, delivery: "queue", ...(suspendedCalendar ? { resume: false } : {}),
      ...(brief?.messageID ? { id: brief.messageID } : {}),
    }).pipe(Effect.as(true))
    const sent = await this.host.runSafe(brief ? Effect.provideService(prompt, Scheduler.Scheduler, brief.scheduler) : prompt, false, signal)
    if (sent) return "queued"
    // A fresh autonomous opening has no stored receipt. Publication can
    // trail a lost reply; retry only the lookup, never the prompt.
    if (!signal.aborted && current.autonomy && !saved && brief?.messageID) {
      const opening = { sessionID, messageID: brief.messageID }
      let accepted = await this.host.openings.recognizesOpening(opening, signal)
      if (!accepted && !signal.aborted) {
        await setImmediate()
        accepted = await this.host.openings.recognizesOpening(opening, signal)
      }
      if (accepted && !signal.aborted) return "queued"
    }
    if (!signal.aborted) return "refused"
    return signal.reason === "pause" ? "revoked" : "cancelled"
  }

  /** A native control read can await the launch itself. Recheck the pass
   * during replay, when the reservation's actual outcome is visible. */
  async promptMission(
    mission: MissionDocV3, text: string, retry: (replay: TreeReplay) => Promise<unknown>, replay?: TreeReplay, brief?: OpeningBrief,
    owner?: DeliveryOwner, onInvalidate?: () => void,
  ): Promise<PromptMissionOutcome> {
    const freshRunID = brief && mission.autonomy && !mission.pendingInstruction ? activeRun(mission)?.id : undefined
    if (!mission.sessionID || mission.status !== "running") {
      this.host.clearOpeningReservation(freshRunID)
      onInvalidate?.()
      return "cancelled"
    }
    const key = `${this.host.store.projectToken}:${mission.id}`
    const pending = pendingPrompts.get(key) ?? new Set<AbortController>()
    pendingPrompts.set(key, pending)
    const controller = brief ?? new AbortController()
    pending.add(controller)
    const release = brief ? this.host.store.watchOpening(mission.id, controller) : undefined
    const revoke = () => controller.abort("pause")
    if (brief && mission.autonomy) {
      if (this.host.signal?.aborted) revoke()
      else this.host.signal?.addEventListener("abort", revoke, { once: true })
    }
    let deferred = false
    let handoff = false
    try {
      if (controller.signal.aborted) return "revoked"
      const admission = await this.readPromptAdmission(mission, replay, brief, retry, d => { deferred = d })
      if (mission.autonomy && brief && this.host.interrupted(mission)) revoke()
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
        else if (state === "paused") clearLiveBackground(this.host.store.projectToken, mission)
      }
      if (mission.autonomy && brief?.signal.reason === "pause") return "revoked"
      if (admission === "refused" || admission === "unavailable") {
        handoff = !this.host.signal?.aborted
        return admission
      }
      const { current, suspendedCalendar } = admission
      if (current?.status !== "running" || current.sessionID !== mission.sessionID
        || activeRun(current)?.id !== activeRun(mission)?.id || (!brief && current.goal?.childWait)) return "cancelled"
      const signal = this.host.signal ? AbortSignal.any([controller.signal, this.host.signal]) : controller.signal
      const sessionID = Session.ID.make(mission.sessionID)
      const saved = mission.pendingInstruction
      const restoring = Boolean(saved && brief?.messageID === saved.messageID)
      if (brief && current.autonomy) {
        if (!canSettleOpening(current) || !isDeepStrictEqual(current.pendingInstruction, saved)) {
          onInvalidate?.()
          return "cancelled"
        }
        const check = await this.host.autonomousAdmission(current, { owner })
        if (check === "changed") onInvalidate?.()
        // The event FIFO may be waiting behind another session's usage.
        // Revoke while the opening still owns its message and controller.
        if (this.host.interrupted(current)) revoke()
        if (signal.aborted) return signal.reason === "pause" ? "revoked" : "cancelled"
        if (check === "manual-goal" || check === "unavailable" || check === "refused") {
          handoff = !this.host.signal?.aborted
          return check
        }
        if (check !== "ready") return "cancelled"
      } else if (restoring || suspendedCalendar) {
        const verified = await this.verifyScheduledGoalPrompt(current, saved, sessionID, restoring, suspendedCalendar, signal)
        if (verified !== "ready") return verified
      }
      // Profile and Goal verification may outlive an earlier execution.
      // Only activity starting at dispatch belongs to this opening.
      if (brief && current.autonomy) {
        // A peer may have proved delivery inside the last Goal read.
        // Keep its execution boundary, including an undated receipt.
        if (restoring) {
          const read = openingReads.get(openingReadKey(this.host.store.projectToken, current.id, saved!))
          if (read?.idle || read?.result) return "unavailable"
          if (read?.proof) return "queued"
        }
        const dispatchKey = restoring ? saved!.messageID : activeRun(current)?.id
        const inherited = owner?.inherited ?? ("inherited" in admission ? admission.inherited : undefined)
        if (dispatchKey) openingDispatches.set(dispatchKey, { at: this.host.now(), monotonicAt: nextObservation(), inherited })
      }
      return await this.sendPromptWithVerification(current, saved, sessionID, text, suspendedCalendar, brief, signal)
    } finally {
      if (!deferred && !handoff) this.host.clearOpeningReservation(freshRunID)
      this.host.signal?.removeEventListener("abort", revoke)
      release?.()
      pending.delete(controller)
      if (!pending.size) pendingPrompts.delete(key)
    }
  }
}
