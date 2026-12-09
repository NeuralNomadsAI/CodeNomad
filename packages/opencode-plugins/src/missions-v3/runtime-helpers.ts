import { execFile } from "node:child_process"
import { promisify } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Automation } from "@opencode/schema/automation"
import { Goal } from "@opencode/schema/goal"
import { Session } from "@opencode/schema/session"
import { Effect } from "effect"
import { formatPlaybookHint } from "./playbooks"
import {
  trimText,
  type MissionDocV3,
  type MissionNodeStatus,
  type MissionNodeV3,
  type MissionReportOutcome,
  type MissionReportV3,
  type MissionScheduleV3,
} from "./schema"
import type { MissionStoreV3 } from "./store"

const execFileAsync = promisify(execFile)

export const MISSION_TICK_CODE = "return await tools.codenomad.mission_tick(args)"
export const MISSION_GOAL_RESTART_REASON = "The server restarted while the goal was active"
export const MISSION_MAX_RESTART_RESUMES = 3
export const MISSION_CONTEXT_MAX_BYTES = 2048
const GOAL_OBJECTIVE_MAX = 480
const GOAL_CONTROL_WORDS = new Set(["pause", "resume", "clear", "status", "stop", "cancel", "help"])
const SHELL_TIMEOUT_MS = 60_000

export const MISSION_SESSION_PERMISSIONS = [
  { action: "execute", resource: "*", effect: "allow" as const },
  { action: "codenomad_mission_tick", resource: "*", effect: "allow" as const },
]

export function buildGoalObjective(mission: Pick<MissionDocV3, "title" | "objective">): string {
  const clean = (raw: string) =>
    raw.replace(/[\x00-\x1f\x7f]+/g, " ").replace(/\s+/g, " ").trim().replace(/^["'`]+|["'`]+$/g, "").trim()
  const suffix = "Finish the mission plan and call mission_report."
  const title = clean(mission.title)
  const objective = clean(mission.objective)
  const rawBody = title && !objective.toLowerCase().startsWith(title.toLowerCase())
    ? `${title}: ${objective}`
    : (objective || title || "Complete the mission")
  const maxBody = GOAL_OBJECTIVE_MAX - suffix.length - 14
  let body = rawBody.length > maxBody ? `${rawBody.slice(0, Math.max(1, maxBody - 1)).trimEnd()}…` : rawBody
  if (GOAL_CONTROL_WORDS.has(body.toLowerCase())) body = `Mission: ${body}`
  return `Mission: ${body} — ${suffix}`.slice(0, GOAL_OBJECTIVE_MAX)
}

export function mapReportToNodeStatus(outcome: MissionReportOutcome): MissionNodeStatus {
  if (outcome === "completed") return "completed"
  if (outcome === "failed") return "failed"
  if (outcome === "blocked") return "blocked"
  return "running"
}

export function formatUpwardNotice(label: string, title: string, report: MissionReportV3): string {
  const lines = [`[${label} · ${title}]`, "", report.summary]
  if (report.outcome !== "completed") lines.push("", `Status: ${report.outcome}`)
  if (report.evidence.length > 0) lines.push(`Evidence: ${report.evidence.slice(0, 5).join("; ")}`)
  if (report.next.length > 0) lines.push(`Next: ${report.next.slice(0, 5).join("; ")}`)
  return lines.join("\n")
}

export function buildOpeningPrompt(doc: MissionDocV3, triggerNote?: string): string {
  return [
    `Mission started: ${doc.title} (${doc.id})`,
    ...(triggerNote ? [`Trigger: ${triggerNote}`] : []),
    "",
    `Objective: ${doc.objective}`,
    ...(doc.notes ? ["", `Notes: ${doc.notes}`] : []),
    "",
    formatPlaybookHint(doc.template),
    "",
    "Use mission_task for worker tasks, mission_manage for sub-Missions, mission_read to inspect the tree, and mission_report when done or blocked.",
  ].join("\n")
}

export function renderMissionContext(mission: MissionDocV3, node?: MissionNodeV3): string {
  let body: string
  if (node && node.kind === "task") {
    body = [
      `Mission: ${mission.title} (${mission.id})`,
      `Assigned Task: ${node.key} — ${node.title} [role=${node.role}, status=${node.status}]`,
      ...(node.brief ? [`Brief: ${trimText(node.brief, 500)}`] : []),
      "Report results or blockers with mission_report when finished.",
    ].join("\n")
  } else {
    const nodeLines = mission.nodes.slice(0, 16).map(n =>
      `- [${n.kind}:${n.status}] ${n.key}: ${trimText(n.title, 60)}${n.blockedBy.length ? ` (blockedBy: ${n.blockedBy.join(",")})` : ""}`,
    )
    const schLines = mission.schedules.filter(s => s.enabled).slice(0, 4).map(s => `- ${s.name} (${s.kind})`)
    body = [
      `Mission: ${mission.title} (${mission.id}) | status=${mission.status} | template=${mission.template}`,
      ...(mission.parentID ? [`Parent: ${mission.parentID} (autoReport=${mission.autoReport})`] : []),
      `Objective: ${trimText(mission.objective, 420)}`,
      formatPlaybookHint(mission.template),
      ...(nodeLines.length ? ["Nodes:", ...nodeLines] : ["Nodes: none"]),
      ...(schLines.length ? ["Schedules:", ...schLines] : []),
      "Tools: mission_manage, mission_read, mission_task, mission_report.",
    ].join("\n")
  }

  const wrap = (inner: string) => `<mission-context>\n${inner}\n</mission-context>`
  let out = wrap(body)
  if (Buffer.byteLength(out, "utf8") >= MISSION_CONTEXT_MAX_BYTES) {
    const budget = MISSION_CONTEXT_MAX_BYTES - Buffer.byteLength(wrap("…"), "utf8") - 8
    let trimmed = body
    while (Buffer.byteLength(trimmed, "utf8") > budget && trimmed.length > 0) {
      trimmed = trimmed.slice(0, Math.floor(trimmed.length * 0.85))
    }
    out = wrap(`${trimmed.trimEnd()}…`)
  }
  return out
}

export async function defaultRunShell(command: string, cwd: string): Promise<{ exitCode: number; output: string }> {
  const shell = process.platform === "win32" ? "pwsh" : "sh"
  const args = process.platform === "win32" ? ["-NoProfile", "-Command", command] : ["-lc", command]
  try {
    const res = await execFileAsync(shell, args, { cwd, timeout: SHELL_TIMEOUT_MS, maxBuffer: 512 * 1024, windowsHide: true })
    return { exitCode: 0, output: trimText(`${res.stdout}\n${res.stderr}`, 1000) }
  } catch (error) {
    const err = error as { code?: number; stdout?: string; stderr?: string; message?: string }
    return {
      exitCode: typeof err.code === "number" ? err.code : 1,
      output: trimText(`${err.stdout ?? ""}\n${err.stderr ?? err.message ?? ""}`, 1000),
    }
  }
}

const createGoalRpc = (ctx: Plugin.Context) => ctx.rpc(Goal.Definition)

export class MissionNativeBridge {
  private readonly goalRpc: ReturnType<typeof createGoalRpc>

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly now: () => number,
  ) {
    this.goalRpc = createGoalRpc(ctx)
  }

  run<A>(effect: Effect.Effect<A, unknown>): Promise<A> {
    return Effect.runPromise(effect)
  }

  runSafe<A>(effect: Effect.Effect<A, unknown>, fallback: A): Promise<A> {
    return Effect.runPromise(effect.pipe(Effect.catch(() => Effect.succeed(fallback))))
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

  async armGoal(mission: MissionDocV3): Promise<MissionDocV3> {
    if (!mission.sessionID) return mission
    const live = await this.readGoal(mission.sessionID)
    if (live === "unavailable") return mission
    const ts = this.now()
    if (live && live.status === "active") {
      return this.store.update(mission.id, mission.revision, cur => ({
        ...cur,
        goal: {
          goalID: live.id, status: "active", restartResumes: cur.goal?.restartResumes ?? 0,
          ...(cur.goal?.lastResumedBoot ? { lastResumedBoot: cur.goal.lastResumedBoot } : {}), updatedAt: ts,
        },
      }))
    }
    await this.sendGoalCommand(mission.sessionID, live?.status === "paused" ? "resume" : buildGoalObjective(mission))
    return this.store.update(mission.id, mission.revision, cur => ({
      ...cur,
      goal: {
        ...(live?.id ? { goalID: live.id } : {}), status: "active", armingAt: ts,
        restartResumes: cur.goal?.restartResumes ?? 0,
        ...(cur.goal?.lastResumedBoot ? { lastResumedBoot: cur.goal.lastResumedBoot } : {}), updatedAt: ts,
      },
    }))
  }

  async pauseGoal(mission: MissionDocV3): Promise<void> {
    if (!mission.sessionID) return
    const live = await this.readGoal(mission.sessionID)
    if (live && live !== "unavailable" && live.status === "active") await this.sendGoalCommand(mission.sessionID, "pause")
  }

  async clearGoal(mission: MissionDocV3): Promise<void> {
    if (!mission.sessionID) return
    const live = await this.readGoal(mission.sessionID)
    if (live && live !== "unavailable" && live.status !== "complete") await this.sendGoalCommand(mission.sessionID, "clear")
  }

  async syncAutomations(mission: MissionDocV3): Promise<MissionDocV3> {
    if (!mission.sessionID || mission.schedules.length === 0) return mission
    const allowActive = mission.status === "running" || mission.status === "idle"
    let changed = false
    const nextSchedules: MissionScheduleV3[] = []

    for (const schedule of mission.schedules) {
      const want = allowActive && schedule.enabled
      if (want && !schedule.automationID) {
        const created = await this.runSafe(
          this.ctx.experimental.automation.create({
            sessionID: Session.ID.make(mission.sessionID),
            directory: this.ctx.location.directory,
            name: schedule.name,
            trigger: schedule.trigger as Automation.Trigger,
            action: { type: "code", code: MISSION_TICK_CODE, args: { missionID: mission.id, scheduleID: schedule.id } },
          }),
          undefined,
        )
        if (created) {
          changed = true
          nextSchedules.push({ ...schedule, automationID: created.id })
          continue
        }
      } else if (!want && schedule.automationID) {
        await this.runSafe(
          this.ctx.experimental.automation.delete({ automationID: Automation.ID.make(schedule.automationID) }),
          undefined,
        )
        changed = true
        const { automationID: _removed, ...rest } = schedule
        nextSchedules.push(rest)
        continue
      }
      nextSchedules.push(schedule)
    }

    return changed ? this.store.update(mission.id, mission.revision, cur => ({ ...cur, schedules: nextSchedules })) : mission
  }

  promptSession(sessionID: string, text: string): Promise<void> {
    return this.runSafe(
      this.ctx.session.prompt({ sessionID: Session.ID.make(sessionID), text, delivery: "queue" }).pipe(Effect.as(undefined)),
      undefined,
    )
  }

  interruptSession(sessionID: string): Promise<void> {
    return this.runSafe(
      this.ctx.session.interrupt({ sessionID: Session.ID.make(sessionID) }).pipe(Effect.as(undefined)),
      undefined,
    )
  }

  removeSession(sessionID: string): Promise<void> {
    return this.runSafe(
      this.ctx.session.remove({ sessionID: Session.ID.make(sessionID) }).pipe(Effect.as(undefined)),
      undefined,
    )
  }
}
