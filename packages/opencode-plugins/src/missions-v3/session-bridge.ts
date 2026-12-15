import { setImmediate } from "node:timers/promises"
import type { Plugin } from "@opencode/plugin/effect"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { DateTime, Effect, Predicate } from "effect"
import { coordinatorMarkerID, executionCreateFields } from "./runtime-format"
import { idleReads, markGoalControl } from "./runtime-locks"
import { ownedByProject, type MissionDocV3, type MissionExecutionV3 } from "./schema"
import { type MissionStoreV3 } from "./store"

type RunSafe = <A>(effect: Effect.Effect<A, unknown>, fallback: A, signal?: AbortSignal) => Promise<A>

export class MissionSessionBridge {
  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly runSafe: RunSafe,
    private readonly readGoal: (sessionID: string) => Promise<Goal.State | null | "unavailable">,
    private readonly openingStart: (doc: MissionDocV3, busyAt?: number, created?: number) => number,
    private readonly signal?: AbortSignal,
  ) {}

  async sessionInfo(id: Session.ID, retry: boolean | "signal") {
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

  async switchExecution(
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
      if (!current && idleReads.get(key) === read) idleReads.delete(key)
    }
  }

  async verifiedSession(sessionID: string, owner?: MissionDocV3, expectedDirectory?: string, retryRead = false): Promise<Session.Info | "unavailable"> {
    const info = await this.sessionInfo(Session.ID.make(sessionID), retryRead)
    if (!info || (expectedDirectory !== undefined && info.location?.directory !== expectedDirectory)) return "unavailable"
    return this.verifySessionInfo(info, sessionID, owner)
  }

  async verifySessionInfo(info: Session.Info, sessionID: string, owner?: MissionDocV3): Promise<Session.Info | "unavailable"> {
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

  activity(info: Session.Info) {
    const busyAt = info.time.busy === undefined ? undefined : DateTime.toEpochMillis(info.time.busy)
    const idleAt = info.time.idle === undefined ? undefined : DateTime.toEpochMillis(info.time.idle)
    return { busy: busyAt !== undefined && (idleAt === undefined || busyAt > idleAt), busyAt, idleAt, outcome: info.outcome }
  }

  terminalOutcome(doc: MissionDocV3, activity: { idleAt?: number; busyAt?: number; outcome?: Session.Info["outcome"] }) {
    if (!doc.autonomy) return
    const start = this.openingStart(doc, activity.busyAt)
    // Resume acknowledges any earlier failure or interruption.
    if (activity.idleAt === undefined || activity.idleAt <= Math.max(start, doc.autonomy.since)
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
