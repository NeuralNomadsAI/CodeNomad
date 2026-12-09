import { evaluateConditions, type EventEvaluatorDeps } from "./events"
import { buildOpeningPrompt, type MissionNativeBridge } from "./runtime-helpers"
import { isTerminalMissionStatus, makeId, type MissionDocV3, type MissionRunV3 } from "./schema"
import type { MissionStoreV3 } from "./store"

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

export async function runScheduleTick(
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
    const skipped = await ctx.store.update(mission.id, mission.revision, cur => ({
      ...cur,
      schedules: cur.schedules.map(s => (s.id === scheduleID ? { ...s, lastTickAt: ts, lastOutcome: "skipped" as const } : s)),
    }))
    ctx.emit(skipped)
    return { outcome: "skipped", reason: "already-running" }
  }

  let eventSummary: string | undefined
  if (schedule.conditions && schedule.conditions.length > 0) {
    const evalResult = await evaluateConditions(schedule.conditions, ctx.directory, schedule.checkpoints ?? [], ctx.eventDeps)
    mission = await ctx.store.update(mission.id, mission.revision, cur => ({
      ...cur,
      schedules: cur.schedules.map(s =>
        s.id === scheduleID
          ? {
              ...s, checkpoints: evalResult.checkpoints, lastTickAt: ts,
              lastOutcome: evalResult.status === "changed" ? "fired" : evalResult.status === "unread" ? "unread" : "waiting",
            }
          : s,
      ),
    }))
    if (evalResult.status === "unread") { ctx.emit(mission); return { outcome: "unread", reason: evalResult.error } }
    if (evalResult.status === "unchanged") { ctx.emit(mission); return { outcome: "waiting", reason: "conditions-unchanged" } }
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
    mission = await ctx.store.update(mission.id, mission.revision, cur => ({
      ...cur, runs: [...cur.runs, runRecord],
      schedules: cur.schedules.map(s =>
        s.id === scheduleID ? { ...s, lastTickAt: ts, lastRunID: runID, lastOutcome: status === "completed" ? "fired" : "failed" } : s,
      ),
    }))
    ctx.emit(mission)
    return { outcome: status === "completed" ? "fired" : "failed", runID }
  }

  const runRecord: MissionRunV3 = { id: runID, trigger: "schedule", scheduleID, status: "running", startedAt: ts }
  mission = await ctx.store.update(mission.id, mission.revision, cur => ({
    ...cur, status: "running", runs: [...cur.runs, runRecord],
    schedules: cur.schedules.map(s => (s.id === scheduleID ? { ...s, lastTickAt: ts, lastRunID: runID, lastOutcome: "fired" } : s)),
  }))
  mission = await ctx.native.armGoal(mission)
  if (mission.sessionID) {
    const text = schedule.kind === "prompt" && schedule.prompt
      ? `${schedule.prompt}${eventSummary ? `\n\nEvent: ${eventSummary}` : ""}`
      : buildOpeningPrompt(mission, `Schedule "${schedule.name}"${eventSummary ? ` (${eventSummary})` : ""}`)
    await ctx.native.promptSession(mission.sessionID, text)
  }
  ctx.emit(mission)
  return { outcome: "fired", runID }
}
