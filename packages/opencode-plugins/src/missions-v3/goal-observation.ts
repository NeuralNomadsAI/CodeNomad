import { randomUUID } from "node:crypto"
import type { Goal } from "@opencode/schema/goal"
import { hubSlot } from "./runtime-hub"
import { activeRun, lastAdmittedRun, stableToken, type MissionDocV3, type MissionRunV3 } from "./schema"

// Queued commands survive a Location reload, but not a daemon restart.
export const queueID = hubSlot("goal.queueID", () => randomUUID())
export const MISSION_GOAL_RESTART_REASON = "The server restarted while the goal was active"

function command(doc: MissionDocV3, run: MissionRunV3) {
  return run.shell || (run.trigger === "schedule"
    && doc.schedules.some(s => s.id === run.scheduleID && s.kind === "shell"))
}

/** Replayed reports can close the coordinator before a deferred signal drains.
 * A command started earlier can append its result on either side of that close. */
export function observedPass(doc: MissionDocV3) {
  const active = activeRun(doc)
  if (active) return active
  const latest = lastAdmittedRun(doc)
  if (!latest || latest.id === doc.reportedRunID || !command(doc, latest)) return latest
  // A concurrent command cannot own a Goal. A command admitted after
  // the coordinator closed still fences that coordinator's observations.
  const coordinator = lastAdmittedRun({ ...doc, runs: doc.runs.filter(run => !command(doc, run)) })
  return coordinator && latest.startedAt <= (coordinator.endedAt ?? coordinator.startedAt) ? coordinator : latest
}

export function observedPassID(doc: MissionDocV3) {
  return observedPass(doc)?.id
}

/** The native pause predates dispatch. Only its exact receipt can identify
 * the command that disappeared when the service lost its queue. */
export function lostRestartResume(mission: MissionDocV3, goal: Goal.State) {
  const saved = mission.goal
  const pending = saved?.restartPending
  const run = activeRun(mission)
  return !!pending && pending.queueID !== queueID && mission.status === "running" && !mission.pendingStopSessionIDs
    && mission.sessionID === pending.sessionID && !!run && !run.shell && run.id === pending.runID
    && goal.status === "paused" && goal.reason === MISSION_GOAL_RESTART_REASON && goal.updatedAt === pending.pausedAt
    && goal.id === saved.goalID && goal.boot === saved.lastResumedBoot
}

export type GoalArming = {
  armingAt?: number
  armingObjective?: string
  armingPreviousID?: string
  armingID?: string
  armingUntil?: number
  observedID?: string
  goalID?: string
  readback?: NonNullable<MissionDocV3["goal"]>["readback"]
}

/** A queued command can start and settle after the command call returns. */
export function matchesArming(goal: Goal.State, pending: GoalArming) {
  if (pending.armingAt === undefined || goal.id === pending.armingPreviousID || goal.updatedAt < pending.armingAt) return false
  if (pending.armingID && pending.armingID !== goal.id) return false
  if (pending.observedID && pending.observedID !== goal.id) return false
  if (pending.goalID) return goal.id === pending.goalID && (goal.status !== "paused" || goal.updatedAt > pending.armingAt)
  return pending.armingObjective === undefined || stableToken(goal.objective) === pending.armingObjective
}

/** Only an identity already pinned during dispatch may outlive its ownership window. */
export function matchesDispatch(goal: Goal.State, pending: GoalArming) {
  if (pending.observedID && pending.observedID !== goal.id) return false
  return matchesArming(goal, pending) && (pending.goalID === goal.id || pending.armingID === goal.id
    || (pending.armingUntil !== undefined && goal.updatedAt <= pending.armingUntil))
}

/** Keep the first observation of a command's candidate, whether it came
 * from dispatch, a later read or an event. Progress cannot extend the window. */
export function goalReadback(doc: MissionDocV3, goal: Goal.State, dispatch?: GoalArming) {
  const saved = doc.goal
  const runID = observedPassID(doc)
  if (!runID || !doc.sessionID) return
  if (!dispatch && saved?.readback && (saved.goalID ?? saved.armingID ?? saved.observedID) === goal.id) {
    return saved.readback
  }
  const proof = dispatch ?? pendingActivation(doc)
  if (!proof?.armingObjective || proof.armingAt === undefined) return
  return {
    sessionID: doc.sessionID, runID, boot: goal.boot, observedAt: goal.updatedAt,
    armingAt: proof.armingAt, armingUntil: proof.armingUntil, armingObjective: proof.armingObjective,
    armingPreviousID: dispatch ? dispatch.armingPreviousID : saved?.armingPreviousID,
  }
}

// A persisted receipt can name a command appended behind the coordinator.
// Revocation also accepts this evidence after the coordinator closes.
function matchesReadbackPass(doc: MissionDocV3, { runID, armingAt }: NonNullable<GoalArming["readback"]>) {
  const index = doc.runs.findIndex(run => run.id === runID)
  const run = doc.runs[index]
  if (!run) return false
  const active = activeRun(doc)
  if (active) return active === run || (!active.shell && active.startedAt <= armingAt
    && doc.runs.indexOf(active) < index && run.trigger === "schedule" && run.status !== "running")
  // A command can finish before another starts within the same coordinator.
  let end = run.endedAt ?? run.startedAt
  for (const prior of doc.runs.slice(0, index)) {
    if (!prior.shell && prior.startedAt <= armingAt) end = Math.max(end, prior.endedAt ?? 0)
  }
  return doc.runs.slice(index + 1).every(next => next.shell
    || (next.trigger === "schedule" && next.id !== doc.reportedRunID && next.startedAt <= end))
}

function matchesObservedCreation(event: Goal.State, proof: NonNullable<GoalArming["readback"]>) {
  return event.status === "active" && event.rounds === 0 && event.boot === proof.boot
    && event.updatedAt <= proof.observedAt && event.updatedAt <= (proof.armingUntil ?? proof.observedAt)
    && matchesArming(event, proof)
}

/** A distinct creation at or before the observation contradicts ownership.
 * The native clock can assign both creations the same millisecond. */
export function contradictedReadback(doc: MissionDocV3, event: Goal.State, observed: GoalArming | undefined = doc.goal) {
  const proof = observed?.readback
  const id = observed?.goalID ?? observed?.armingID ?? observed?.observedID
  if (proof && id && event.id !== id && proof.sessionID === doc.sessionID
    && matchesReadbackPass(doc, proof) && matchesObservedCreation(event, proof)) return id
}

/** Retain the observation, but no proof that could reclaim it on replay. */
export function withoutOwnership(goal: NonNullable<MissionDocV3["goal"]>, goalID: string) {
  return {
    ...goal, goalID, issued: undefined, readback: undefined, creation: undefined, observedID: undefined, openingOnly: undefined,
    armingAt: undefined, armingID: undefined, armingObjective: undefined, armingUntil: undefined, armingPreviousID: undefined,
  }
}

/** A stored opening can identify its dispatch even without a creation window. */
export function currentDispatch(mission: MissionDocV3) {
  const saved = mission.goal
  const run = observedPass(mission)
  if (!run || command(mission, run) || saved?.goalID || !saved?.armingObjective || saved.armingAt === undefined
    || saved.armingAt !== saved.dispatchedAt || saved.armingAt < run.startedAt) return
  return { armingAt: saved.armingAt, armingObjective: saved.armingObjective }
}

/** Only a bounded command from this pass can still acquire a native ID. */
export function unconfirmedDispatch(mission: MissionDocV3) {
  if (mission.goal?.armingID || mission.goal?.armingUntil !== undefined) return currentDispatch(mission)
}

// The first observation and a later pause can name different history tails.
// Both must resolve to one coordinator through completed commands only.
function storedCreation(doc: MissionDocV3, goal: NonNullable<MissionDocV3["goal"]>) {
  const { runs } = doc
  const { creation, readback } = goal
  if (!creation || creation.sessionID !== doc.sessionID) return
  if (readback && (readback.sessionID !== creation.sessionID || readback.armingAt !== creation.armingAt
    || readback.armingUntil !== creation.armingUntil || readback.armingObjective !== creation.armingObjective)) return

  const active = activeRun(doc)
  const coordinator = observedPass(doc)
  if (!coordinator || coordinator.shell || coordinator.startedAt > creation.armingAt) return
  if (!active && coordinator.id !== doc.reportedRunID && command(doc, coordinator)) return
  if (new Set(runs.map(run => run.id)).size !== runs.length) return
  const first = runs.indexOf(coordinator)
  const belongs = (id: string) => {
    if (id === coordinator.id) return true
    const index = runs.findIndex(run => run.id === id)
    return !!active && !!readback && index > first && runs.slice(first + 1, index + 1).every(run =>
      command(doc, run) && run.id !== doc.reportedRunID && (run.status === "completed" || run.status === "failed")
      && run.endedAt !== undefined && run.endedAt >= Math.max(run.startedAt, active.startedAt) && run.endedAt <= goal.updatedAt)
  }
  if (belongs(creation.runID) && (!readback || belongs(readback.runID))) return creation
}

/** Creation authority belongs to the original pass, independently of later
 * status updates or a resume command with its own execution boundary. */
export function pendingActivation(doc: MissionDocV3) {
  const saved = doc.goal
  const runID = observedPassID(doc)
  if (!saved || !runID || !doc.sessionID) return
  if (saved.goalID) return storedCreation(doc, saved)
  const dispatch = unconfirmedDispatch(doc)
  if (!dispatch || saved.armingID || saved.armingUntil === undefined || saved.armingUntil < dispatch.armingAt) return
  return { ...dispatch, sessionID: doc.sessionID, runID, armingUntil: saved.armingUntil }
}

export function confirmsCreation(doc: MissionDocV3, event: Goal.State) {
  const saved = doc.goal
  const creation = pendingActivation(doc)
  const run = observedPass(doc)
  if (!creation || !saved || !run || event.status !== "active" || event.updatedAt > (run.endedAt ?? Infinity)) return false
  // Only a creation can establish ownership, regardless of which run
  // the first observation named. A resume does not renew that evidence.
  if (event.rounds !== 0 || (saved.readback && !matchesObservedCreation(event, saved.readback))) return false
  return saved.goalID ? saved.goalID === event.id && matchesDispatch(event, creation) : matchesDispatch(event, saved)
}

/** Dispatch and native activation are distinct. Neither completion nor
 * clearing moves this boundary forward, and delayed events cannot lower it. */
export function executionStart(mission: MissionDocV3) {
  return Math.max(observedPass(mission)?.startedAt ?? 0,
    mission.goal?.dispatchedAt ?? 0, mission.goal?.activatedAt ?? 0)
}

/** Carry only the previous Goal identity as an exclusion marker into the next
 * pass; ownership, arming windows, and child-wait receipts belong to the settled pass. */
export function resetGoalForNextPass(goal: NonNullable<MissionDocV3["goal"]>, ts: number) {
  const armingPreviousID = goal.goalID ?? goal.armingID ?? goal.observedID ?? goal.armingPreviousID
  return {
    ...(armingPreviousID !== undefined ? { armingPreviousID } : {}),
    restartResumes: 0,
    updatedAt: ts,
  }
}

/** True for a legacy V2 running Mission without run history. */
function legacyRunningGoal(mission: MissionDocV3) {
  return mission.status === "running" && mission.runs.length === 0
}

/** True for an active coordinator pass that has neither bound nor dispatched a Goal. */
function unarmedPass(mission: MissionDocV3) {
  const run = activeRun(mission)
  return !mission.autonomy && !!run && !run.shell
    && !mission.goal?.goalID && mission.goal?.armingAt === undefined
}

/** Between pass admission and dispatch, no Goal is bound to this pass.
 * A pause seen here cannot wake the new pass or prove its opening ended. */
export function inheritedPause(mission: MissionDocV3, goal: Goal.State | null) {
  return goal?.status === "paused" && !mission.goal?.goalID && mission.goal?.armingAt === undefined
    && (!!mission.goal?.armingPreviousID || unarmedPass(mission))
}

/** True when an active Goal on the session does not belong to this pass. */
export function foreignActiveGoal(mission: MissionDocV3, live: Goal.State, adoptActive = false) {
  const saved = mission.goal
  if (saved?.goalID) return saved.goalID !== live.id
  if (saved?.armingAt !== undefined) return !matchesArming(live, saved)
  if (saved?.armingPreviousID === live.id) return true
  if (legacyRunningGoal(mission)) return false
  return !adoptActive
}

export function beforeArming(mission: MissionDocV3, goal: Goal.State | null, purpose?: "settlement") {
  const saved = mission.goal
  // Idle after the opening can settle a pass even when the Goal command failed.
  if (purpose !== "settlement" && !saved?.goalID && saved?.armingAt === undefined) {
    if (saved?.armingPreviousID && (!goal || goal.id === saved.armingPreviousID || goal.status === "paused")) return true
    if (!mission.autonomy && !legacyRunningGoal(mission) && (!unarmedPass(mission) || !goal || goal.status !== "active")) return true
  }
  if (!goal) return false
  if (saved?.goalID && goal.id !== saved.goalID) {
    return purpose !== "settlement" || goal.updatedAt < executionStart(mission)
  }
  if (saved?.armingAt !== undefined) {
    // A terminal sample after a new command can end an idle pass without
    // proving who created the goal. Resume and native control still bind IDs.
    if (purpose === "settlement" && goal.status !== "active" && currentDispatch(mission)) {
      return goal.id === saved.armingPreviousID || goal.updatedAt < executionStart(mission)
    }
    return !matchesArming(goal, saved) && !lostRestartResume(mission, goal)
  }
  // A paused snapshot from a previous boot still drives restart recovery.
  return goal.status === "active" && goal.updatedAt < executionStart(mission)
}

export type GoalRecoveryDecision = "skip" | "settle-or-skip" | "settle-or-arm" | "arm"

/** Pure decision for a running native-Goal pass when `readGoal` returns `null` or `complete`.
 * A scheduled pass whose own Goal already completed never re-arms even while awaiting `time.idle`. */
export function decideGoalRecovery(input: {
  readonly armedInThisProcess: boolean
  readonly released: boolean
  readonly unseenBlockedRestart: boolean
  readonly scheduled: boolean
  readonly boundGoalID?: string
  readonly live: Goal.State | null
}): GoalRecoveryDecision {
  if (input.armedInThisProcess && !(input.released && input.unseenBlockedRestart)) return "skip"
  if (!input.released && input.scheduled) {
    return input.live?.status === "complete" && input.boundGoalID !== undefined && input.boundGoalID === input.live.id
      ? "settle-or-skip"
      : "settle-or-arm"
  }
  return "arm"
}
