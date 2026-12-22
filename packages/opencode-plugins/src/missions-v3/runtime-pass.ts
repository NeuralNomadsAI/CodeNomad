import { isDeepStrictEqual } from "node:util"
import type { Goal } from "@opencode/schema/goal"
import type { Session } from "@opencode/schema/session"
import { SessionMessage } from "@opencode/schema/session-message"
import { activeRun, failAutonomousPass, isScheduledPass, withPendingUsage } from "./autonomy"
import { matchesChildWait, pendingChildRepair, wakeForChildren } from "./child-wait"
import type { EventEvaluatorDeps } from "./events"
import { beforeArming, executionStart, inheritedPause } from "./goal-observation"
import { OpeningBrief } from "./opening-brief"
import {
  MISSION_GOAL_ARMING_GRACE_MS, MISSION_GOAL_RESTART_REASON, goalSnapshot, isRestartResumable, issuedGoal,
  lastPassOutcome, type ArmGoalResult, type DueCaller, type MissionNativeBridge,
} from "./runtime-helpers"
import {
  deferForTree, replayPendingReports, withMissionLifecycleLock, type TreeReplay,
} from "./runtime-locks"
import {
  MISSION_MAX_REPORTS, MISSION_SUMMARY_MAX, trimText, type MissionDocV3, type MissionReportV3,
} from "./schema"
import { MissionStoreError, withReportTiming, type MissionStoreV3 } from "./store"

export interface ScheduleTickContext {
  readonly directory: string
  readonly store: MissionStoreV3
  readonly native: MissionNativeBridge
  readonly now: () => number
  readonly signal?: AbortSignal
  readonly emit: (doc: MissionDocV3, before?: MissionDocV3) => void
  readonly terminalDecision: (doc: MissionDocV3) => MissionDocV3 | undefined
  readonly recheckInstruction: (doc: MissionDocV3) => void
  readonly onGoalArmed?: (missionID: string) => void
  readonly confirmIdle?: (mission: MissionDocV3, goal: Goal.State | null, busyAt: number, startedAt: number) => void
  readonly syncParentNode: (child: MissionDocV3, ts: number, summary?: string) => Promise<void>
  /** Readies the coordinator before a launch (an earlier sub-Mission gets its root conversation). */
  readonly prepareLaunch: (mission: MissionDocV3, origin?: string, pending?: DueCaller) => Promise<{ mission: MissionDocV3; directory?: string }>
  readonly eventDeps?: EventEvaluatorDeps
  readonly runShell: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
}

export type PassContext = Pick<ScheduleTickContext, "store" | "native" | "emit" | "syncParentNode" | "confirmIdle" | "signal" | "terminalDecision">

export function launchBudgetSpent(mission: MissionDocV3, ts: number, admitted = 0): boolean {
  if (mission.launchEndsAt !== undefined && ts >= mission.launchEndsAt) return true
  if (mission.launchLimit === undefined) return false
  const count = mission.launches ?? mission.runs.filter(run => run.status !== "skipped").length
  return count + admitted >= mission.launchLimit
}

export function nextPassPlan(mission: MissionDocV3): Pick<MissionDocV3, "nodes" | "reports"> {
  const { nodes, reports } = mission
  const previous = mission.runs.at(-1)
  if (previous?.status === "running" || !nodes.length || (!previous && !mission.uncountedPassTasks?.length)) return { nodes, reports }
  const uncounted = previous ? undefined : new Set(mission.uncountedPassTasks)

  // Keep the entire dependency chain of open work and linked children.
  const byKey = new Map(nodes.map(node => [node.key, node]))
  const keep = new Set<string>()
  for (const node of nodes) {
    if (node.kind === "mission" || (uncounted && !uncounted.has(node.id))
      || (node.status !== "completed" && node.status !== "failed" && node.status !== "cancelled")) {
      keep.add(node.key)
    }
  }
  for (const key of keep) {
    for (const dependency of byKey.get(key)?.blockedBy ?? []) keep.add(dependency)
  }
  // Readers join by key alone. Preserve retired results under their immutable task identities.
  const latest = new Map<string, MissionReportV3>()
  const archived = reports.map(report => {
    const key = report.nodeKey
    const retired = key && !keep.has(key) ? byKey.get(key) : undefined
    if (!retired) return report
    const timed = withReportTiming(report, retired)
    if (!timed.late) latest.set(retired.key, timed)
    return { ...timed, nodeKey: `${retired.id}:${retired.key}` }
  })
  const direct: MissionReportV3[] = []
  for (const node of nodes) {
    if (node.kind !== "task" || keep.has(node.key) || !node.summary) continue
    // Match the reader's node_result: a status-only edit keeps the outcome of the written summary.
    const status = node.summaryStatus ?? node.status
    const outcome = status === "running" ? "progress" : status === "blocked" || status === "failed" ? status : "completed"
    const last = latest.get(node.key)
    if (last && (last.createdAt > node.updatedAt ||
      (last.summary === node.summary && (!node.summaryStatus || last.outcome === outcome)))) continue
    direct.push({
      id: `rep-${node.id}`, nodeKey: `${node.id}:${node.key}`, sessionID: node.sessionID ?? mission.sessionID ?? "unknown",
      summary: node.summary, outcome, createdAt: node.updatedAt, evidence: [], next: [],
    })
  }
  // Place direct results before the final Mission report even when both were written in the same millisecond.
  const history = direct.length ? [...direct, ...archived].sort((a, b) => a.createdAt - b.createdAt) : archived
  return { nodes: nodes.filter(node => keep.has(node.key)), reports: history.slice(-MISSION_MAX_REPORTS) }
}

export function isShellPass(mission: MissionDocV3): boolean {
  const run = mission.runs.at(-1)
  return run?.status === "running" && run.shell === true
}

const LAUNCH_NOT_DELIVERED = "The launch could not be delivered to the coordinator conversation"

export interface IdlePassEnd { readonly status: "completed" | "failed"; readonly summary?: string }

/**
 * How a scheduled pass ends once its coordinator is idle: a cleared or completed goal completes it; a goal
 * OpenCode paused (a refused prompt, no progress) fails it with that reason. An active goal, or one paused by a
 * restart that the runtime still resumes, keeps it running.
 */
function idlePassEnd(mission: MissionDocV3, goal: Goal.State | null): IdlePassEnd | undefined {
  if (goal === null || goal.status === "complete") return { status: "completed" }
  if (goal.status === "paused" && !matchesChildWait(mission, goal) && !isRestartResumable(mission, goal)) {
    return { status: "failed", ...(goal.reason ? { summary: trimText(goal.reason, MISSION_SUMMARY_MAX) } : {}) }
  }
  return undefined
}

export { isScheduledPass }

/**
 * Ends the scheduled Mission's running pass; the caller holds its lifecycle lock. The Mission returns to idle,
 * or takes the pass outcome once no schedule remains enabled.
 */
export async function closeIdlePass(
  ctx: PassContext, mission: MissionDocV3, end: IdlePassEnd, ts: number,
  failedScheduleID?: string, expectedGoal?: string | Goal.State | null, pause?: { goal: Goal.State; interrupted: boolean },
): Promise<MissionDocV3> {
  if (mission.autonomy && !isShellPass(mission) && end.status === "failed") {
    const closed = await failAutonomousPass(ctx.store, ctx.native, mission, ts, "error", end.summary, failedScheduleID)
    ctx.emit(closed, mission)
    await ctx.syncParentNode({ ...closed, status: end.status }, ts, end.summary)
    return closed
  }
  const settled = await ctx.store.update(mission.id, undefined, raw => {
    const cur = withPendingUsage(ctx.store.projectToken, raw), run = activeRun(cur)
    if (cur.status !== "running" || cur.sessionID !== mission.sessionID || run?.id !== activeRun(mission)?.id
      || (mission.autonomy && mission.pendingInstruction && (ctx.native.interrupted(mission)
        || !isDeepStrictEqual(cur.pendingInstruction, mission.pendingInstruction)))) {
      throw new MissionStoreError("conflict", "Mission pass changed")
    }
    // An interruption retires pending creation evidence. Only a goal
    // already owned at settlement can still be released on retry.
    const snapshot = pause && !beforeArming(cur, pause.goal)
      ? goalSnapshot(cur, pause.goal, ts, pause.interrupted ? "cleanup" : undefined) : undefined
    const observed = snapshot?.creation ? { ...snapshot, creation: { ...snapshot.creation, release: true } } : snapshot
    return {
      ...cur, status: cur.schedules.some(s => s.enabled) ? "idle" : end.status,
      ...(cur.autonomy && !isShellPass(cur) ? { autonomy: {
        ...cur.autonomy, phase: "finished", since: ts,
        waiting: undefined, retryAt: undefined, backgroundAt: undefined, pendingPrompt: undefined,
      } } : {}),
      ...(cur.goal?.childWait ? { goal: { ...cur.goal, childWait: undefined } } : {}),
      ...(observed && !observed.issued ? { goal: observed } : {}),
      schedules: cur.schedules.map(s => s.id === failedScheduleID ? { ...s, lastOutcome: "failed" } : s),
      runs: cur.runs.map(r => r === run ? { ...r, ...end, endedAt: ts } : r),
    }
  }, "retry")
  ctx.native.cancelPrompts(mission.id)
  const retryClear = pause && issuedGoal(settled, pause.goal, "cleanup")
  const cleared = isShellPass(mission) ? settled : await ctx.native.clearGoal(settled, expectedGoal, retryClear)
  const closed = await ctx.native.reconcileAutomations(cleared)
  ctx.emit(closed, mission)
  await ctx.syncParentNode({ ...closed, status: end.status }, ts, end.summary)
  return closed
}

/**
 * The idle hook runs before the session publishes its end time. A busy
 * observation needs confirmation after hook return. A restart that will not be resumed needs no
 * idle check: nothing runs, and the previous boot's busy time never got its idle time.
 * The caller holds the Mission's lifecycle lock and passes the Mission as just read under it.
 */
export async function settleIdlePassLocked(
  ctx: PassContext, mission: MissionDocV3, ts: number,
  observation?: {
    goal: Goal.State | null; idle: boolean; current?: () => boolean
    activatedAt?: number; recordClear?: () => Promise<void>
    confirmedIdleAt?: number; outcome?: Session.Info["outcome"]
  },
): Promise<MissionDocV3 | undefined> {
  if (mission.autonomy || mission.status !== "running" || !mission.sessionID || !isScheduledPass(mission)) return undefined
  // A resumed pass keeps its run ID and start time. Older idle evidence
  // must not settle the execution dispatched by the latest goal command.
  const startedAt = Math.max(executionStart(mission), observation?.activatedAt ?? 0)
  let goal = observation ? observation.goal : await ctx.native.readGoal(mission.sessionID)
  // A one-shot may have no further event. Retry only the unavailable read.
  if (goal === "unavailable") goal = await ctx.native.readGoal(mission.sessionID)
  const armingAt = mission.goal?.armingAt
  if (goal === null && armingAt !== undefined && !mission.goal?.observedID && observation?.activatedAt === undefined
    && ts - armingAt < MISSION_GOAL_ARMING_GRACE_MS) return undefined
  if (goal === "unavailable" || beforeArming(mission, goal, "settlement")) return undefined
  if (mission.goal?.childWait && goal && goal.id !== mission.goal.goalID) return undefined
  if (pendingChildRepair(mission, goal)) {
    if (observation?.idle) {
      const repaired = await wakeForChildren(ctx, mission, () => ts)
      if (repaired.mission.revision !== mission.revision) ctx.emit(repaired.mission)
    }
    return undefined
  }
  if (goal?.status === "active") {
    // A queued goal may first become visible on an idle hook, without a change event.
    if (observation?.idle && (armingAt !== undefined || mission.goal?.goalID === goal.id)) {
      const observed = await ctx.native.observeActivation(mission, goal)
      if (observed.changed) ctx.emit(observed.mission)
    }
    return undefined
  }
  if (matchesChildWait(mission, goal) || isRestartResumable(mission, goal)) return undefined
  let idle = observation?.confirmedIdleAt === undefined || observation.confirmedIdleAt > startedAt
  let outcome = observation?.outcome
  let pendingBusy: number | undefined
  const restarted = goal?.status === "paused" && goal.reason === MISSION_GOAL_RESTART_REASON && !beforeArming(mission, goal)
  if (observation?.confirmedIdleAt === undefined && !restarted) {
    const activity = await ctx.native.idleActivity(mission.id, mission.sessionID, goal, observation?.current)
    if (!activity) return undefined
    if (activity.retried) {
      const latest = await ctx.store.get(mission.id, true)
      if (latest?.status !== "running" || latest.sessionID !== mission.sessionID
        || activeRun(latest)?.id !== activeRun(mission)?.id || latest.goal?.goalID !== mission.goal?.goalID
        || executionStart(latest) !== executionStart(mission)) return undefined
    }
    goal = activity.goal
    if (activity.idleAt !== undefined) outcome = activity.outcome
    const notified = activity.notified || !!observation?.idle
    const foreignRestart = goal?.status === "paused" && goal.reason === MISSION_GOAL_RESTART_REASON && !inheritedPause(mission, goal)
    // Failed executions skip experimental.idle. Their paused goal can
    // arrive before the terminal event and its session timestamps.
    if (activity.busy && (notified || goal?.status === "paused")) pendingBusy = activity.busyAt
    idle = !activity.busy && (activity.idleAt === undefined ? (notified || foreignRestart) : activity.idleAt > startedAt)
  }
  // session.get may deliver the only idle hook. Keep the goal identity for
  // its replay until the observation is still current after that native read.
  if (observation?.current && !observation.current()) return undefined
  if (observation?.recordClear) await observation.recordClear()
  if (observation?.current && !observation.current()) return undefined
  if (pendingBusy !== undefined) ctx.confirmIdle?.(mission, goal, pendingBusy, startedAt)
  const end = idle && idlePassEnd(mission, goal)
  if (!end) return undefined
  // A report can arrive during either native read. A final report owns the
  // outcome; a progress notice can start another execution, so sample again.
  const pending = replayPendingReports(ctx.store, mission)
  if (pending) {
    const { latest, samePass } = await pending
    if (!samePass) return latest
    const live = await ctx.native.readGoal(mission.sessionID)
    if (live === "unavailable" || live?.id !== goal?.id) return undefined
    return settleIdlePassLocked(ctx, latest, ts, { goal: live, idle: !!observation?.idle })
  }
  const failed = outcome === "failed" || outcome === "interrupted"
  const pause = goal?.status === "paused" ? { goal, interrupted: outcome === "interrupted" } : undefined
  return closeIdlePass(ctx, mission, failed ? { ...end, status: "failed" } : end, ts, undefined, goal?.id ?? null, pause)
}

/** A pause can revoke the native send and then fail. Replay only the
 * settlement against the still-running pass, never the uncertain send. */
export function settleUndeliveredLaunch(
  ctx: PassContext, mission: MissionDocV3, now: () => number, replay?: TreeReplay, reason?: Goal.State | "blocked",
  opening?: MissionDocV3["pendingInstruction"],
): Promise<boolean> {
  const { projectToken } = ctx.store
  const runID = mission.autonomy && !mission.pendingInstruction ? activeRun(mission)?.id : undefined
  let deferred = false
  return withMissionLifecycleLock(projectToken, mission.id, async () => {
    // Keep the original refusal decision if both point reads fail. The
    // exact-key fallback can settle this receipt, never authorize a send.
    let store = ctx.store
    const current = await store.get(mission.id, !!replay || !!mission.pendingInstruction).catch(error => {
      if (!mission.pendingInstruction) throw error
      store = store.forFailedDelivery(mission.id)
      return store.get(mission.id)
    })
    const run = current && activeRun(current)
    if (current?.status !== "running" || current.sessionID !== mission.sessionID
      || !run || run.id !== activeRun(mission)?.id) return false
    if ((mission.pendingInstruction || opening) && (!ctx.native.sameOpeningTurn(mission, current)
      || (reason !== "blocked" && current.autonomy?.phase !== "working")
      || ctx.signal?.aborted || ctx.native.interrupted(current))) return false
    if (reason === "blocked") {
      // The session may belong to a live independent Goal. Keep the original
      // opening for Resume without touching the execution or its profile.
      if ((!mission.pendingInstruction && !opening) || !current.autonomy) return false
      const paused = await store.update(current.id, current.revision, raw => {
        if (ctx.native.interrupted(raw)) throw new MissionStoreError("conflict", "Mission interrupted")
        const cur = withPendingUsage(projectToken, raw)
        if (!cur.autonomy) return cur
        return { ...cur, status: "paused", pendingInstruction: opening ?? cur.pendingInstruction,
          autonomy: { ...cur.autonomy, phase: cur.autonomy.phase === "budget" ? "budget" : "blocked" } }
      }, "retry")
      const synced = await ctx.native.syncAutomations(paused)
      ctx.emit(synced)
      await ctx.syncParentNode(synced, now())
      return true
    }
    const decision = ctx.terminalDecision(current)
    if (!decision) return false
    const schedule = current.schedules.find(s => s.id === run.scheduleID && s.lastRunID === run.id)
    await closeIdlePass({ ...ctx, store }, decision, { status: "failed", summary: LAUNCH_NOT_DELIVERED }, now(), schedule?.id, reason ?? null)
    return true
  }, { replay, duringControl: async () => {
    deferred = deferForTree(projectToken, mission.id, next => settleUndeliveredLaunch(ctx, mission, now, next, reason, opening))
    return false
  } }).finally(() => {
    if (!deferred) ctx.native.clearOpeningReservation(runID)
  })
}

export async function deliverLaunch(
  ctx: PassContext & Pick<ScheduleTickContext, "recheckInstruction">,
  launch: Pick<ArmGoalResult, "mission" | "armed" | "observedGoalID" | "cleanupGoal" | "profileUnavailable">,
  text: string, now: () => number,
) {
  const { mission, observedGoalID, cleanupGoal } = launch
  // An applied goal can resume a pass even when the command lost its reply.
  // A new launch still needs the opening if synthetic delivery is uncertain.
  const deliveryConfirmed = launch.armed && !cleanupGoal
  // An adopted goal can carry this opening without having been issued by us.
  const restorable = !!mission.autonomy || deliveryConfirmed || (observedGoalID !== undefined && mission.goal?.goalID === observedGoalID)
  const fail = (replay?: TreeReplay, settlement = ctx) => settleUndeliveredLaunch(settlement, mission, now, replay, cleanupGoal)
  const runID = mission.autonomy && !mission.pendingInstruction ? activeRun(mission)?.id : undefined
  // The Goal is already queued but admission failed before dispatch.
  // Preserve the original text and identity for the same pass.
  const retainOpening = async (messageID = SessionMessage.ID.create()) => {
    const runID = activeRun(mission)!.id
    const saved = await ctx.store.update(mission.id, undefined, cur => {
      if (cur.pendingInstruction || cur.sessionID !== mission.sessionID || activeRun(cur)?.id !== runID
        || cur.pendingStopSessionIDs) return cur
      return { ...cur, pendingInstruction: {
        sessionID: mission.sessionID!, runID, goalID: mission.goal?.goalID, messageID, text,
      } }
    }, "retry")
    ctx.emit(saved)
    if (saved.status === "running" && saved.pendingInstruction?.runID === runID) ctx.recheckInstruction(saved)
    return "pending" as const
  }
  const send = async (replay?: TreeReplay): Promise<"queued" | "failed" | "pending"> => {
    const brief = mission.autonomy ? ctx.native.autonomousBrief(mission, text, ctx.emit)
      : restorable ? OpeningBrief.restorable(ctx.store, mission, text, ctx.emit) : new OpeningBrief()
    let handedOff = false
    // A held opening may be the only launch. Still settle a refusal after
    // the caller returns to unblock the native pause.
    const sending = ctx.native.promptMission(mission, text, send, replay, brief).then(async delivery => {
      if (delivery === "deferred") { handedOff = true; return "pending" as const }
      if (mission.autonomy && ctx.signal?.aborted) return "pending" as const
      if (delivery === "queued") return delivery
      // A fresh scheduled opening has no instruction to preserve for Resume.
      if (delivery === "manual-goal" && activeRun(mission)?.trigger === "schedule") {
        handedOff = true
        return await fail(replay) ? "failed" as const : "pending" as const
      }
      if (delivery === "manual-goal" && brief.messageID) {
        handedOff = true
        await settleUndeliveredLaunch(ctx, mission, now, replay, "blocked", {
          sessionID: mission.sessionID!, runID: activeRun(mission)!.id, messageID: brief.messageID, text,
        })
        return "pending" as const
      }
      if (delivery === "unavailable") {
        if (deliveryConfirmed) return retainOpening(brief.messageID)
        handedOff = true
        // No command carries this opening. Fence settlement with a fresh
        // sample; a failed point read cannot authorize another dispatch.
        return await fail(replay, { ...ctx, ...ctx.native.failedDelivery(mission.id) }) ? "failed" as const : "pending" as const
      }
      if ((!deliveryConfirmed && delivery === "refused") || (!restorable && delivery === "revoked")) {
        handedOff = true
        return await fail(replay) ? "failed" as const : "pending" as const
      }
      return "pending" as const
    }).finally(() => {
      if (!handedOff) ctx.native.clearOpeningReservation(runID)
    })
    return (await Promise.race([sending, brief.held])) ?? "pending"
  }
  // Autonomous openings verify the live Goal before each profile change
  // and again before dispatch, just like a restored opening.
  if (!mission.autonomy && (launch.profileUnavailable || await ctx.native.applyExecution(mission.sessionID!, mission.profiles?.coordinator, true) === "unavailable")) {
    if (!deliveryConfirmed) return await fail() ? "failed" : "pending"
    return retainOpening()
  }
  return send()
}

export async function publishSpentCalendar(ctx: PassContext, doc: MissionDocV3, ts: number) {
  if (doc.parentID && (doc.status === "idle" || doc.status === "failed") && !lastPassOutcome(doc)
    && !await ctx.native.hasFutureLaunch(doc)) {
    await ctx.syncParentNode({ ...doc, status: "failed" }, ts)
    return true
  }
  return false
}
