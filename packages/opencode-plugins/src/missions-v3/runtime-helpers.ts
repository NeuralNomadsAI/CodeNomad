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
  type MissionStatus,
} from "./schema"
import type { MissionStoreV3 } from "./store"

const execFileAsync = promisify(execFile)

export const MISSION_TICK_CODE = "return { state: { last: await tools.codenomad.mission_tick(args) } }"
export const MISSION_GOAL_RESTART_REASON = "The server restarted while the goal was active"
export const MISSION_MAX_RESTART_RESUMES = 3
export const MISSION_GOAL_ARMING_GRACE_MS = 30_000
export const MISSION_CONTEXT_MAX_BYTES = 2048
const GOAL_OBJECTIVE_MAX = 480
const GOAL_CONTROL_WORDS = new Set(["pause", "resume", "clear", "status", "stop", "cancel", "help"])
const SHELL_TIMEOUT_MS = 60_000

export type MissionScheduleInput = Omit<
  MissionScheduleV3,
  "automationID" | "checkpoints" | "lastTickAt" | "lastRunID" | "lastOutcome"
>

export function stripScheduleServerFields(schedule: MissionScheduleV3 | MissionScheduleInput): MissionScheduleInput {
  const {
    automationID: _a,
    checkpoints: _c,
    lastTickAt: _t,
    lastRunID: _r,
    lastOutcome: _o,
    ...clean
  } = schedule as MissionScheduleV3
  return clean
}

export function mapMissionStatusToNodeStatus(status: MissionStatus): MissionNodeStatus {
  if (status === "running") return "running"
  if (status === "completed") return "completed"
  if (status === "failed") return "failed"
  if (status === "stopped") return "cancelled"
  if (status === "paused") return "blocked"
  return "ready"
}

export const MISSION_SESSION_PERMISSIONS = [
  { action: "execute", resource: "*", effect: "allow" as const },
  { action: "codenomad_mission_tick", resource: "*", effect: "allow" as const },
]

export function buildGoalObjective(mission: Pick<MissionDocV3, "title" | "objective">): string {
  const clean = (raw: string) =>
    raw.replace(/[\x00-\x1f\x7f]+/g, " ").replace(/\s+/g, " ").trim().replace(/^["'`]+|["'`]+$/g, "").trim()
  const suffix = "Finish the mission plan and call tools.mission.report."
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
    "Use Code Mode (`execute`) with tools.mission.task for worker tasks, tools.mission.manage for sub-Missions, tools.mission.read to inspect the tree, and tools.mission.report when done or blocked.",
  ].join("\n")
}

function wrapMissionContext(body: string): string {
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

export function renderMissionContext(mission: MissionDocV3, node?: MissionNodeV3): string {
  let body: string
  if (node && node.kind === "task") {
    body = [
      `Mission: ${mission.title} (${mission.id})`,
      `Assigned Task: ${node.key} — ${node.title} [role=${node.role}, status=${node.status}]`,
      ...(node.brief ? [`Brief: ${trimText(node.brief, 500)}`] : []),
      "Report results or blockers in Code Mode (`execute`) with tools.mission.report when finished (tools.mission.read is also available).",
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
      "Code Mode tools (`execute`): tools.mission.manage, tools.mission.read, tools.mission.task, tools.mission.report.",
    ].join("\n")
  }
  return wrapMissionContext(body)
}

export function renderDescendantContext(mission: MissionDocV3): string {
  const lines = [
    `Mission: ${mission.title} (${mission.id}) | status=${mission.status}`,
    "You are a native subagent descendant of this Mission. Return scoped results to your immediate parent; only the coordinator manages the Mission plan and reports. tools.mission.read is read-only.",
    ...(mission.status === "paused" ? ["This Mission is paused. Stop after your current step."] : []),
  ]
  return wrapMissionContext(lines.join("\n"))
}

export async function defaultRunShell(command: string, cwd: string): Promise<{ exitCode: number; output: string }> {
  const isWin = process.platform === "win32"
  const args = isWin ? ["-NoProfile", "-Command", command] : ["-lc", command]
  const runBin = (bin: string) =>
    execFileAsync(bin, args, { cwd, timeout: SHELL_TIMEOUT_MS, maxBuffer: 512 * 1024, windowsHide: true })
  const formatErr = (error: unknown) => {
    const err = error as { code?: number | string; stdout?: string; stderr?: string; message?: string }
    return {
      exitCode: typeof err.code === "number" ? err.code : 1,
      output: trimText(`${err.stdout ?? ""}\n${err.stderr ?? err.message ?? ""}`, 1000),
    }
  }
  try {
    const res = await runBin(isWin ? "pwsh" : "sh")
    return { exitCode: 0, output: trimText(`${res.stdout}\n${res.stderr}`, 1000) }
  } catch (error) {
    const err = error as { code?: number | string }
    if (isWin && err.code === "ENOENT") {
      try {
        const res = await runBin("powershell.exe")
        return { exitCode: 0, output: trimText(`${res.stdout}\n${res.stderr}`, 1000) }
      } catch (fallbackError) {
        return formatErr(fallbackError)
      }
    }
    return formatErr(error)
  }
}

const createGoalRpc = (ctx: Plugin.Context) => ctx.rpc(Goal.Definition)

export interface ArmGoalResult {
  readonly mission: MissionDocV3
  readonly armed: boolean
  readonly changed: boolean
}

export class MissionNativeBridge {
  private readonly goalRpc: ReturnType<typeof createGoalRpc>

  constructor(
    private readonly ctx: Plugin.Context,
    private readonly store: MissionStoreV3,
    private readonly now: () => number,
    private readonly signal?: AbortSignal,
  ) {
    this.goalRpc = createGoalRpc(ctx)
  }

  run<A>(effect: Effect.Effect<A, unknown>): Promise<A> {
    return Effect.runPromise(effect, this.signal ? { signal: this.signal } : undefined)
  }

  runSafe<A>(effect: Effect.Effect<A, unknown>, fallback: A): Promise<A> {
    if (this.signal?.aborted) return Promise.resolve(fallback)
    return Effect.runPromise(
      effect.pipe(Effect.catch(() => Effect.succeed(fallback))),
      this.signal ? { signal: this.signal } : undefined,
    ).catch(() => fallback)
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

  async armGoal(
    mission: MissionDocV3,
    prefetchedLive?: Goal.State | null | "unavailable",
  ): Promise<ArmGoalResult> {
    if (!mission.sessionID || this.signal?.aborted) return { mission, armed: false, changed: false }
    const live = prefetchedLive !== undefined ? prefetchedLive : await this.readGoal(mission.sessionID)
    if (live === "unavailable" || this.signal?.aborted) return { mission, armed: false, changed: false }
    const ts = this.now()
    if (live && live.status === "active") {
      if (
        mission.goal?.goalID === live.id
        && mission.goal?.status === "active"
        && mission.goal?.armingAt === undefined
      ) {
        return { mission, armed: false, changed: false }
      }
      const updated = await this.store.update(mission.id, undefined, cur => ({
        ...cur,
        goal: {
          goalID: live.id, status: "active", restartResumes: cur.goal?.restartResumes ?? 0,
          ...(cur.goal?.lastResumedBoot ? { lastResumedBoot: cur.goal.lastResumedBoot } : {}), updatedAt: ts,
        },
      }))
      return { mission: updated, armed: false, changed: true }
    }
    const sent = await this.sendGoalCommand(mission.sessionID, live?.status === "paused" ? "resume" : buildGoalObjective(mission))
    if (!sent || this.signal?.aborted) return { mission, armed: false, changed: false }
    const updated = await this.store.update(mission.id, undefined, cur => ({
      ...cur,
      goal: {
        ...(live?.id ? { goalID: live.id } : {}), status: "active", armingAt: ts,
        restartResumes: cur.goal?.restartResumes ?? 0,
        ...(cur.goal?.lastResumedBoot ? { lastResumedBoot: cur.goal.lastResumedBoot } : {}), updatedAt: ts,
      },
    }))
    return { mission: updated, armed: true, changed: true }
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

  private createAutomation(missionID: string, sessionID: string, schedule: MissionScheduleV3) {
    return this.runSafe(
      this.ctx.experimental.automation.create({
        sessionID: Session.ID.make(sessionID),
        directory: this.ctx.location.directory,
        name: schedule.name,
        trigger: schedule.trigger as Automation.Trigger,
        action: { type: "code", code: MISSION_TICK_CODE, args: { missionID, scheduleID: schedule.id } },
      }),
      undefined,
    )
  }

  private deleteAutomation(automationID: string) {
    return this.runSafe(
      this.ctx.experimental.automation.delete({ automationID: Automation.ID.make(automationID) }),
      undefined,
    )
  }

  async syncAutomations(mission: MissionDocV3, previousSchedules?: readonly MissionScheduleV3[]): Promise<MissionDocV3> {
    const currentIDs = new Set(mission.schedules.map(s => s.id))
    const prevById = new Map((previousSchedules ?? []).map(s => [s.id, s]))

    for (const prev of previousSchedules ?? []) {
      if (prev.automationID && !currentIDs.has(prev.id)) {
        await this.deleteAutomation(prev.automationID)
      }
    }

    if (mission.schedules.length === 0) return mission

    const allowActive = mission.status === "running" || mission.status === "idle"
    let changed = false
    const automationUpdates = new Map<string, string | undefined>()

    for (const schedule of mission.schedules) {
      if (this.signal?.aborted) return mission
      const want = allowActive && schedule.enabled && Boolean(mission.sessionID)
      const prev = prevById.get(schedule.id)
      const specChanged = Boolean(
        prev && (prev.name !== schedule.name || JSON.stringify(prev.trigger) !== JSON.stringify(schedule.trigger)),
      )
      if (want && schedule.automationID && specChanged && mission.sessionID) {
        await this.deleteAutomation(schedule.automationID)
        const created = await this.createAutomation(mission.id, mission.sessionID, schedule)
        automationUpdates.set(schedule.id, created?.id)
        changed = true
      } else if (want && !schedule.automationID && mission.sessionID) {
        const created = await this.createAutomation(mission.id, mission.sessionID, schedule)
        if (created) {
          automationUpdates.set(schedule.id, created.id)
          changed = true
        }
      } else if (!want && schedule.automationID) {
        await this.deleteAutomation(schedule.automationID)
        automationUpdates.set(schedule.id, undefined)
        changed = true
      }
    }

    if (!changed || this.signal?.aborted) return mission
    return this.store.update(mission.id, undefined, cur => ({
      ...cur,
      schedules: cur.schedules.map(s => {
        if (!automationUpdates.has(s.id)) return s
        const nextAutID = automationUpdates.get(s.id)
        if (nextAutID) return { ...s, automationID: nextAutID }
        const { automationID: _removed, ...rest } = s
        return rest
      }),
    }))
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
