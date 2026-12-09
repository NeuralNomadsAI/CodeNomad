import { evaluateConditions, type EventEvaluatorDeps } from "./events"
import { buildOpeningPrompt, type MissionNativeBridge } from "./runtime-helpers"
import { isTerminalMissionStatus, makeId, type MissionDocV3, type MissionRunV3 } from "./schema"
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
  readonly eventDeps?: EventEvaluatorDeps
  readonly runShell: (command: string, cwd: string) => Promise<{ exitCode: number; output: string }>
}

const missionLocks = new Map<string, Promise<void>>()

/**
 * Runs `task` after every earlier task of the same Mission, across plugin instances of this process.
 * Schedule ticks, goal changes and startup reconciliation decide a Mission's goal under it.
 */
export async function withMissionLock<T>(projectToken: string, missionID: string, task: () => Promise<T>): Promise<T> {
  const lockKey = `${projectToken}:${missionID}`
  const previous = missionLocks.get(lockKey) ?? Promise.resolve()
  let release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  const tail = previous.then(() => gate, () => gate)
  missionLocks.set(lockKey, tail)
  await previous.catch(() => undefined)
  try {
    return await task()
  } finally {
    release()
    if (missionLocks.get(lockKey) === tail) missionLocks.delete(lockKey)
  }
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

export function runScheduleTick(
  ctx: ScheduleTickContext,
  missionID: string,
  scheduleID: string,
): Promise<ScheduleTickResult> {
  return withMissionLock(ctx.store.projectToken, missionID, () =>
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
  let skippedRunning = false
  try {
    mission = await ctx.store.update(missionID, undefined, cur => {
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
        ...(cur.goal ? { goal: { ...cur.goal, restartResumes: 0, updatedAt: ts } } : {}),
        runs: [...cur.runs, runRecord],
        schedules: cur.schedules.map(s => (s.id === scheduleID ? { ...s, lastTickAt: ts, lastRunID: runID, lastOutcome: "fired" } : s)),
      }
    })
  } catch (error) {
    if (error instanceof ScheduleTickAbort) return { outcome: "skipped", reason: error.reason }
    if (error instanceof MissionStoreError && error.code === "not-found") return { outcome: "skipped", reason: "mission-not-found" }
    throw error
  }
  if (skippedRunning) {
    ctx.emit(mission)
    return { outcome: "skipped", reason: "already-running" }
  }

  mission = await ctx.native.armGoal(mission)
  if (mission.sessionID) {
    const activeSchedule = mission.schedules.find(s => s.id === scheduleID) ?? schedule
    const text = activeSchedule.kind === "prompt" && activeSchedule.prompt
      ? `${activeSchedule.prompt}${eventSummary ? `\n\nEvent: ${eventSummary}` : ""}`
      : buildOpeningPrompt(mission, `Schedule "${activeSchedule.name}"${eventSummary ? ` (${eventSummary})` : ""}`)
    await ctx.native.promptSession(mission.sessionID, text)
  }
  ctx.emit(mission)
  return { outcome: "fired", runID }
}
