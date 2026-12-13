import type { Goal } from "@opencode/schema/goal"
import { activeRun, hasFutureLaunch, isScheduledPass, newPass } from "./autonomy"
export { isScheduledPass }
import { evaluateConditions, type EventEvaluatorDeps } from "./events"
import { MISSION_GOAL_RESTART_REASON, buildOpeningPrompt, isRestartResumable, type MissionNativeBridge } from "./runtime-helpers"
import { withMissionLifecycleLock, withScheduleTickLock } from "./runtime-locks"
import { MISSION_SUMMARY_MAX, isTerminalMissionStatus, makeId, trimText, type MissionDocV3, type MissionRunV3 } from "./schema"
import { MissionStoreError, type MissionStoreV3 } from "./store"

export interface ScheduleTickResult {
  readonly outcome: "fired" | "skipped" | "waiting" | "failed" | "unread"
  readonly reason?: string
  readonly runID?: string
}

export interface ScheduleTickContext {
  readonly directory: string
  readonly store: MissionStoreV3
  readonly native: MissionNativeBridge
  readonly now: () => number
  readonly emit: (doc: Pick<MissionDocV3, "id" | "rootID" | "revision">) => void
  readonly onGoalArmed?: (missionID: string) => void
  readonly syncParent?: (child: MissionDocV3) => Promise<void>
  /** Readies the coordinator before a launch (an earlier sub-Mission gets its root conversation). */
  readonly prepareLaunch?: (mission: MissionDocV3) => Promise<MissionDocV3>
  readonly eventDeps?: EventEvaluatorDeps
  readonly runShell: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
}

class ScheduleTickAbort extends Error {
  constructor(readonly reason: string) {
    super(reason)
  }
}

function assertScheduleRunnable(cur: MissionDocV3, scheduleID: string) {
  const sch = cur.schedules.find(s => s.id === scheduleID)
  if (!sch || !sch.enabled) throw new ScheduleTickAbort("schedule-disabled")
  if (cur.status === "paused" || isTerminalMissionStatus(cur.status)) {
    throw new ScheduleTickAbort(`mission-${cur.status}`)
  }
  return sch
}

export const LAUNCH_NOT_DELIVERED = "The launch could not be delivered to the coordinator conversation"

export interface IdlePassEnd { readonly status: "completed" | "failed"; readonly summary?: string }

/**
 * How a scheduled pass ends once its coordinator is idle: a cleared or completed goal completes it; a goal
 * OpenCode paused (a refused prompt, no progress) fails it with that reason. An active goal, or one paused by a
 * restart that the runtime still resumes, keeps it running.
 */
export function idlePassEnd(mission: MissionDocV3, goal: Goal.State | null): IdlePassEnd | undefined {
  if (goal === null || goal.status === "complete") return { status: "completed" }
  if (goal.status === "paused" && !isRestartResumable(mission, goal)) {
    return { status: "failed", ...(goal.reason ? { summary: trimText(goal.reason, MISSION_SUMMARY_MAX) } : {}) }
  }
  return undefined
}

/**
 * Ends the scheduled Mission's running pass; the caller holds its lifecycle lock. The Mission returns to idle,
 * or takes the pass outcome once no schedule remains enabled.
 */
export async function closeIdlePass(
  ctx: Pick<ScheduleTickContext, "store" | "native" | "emit" | "syncParent">, mission: MissionDocV3, end: IdlePassEnd, ts: number,
): Promise<MissionDocV3> {
  const closed = await ctx.store.update(mission.id, undefined, cur => {
    const targetRunID = activeRun(cur)?.id
    return {
      ...cur, status: cur.schedules.some(s => s.enabled) ? "idle" : end.status,
      ...(cur.autonomy ? (() => {
        const { waiting: _w, retryAt: _r, backgroundAt: _b, pendingPrompt: _p, ...state } = cur.autonomy
        return { autonomy: { ...state, phase: end.status === "failed" ? "error" as const : "finished" as const, since: ts } }
      })() : {}),
      runs: cur.runs.map(r => (r.status === "running" && (targetRunID === undefined || r.id === targetRunID) ? { ...r, ...end, endedAt: ts } : r)),
    }
  })
  await ctx.native.clearGoal(closed)
  ctx.emit(closed)
  if (closed.parentID) await ctx.syncParent?.({ ...closed, status: end.status })
  return closed
}

/**
 * Ends a scheduled pass whose coordinator went idle after it started, outside the idle hook: a missed idle event
 * (a restart), or a goal paused by a failed execution. A goal paused by a restart that will not be resumed needs no
 * idle check: nothing runs, and the previous boot's busy time never got its idle time.
 * The caller holds the Mission's lifecycle lock and passes the Mission as just read under it.
 */
export async function settleIdlePassLocked(
  ctx: Pick<ScheduleTickContext, "store" | "native" | "emit" | "syncParent">, mission: MissionDocV3, ts: number,
): Promise<MissionDocV3 | undefined> {
  if (mission.autonomy || mission.status !== "running" || !mission.sessionID || !isScheduledPass(mission)) return undefined
  // A launch migrated from v2 can be running without a running record; any idle time then ends it.
  const run = mission.runs.at(-1)
  const startedAt = run?.status === "running" ? run.startedAt : 0
  const goal = await ctx.native.readGoal(mission.sessionID)
  const end = goal === "unavailable" ? undefined : idlePassEnd(mission, goal)
  if (!end) return undefined
  if (!(goal !== "unavailable" && goal?.status === "paused" && goal.reason === MISSION_GOAL_RESTART_REASON)) {
    const activity = await ctx.native.sessionActivity(mission.sessionID)
    if (activity === "unavailable" || activity.busy || activity.idleAt === undefined || activity.idleAt <= startedAt) return undefined
  }
  return closeIdlePass(ctx, mission, end, ts)
}

/**
 * Clears `autonomy.since` and stores the undelivered opening prompt when plugin disposal interrupts a launch, so an
 * in-process replacement plugin reconciles and delivers the original prompt instead of stranding or losing it.
 */
export function markLaunchPending(
  ctx: Pick<ScheduleTickContext, "store">, missionID: string, runID: string | undefined, promptText: string,
): Promise<void> {
  return withMissionLifecycleLock(ctx.store.projectToken, missionID, async () => {
    const current = await ctx.store.get(missionID)
    const run = current ? activeRun(current) : undefined
    if (
      current?.status !== "running"
      || !current.autonomy
      || current.autonomy.phase !== "working"
      || current.autonomy.turns !== 0
      || !run
      || (runID !== undefined && run.id !== runID)
    ) return
    await ctx.store.update(missionID, undefined, cur =>
      cur.status === "running" && cur.autonomy?.phase === "working" && cur.autonomy.turns === 0 && activeRun(cur)?.id === run.id
        ? { ...cur, autonomy: { ...cur.autonomy, since: 0, pendingPrompt: promptText } }
        : cur,
    )
  })
}

/**
 * A launch for which OpenCode refused both the goal command and the opening prompt runs nothing: it fails at once,
 * and a programmed Mission waits for its next launch. Only that launch's run is closed, and its schedule records it.
 */
export function failUndeliveredLaunch(
  ctx: Pick<ScheduleTickContext, "store" | "native" | "emit" | "syncParent">, missionID: string, runID: string | undefined, ts: number,
  scheduleID?: string,
): Promise<void> {
  return withMissionLifecycleLock(ctx.store.projectToken, missionID, async () => {
    const current = await ctx.store.get(missionID)
    const run = current ? activeRun(current) : undefined
    if (current?.status !== "running" || !run || (runID !== undefined && run.id !== runID)) return
    const marked = scheduleID === undefined ? current : await ctx.store.update(missionID, undefined, cur => ({
      ...cur, schedules: cur.schedules.map(s => (s.id === scheduleID ? { ...s, lastOutcome: "failed" as const } : s)),
    }))
    await closeIdlePass(ctx, marked, { status: "failed", summary: LAUNCH_NOT_DELIVERED }, ts)
  })
}

function closeMissedIdlePass(ctx: ScheduleTickContext, missionID: string, ts: number): Promise<MissionDocV3 | undefined> {
  return withMissionLifecycleLock(ctx.store.projectToken, missionID, async () => {
    const current = await ctx.store.get(missionID)
    return current ? settleIdlePassLocked(ctx, current, ts) : undefined
  })
}

export function runScheduleTick(
  ctx: ScheduleTickContext,
  missionID: string,
  scheduleID: string,
): Promise<ScheduleTickResult> {
  return withScheduleTickLock(ctx.store.projectToken, missionID, () =>
    runScheduleTickLocked(ctx, missionID, scheduleID),
  )
}

async function runScheduleTickLocked(
  ctx: ScheduleTickContext,
  missionID: string,
  scheduleID: string,
): Promise<ScheduleTickResult> {
  const ts = ctx.now()
  let mission = await ctx.store.get(missionID)
  if (!mission) return { outcome: "skipped", reason: "mission-not-found" }
  const schedule = mission.schedules.find(s => s.id === scheduleID)
  if (!schedule || !schedule.enabled) return { outcome: "skipped", reason: "schedule-disabled" }
  if (mission.status === "paused" || isTerminalMissionStatus(mission.status)) {
    return { outcome: "skipped", reason: `mission-${mission.status}` }
  }
  if (mission.status === "running") mission = await closeMissedIdlePass(ctx, missionID, ts) ?? mission
  if (mission.status !== "running" && ctx.prepareLaunch) mission = await ctx.prepareLaunch(mission)
  if (mission.status === "running") {
    try {
      const skipped = await ctx.store.update(missionID, undefined, cur => {
        assertScheduleRunnable(cur, scheduleID)
        if (cur.status !== "running") throw new ScheduleTickAbort("state-changed")
        return {
          ...cur,
          schedules: cur.schedules.map(s => (s.id === scheduleID ? { ...s, lastTickAt: ts, lastOutcome: "skipped" as const } : s)),
        }
      })
      ctx.emit(skipped)
      return { outcome: "skipped", reason: "already-running" }
    } catch (error) {
      if (error instanceof ScheduleTickAbort) {
        if (error.reason !== "state-changed") return { outcome: "skipped", reason: error.reason }
      } else if (error instanceof MissionStoreError && error.code === "not-found") {
        return { outcome: "skipped", reason: "mission-not-found" }
      } else {
        throw error
      }
    }
  }

  let eventSummary: string | undefined
  if (schedule.conditions && schedule.conditions.length > 0) {
    const evalResult = await evaluateConditions(schedule.conditions, ctx.directory, schedule.checkpoints ?? [], ctx.eventDeps)
    if (ctx.native.isAborted()) return { outcome: "skipped", reason: "aborted" }
    let skippedRunning = false
    try {
      mission = await ctx.store.update(missionID, undefined, cur => {
        assertScheduleRunnable(cur, scheduleID)
        skippedRunning = cur.status === "running" && evalResult.status === "changed"
        const lastOutcome = skippedRunning
          ? ("skipped" as const)
          : evalResult.status === "changed"
            ? ("fired" as const)
            : evalResult.status === "unread"
              ? ("unread" as const)
              : ("waiting" as const)
        return {
          ...cur,
          schedules: cur.schedules.map(s =>
            s.id === scheduleID ? { ...s, checkpoints: evalResult.checkpoints, lastTickAt: ts, lastOutcome } : s,
          ),
        }
      })
    } catch (error) {
      if (error instanceof ScheduleTickAbort) return { outcome: "skipped", reason: error.reason }
      if (error instanceof MissionStoreError && error.code === "not-found") return { outcome: "skipped", reason: "mission-not-found" }
      throw error
    }
    if (mission.parentID && mission.status === "idle" && evalResult.status !== "changed" && !hasFutureLaunch(mission)) {
      await ctx.syncParent?.({ ...mission, status: "failed" })
    }
    if (evalResult.status === "unread") { ctx.emit(mission); return { outcome: "unread", reason: evalResult.error } }
    if (evalResult.status === "unchanged") { ctx.emit(mission); return { outcome: "waiting", reason: "conditions-unchanged" } }
    if (skippedRunning) { ctx.emit(mission); return { outcome: "skipped", reason: "already-running" } }
    eventSummary = evalResult.summary
  }

  const runID = makeId("run")
  if (schedule.kind === "shell") {
    const res = await ctx.runShell(schedule.command ?? "", ctx.directory)
    const status = res.exitCode === 0 ? "completed" : "failed"
    const runRecord: MissionRunV3 = {
      id: runID, trigger: "schedule", scheduleID, status, startedAt: ts, endedAt: ctx.now(),
      summary: res.output || `exit ${res.exitCode}`,
    }
    try {
      mission = await ctx.store.update(missionID, undefined, cur => {
        assertScheduleRunnable(cur, scheduleID)
        return {
          ...cur,
          runs: [...cur.runs, runRecord],
          schedules: cur.schedules.map(s =>
            s.id === scheduleID
              ? { ...s, lastTickAt: ts, lastRunID: runID, lastOutcome: status === "completed" ? "fired" : "failed" }
              : s,
          ),
        }
      })
    } catch (error) {
      if (error instanceof ScheduleTickAbort) return { outcome: "skipped", reason: error.reason }
      if (error instanceof MissionStoreError && error.code === "not-found") return { outcome: "skipped", reason: "mission-not-found" }
      throw error
    }
    ctx.emit(mission)
    return { outcome: status === "completed" ? "fired" : "failed", runID }
  }

  const runRecord: MissionRunV3 = { id: runID, trigger: "schedule", scheduleID, status: "running", startedAt: ts }
  const transition = await withMissionLifecycleLock(ctx.store.projectToken, missionID, async () => {
    if (ctx.native.isAborted()) return { kind: "skipped" as const, reason: "aborted" }
    let skippedRunning = false
    let transitioned: MissionDocV3
    try {
      transitioned = await ctx.store.update(missionID, undefined, cur => {
        assertScheduleRunnable(cur, scheduleID)
        if (cur.status === "running") {
          skippedRunning = true
          return {
            ...cur,
            schedules: cur.schedules.map(s => (s.id === scheduleID ? { ...s, lastTickAt: ts, lastOutcome: "skipped" as const } : s)),
          }
        }
        return {
          ...cur,
          status: "running",
          ...(cur.autonomy ? { autonomy: newPass(ts, cur.autonomy.tokenBudget) } : {}),
          ...(cur.goal ? { goal: { ...cur.goal, restartResumes: 0, updatedAt: ts } } : {}),
          runs: [...cur.runs, runRecord],
          schedules: cur.schedules.map(s => (s.id === scheduleID ? { ...s, lastTickAt: ts, lastRunID: runID, lastOutcome: "fired" } : s)),
        }
      })
    } catch (error) {
      if (error instanceof ScheduleTickAbort) return { kind: "skipped" as const, reason: error.reason }
      if (error instanceof MissionStoreError && error.code === "not-found") {
        return { kind: "skipped" as const, reason: "mission-not-found" }
      }
      throw error
    }
    if (skippedRunning) {
      ctx.emit(transitioned)
      return { kind: "skipped" as const, reason: "already-running" }
    }
    const armed = await ctx.native.armGoal(transitioned)
    if (armed.armed) ctx.onGoalArmed?.(armed.mission.id)
    ctx.emit(armed.mission)
    if (armed.mission.parentID) await ctx.syncParent?.(armed.mission)
    return { kind: "fired" as const, mission: armed.mission, armed: armed.armed }
  })
  if (transition.kind === "skipped") {
    return { outcome: "skipped", reason: transition.reason }
  }
  mission = transition.mission
  if (mission.sessionID) {
    const activeSchedule = mission.schedules.find(s => s.id === scheduleID) ?? schedule
    const text = activeSchedule.kind === "prompt" && activeSchedule.prompt
      ? `${activeSchedule.prompt}${eventSummary ? `\n\nEvent: ${eventSummary}` : ""}`
      : buildOpeningPrompt(mission, `Schedule "${activeSchedule.name}"${eventSummary ? ` (${eventSummary})` : ""}`)
    await ctx.native.applyExecution(mission.sessionID, mission.profiles?.coordinator)
    // A queued goal runs the pass even without its brief, and the pass then settles at idle: only a launch with
    // nothing delivered fails at once.
    if (!(await ctx.native.promptSession(mission.sessionID, text)) && !transition.armed) {
      if (ctx.native.isAborted()) {
        await markLaunchPending(ctx, mission.id, runID, text)
        return { outcome: "fired", runID }
      }
      await failUndeliveredLaunch(ctx, mission.id, runID, ctx.now(), scheduleID)
      return { outcome: "failed", reason: "not-delivered", runID }
    }
  }
  return { outcome: "fired", runID }
}
