import { setImmediate } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { DateTime, Effect } from "effect"
import { canArmMissionGoal, hasSettledWork } from "./delivery-decision"
import {
  beforeArming, confirmsCreation, currentDispatch, foreignActiveGoal, goalReadback, lostRestartResume, matchesArming, matchesDispatch,
  MISSION_GOAL_RESTART_REASON, observedPass, observedPassID, pendingActivation, queueID, unconfirmedDispatch, withoutOwnership, type GoalArming,
} from "./goal-observation"
import { buildGoalObjective, MISSION_MAX_RESTART_RESUMES } from "./runtime-format"
import {
  childWakeCheck, commandActivation, confirmGoalActivation, markGoalControl, readbackRevoked, replayPendingReports,
  withGoalControl, type TreeReplay,
} from "./runtime-locks"
import { activeRun, stableToken, type MissionDocV3, type MissionExecutionV3 } from "./schema"
import { MissionStoreError, type MissionStoreV3 } from "./store"

type RunSafe = <A>(effect: Effect.Effect<A, unknown>, fallback: A, signal?: AbortSignal) => Promise<A>
type ApplyExecution = (
  sessionID: string,
  execution: MissionExecutionV3 | undefined,
  retryRead?: boolean,
) => Promise<void | "unavailable">

const createGoalRpc = (ctx: Plugin.Context) => ctx.rpc(Goal.Definition)

export function isRestartResumable(mission: MissionDocV3, goal: Goal.State | null): boolean {
  if (mission.autonomy || mission.status !== "running" || hasSettledWork(mission)
    || goal?.status !== "paused" || goal.reason !== MISSION_GOAL_RESTART_REASON) return false
  return !beforeArming(mission, goal)
    && (mission.goal?.restartResumes ?? 0) < MISSION_MAX_RESTART_RESUMES
    && (mission.goal?.lastResumedBoot !== goal.boot || lostRestartResume(mission, goal))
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

export class MissionGoalBridge {
  private readonly goalRpc: ReturnType<typeof createGoalRpc>

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly now: () => number,
    private readonly runSafe: RunSafe,
    private readonly applyExecution: ApplyExecution,
    private readonly signal?: AbortSignal,
  ) {
    this.goalRpc = createGoalRpc(ctx)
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

  async observeActivation(mission: MissionDocV3, live: Goal.State, adoptActive = false): Promise<ArmGoalResult> {
    if (mission.autonomy || foreignActiveGoal(mission, live, adoptActive)) return { mission, armed: false, changed: false }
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

  /** Record a foreign active Goal's timestamp to invalidate prior idle evidence without binding it. */
  async noteForeignActivation(mission: MissionDocV3, live: Goal.State): Promise<MissionDocV3 | undefined> {
    const run = activeRun(mission)
    if (mission.autonomy || mission.status !== "running" || !run || run.shell
      || !mission.goal?.goalID || live.id === mission.goal.goalID
      || (mission.goal.activatedAt ?? 0) >= live.updatedAt) return undefined
    const updated = await this.store.withReadRetry().update(mission.id, undefined, cur => {
      const curRun = activeRun(cur)
      if (cur.autonomy || cur.status !== "running" || !curRun || curRun.shell
        || cur.sessionID !== mission.sessionID || observedPassID(cur) !== observedPassID(mission)
        || !cur.goal || cur.goal.goalID !== mission.goal?.goalID
        || (cur.goal.activatedAt ?? 0) >= live.updatedAt) return cur
      return { ...cur, goal: { ...cur.goal, activatedAt: live.updatedAt } }
    })
    return updated.revision !== mission.revision ? updated : undefined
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

  async armGoal(
    mission: MissionDocV3,
    prefetchedLive?: Goal.State | null | "unavailable",
    recovery?: { boot?: string },
    adoptActive = false,
  ): Promise<ArmGoalResult> {
    if (this.signal?.aborted || !canArmMissionGoal(mission)) return { mission, armed: false, changed: false }
    const sessionID = mission.sessionID!
    const { result, mission: settled } = await withGoalControl(this.store, mission, async () => {
      let live = prefetchedLive !== undefined ? prefetchedLive : await this.readGoal(sessionID)
      if (live === "unavailable" && prefetchedLive === undefined && observedPass(mission)?.trigger === "schedule" && !this.signal?.aborted) {
        live = await this.readGoal(sessionID)
      }
      if (live === "unavailable" || this.signal?.aborted) return { mission, armed: false, changed: false }
      if (live?.status === "active") {
        if (foreignActiveGoal(mission, live, adoptActive)) {
          if (mission.goal?.openingOnly && mission.goal.issued) {
            const updated = await this.store.update(mission.id, undefined, cur => {
              if (!cur.goal?.openingOnly || !cur.goal.issued || cur.goal.goalID !== mission.goal?.goalID) return cur
              const { issued: _issued, openingOnly: _openingOnly, ...rest } = cur.goal
              return { ...cur, goal: rest }
            })
            return { mission: updated, armed: false, changed: updated.revision !== mission.revision }
          }
          return { mission, armed: false, changed: false }
        }
        return { ...await this.observeActivation(mission, live, adoptActive), observedGoalID: live.id }
      }
      if (live?.status === "paused" && !(!recovery && mission.goal?.goalID === live.id) && beforeArming(mission, live)) {
        return { mission, armed: false, changed: false }
      }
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
      if (!samePass || !canArmMissionGoal(latest)) return { mission: latest, armed: false, changed: true, verification: "changed" }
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
    // Pausing or stopping must not control or bind an excluded or unrelated Goal.
    const shell = Boolean(activeRun(mission)?.shell)
    const noCoordinatorPass = mission.status === "idle" || mission.status === "draft" || hasSettledWork(mission)
    if (action === "pause" && (noCoordinatorPass || (live?.status === "active"
      ? foreignActiveGoal(mission, live)
      : !(mission.goal?.goalID && live?.id === mission.goal.goalID) && beforeArming(mission, live)))) return mission.goal
    if (action === "stop" && live && !this.canClear(mission, live)
      && (shell || (live.status === "active" ? foreignActiveGoal(mission, live) : beforeArming(mission, live)))) return mission.goal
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
    const snapshot = goalSnapshot(mission, observed?.id !== live?.id ? null : observed, this.now())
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
      if (observedPassID(cur) !== observedPassID(mission) || !isDeepStrictEqual(this.pendingGoalClear(cur), pendingGoalClear)) return cur
      return { ...cur, pendingGoalClear }
    }, "retry").catch(() => latest)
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
      const foreign = observed && (
        (observed.status === "active" ? foreignActiveGoal(cur, observed) : beforeArming(cur, observed))
        || ("goalID" in pending && observed.id !== pending.goalID)
      )
      return {
        ...cur, pendingGoalClear: undefined,
        goal: unbound ? cur.goal : goalSnapshot(cur, foreign ? null : observed, this.now()),
      }
    }, "retry")
  }
}
