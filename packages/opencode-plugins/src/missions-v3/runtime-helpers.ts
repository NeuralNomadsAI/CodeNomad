import { execFile } from "node:child_process"
import { promisify } from "node:util"
import type { Plugin } from "@opencode/plugin/effect"
import { Agent } from "@opencode/schema/agent"
import { Automation } from "@opencode/schema/automation"
import { Goal } from "@opencode/schema/goal"
import { Model } from "@opencode/schema/model"
import { Session } from "@opencode/schema/session"
import { DateTime, Effect, Schema } from "effect"
import { formatPlaybookHint, getPlaybook, renderCoordinatorBrief } from "./playbooks"
import {
  trimText,
  type MissionDocV3,
  type MissionExecutionV3,
  type MissionProfilesV3,
  type MissionNodeStatus,
  type MissionNodeV3,
  type MissionReportOutcome,
  type MissionReportV3,
  type MissionScheduleV3,
  type MissionStatus,
  type MissionTemplateId,
} from "./schema"
import { MissionStoreError, type MissionStoreV3 } from "./store"

const execFileAsync = promisify(execFile)
const decodeModelRef = Schema.decodeUnknownSync(Model.Ref)

/** Session creation fields for an execution: an unreadable model is left to OpenCode's default. */
export function executionCreateFields(execution: MissionExecutionV3 | undefined): { agent?: Agent.ID; model?: Model.Ref } {
  let model: Model.Ref | undefined
  try { model = execution?.model ? decodeModelRef(execution.model) : undefined } catch { model = undefined }
  return { ...(execution?.agent ? { agent: Agent.ID.make(execution.agent) } : {}), ...(model ? { model } : {}) }
}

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

/**
 * CodeNomad's profile contract, which its Missions lists enforce on every row: non-empty IDs of at most 240
 * characters, roles from the template's playbook, and two distinct models for Compare.
 */
export function assertProfilesFit(profiles: MissionProfilesV3 | undefined, template: MissionTemplateId): void {
  const roles = profiles?.roles ?? {}
  const badID = (value: string | undefined) => value !== undefined && (!value.trim() || value.length > 240)
  const fail = (why: string) => { throw new MissionStoreError("invalid", `Mission profiles: ${why}`) }
  for (const e of [profiles?.coordinator, ...Object.values(roles)]) {
    if (e && (badID(e.agent) || badID(e.model?.providerID) || badID(e.model?.id) || badID(e.model?.variant))) fail("invalid agent or model ID")
  }
  const allowed = getPlaybook(template).roles
  const unknown = Object.keys(roles).filter(role => !allowed.includes(role))
  if (unknown.length) fail(`roles ${unknown.join(", ")} are not in the ${template} playbook (${allowed.join(", ")})`)
  const a = roles["model-a"]?.model, b = roles["model-b"]?.model
  if (template === "compare" && (!a || !b || (a.providerID === b.providerID && a.id === b.id))) fail("compare needs two distinct models")
}

/** A `prompt` schedule launches its own text, so it needs some. */
export function assertSchedulesFit(schedules: readonly { kind: string; prompt?: string }[] | undefined): void {
  if (schedules?.some(s => s.kind === "prompt" && !s.prompt?.trim())) {
    throw new MissionStoreError("invalid", "A prompt schedule needs a prompt")
  }
}

/** A goal OpenCode paused for a server restart that the runtime still resumes on this boot. */
export function isRestartResumable(mission: MissionDocV3, goal: Goal.State | null): boolean {
  return mission.status === "running" && goal?.status === "paused" && goal.reason === MISSION_GOAL_RESTART_REASON
    && (mission.goal?.restartResumes ?? 0) < MISSION_MAX_RESTART_RESUMES && mission.goal?.lastResumedBoot !== goal.boot
}

function formatExecution(execution: MissionExecutionV3): string {
  const model = execution.model
    ? `${execution.model.providerID}/${execution.model.id}${execution.model.variant ? `#${execution.model.variant}` : ""}`
    : undefined
  return [execution.agent && `agent ${execution.agent}`, model && `model ${model}`].filter(Boolean).join(", ")
}

/** How the coordinator runs each task role, as a native subagent call; empty without role profiles. */
export function formatRoleProfiles(profiles: MissionProfilesV3 | undefined, template: MissionTemplateId): string {
  const effective = { ...profiles?.roles }
  if (template === "compare" && !effective.comparator?.model && profiles?.coordinator?.model) {
    effective.comparator = { ...effective.comparator, model: profiles.coordinator.model }
  }
  const roles = Object.entries(effective).filter(([, execution]) => formatExecution(execution))
  if (roles.length === 0) return ""
  return `Run each task through the native subagent tool with its role's execution: ${
    roles.map(([role, execution]) => `${role} → ${formatExecution(execution)}`).join("; ")}.`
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
  const profiles = formatRoleProfiles(doc.profiles, doc.template)
  return [
    `Mission started: ${doc.title} (${doc.id})`,
    ...(triggerNote ? [`Trigger: ${triggerNote}`] : []),
    "",
    renderCoordinatorBrief(doc.template, {
      missionID: doc.id, objective: doc.objective, ...(doc.notes ? { notes: doc.notes } : {}),
      scheduled: doc.schedules.some(s => s.enabled),
    }),
    ...(profiles ? ["", profiles] : []),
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

/**
 * Compare keeps its runs and blind judge away from the Mission's title, objective and models: its task workers and
 * descendants see only the Mission ID and cannot read the Mission.
 */
export const isBlindMission = (mission: MissionDocV3) => mission.template === "compare"
const missionLine = (mission: MissionDocV3) => (isBlindMission(mission) ? `Mission ${mission.id}` : `Mission: ${mission.title} (${mission.id})`)

export function renderMissionContext(mission: MissionDocV3, node?: MissionNodeV3): string {
  let body: string
  if (node && node.kind === "task") {
    body = [
      missionLine(mission),
      `Assigned Task: ${node.key} — ${node.title} [role=${node.role}, status=${node.status}]`,
      ...(node.brief ? [`Brief: ${trimText(node.brief, 500)}`] : []),
      `Return your result or blocker to the coordinator through your normal subagent result; the coordinator records the report${
        isBlindMission(mission) ? "" : " (tools.mission.read is available)"}.`,
    ].join("\n")
  } else {
    const profiles = formatRoleProfiles(mission.profiles, mission.template)
    const nodeLines = mission.nodes.slice(0, 16).map(n =>
      `- [${n.kind}:${n.status}] ${n.key}: ${trimText(n.title, 60)}${n.blockedBy.length ? ` (blockedBy: ${n.blockedBy.join(",")})` : ""}`,
    )
    const schLines = mission.schedules.filter(s => s.enabled).slice(0, 4).map(s => `- ${s.name} (${s.kind})`)
    body = [
      `Mission: ${mission.title} (${mission.id}) | status=${mission.status} | template=${mission.template}`,
      ...(mission.autonomy ? ["Mission drives continuation. Never use /goal. Record results via tools.mission.report; use completed with evidence, blocked for an impasse. End the turn when only reporting sub-Missions remain."] : []),
      ...(mission.parentID ? [`Parent: ${mission.parentID} (autoReport=${mission.autoReport})`] : []),
      `Objective: ${trimText(mission.objective, 420)}`,
      formatPlaybookHint(mission.template),
      ...(profiles ? [profiles] : []),
      ...(nodeLines.length ? ["Nodes:", ...nodeLines] : ["Nodes: none"]),
      ...(schLines.length ? ["Schedules:", ...schLines] : []),
      "Code Mode tools (`execute`): tools.mission.manage, tools.mission.read, tools.mission.task, tools.mission.report.",
    ].join("\n")
  }
  return wrapMissionContext(body)
}

export function renderDescendantContext(mission: MissionDocV3): string {
  const lines = [
    `${missionLine(mission)} | status=${mission.status}`,
    `You are a native subagent descendant of this Mission. Return scoped results to your immediate parent; only the coordinator manages the Mission plan and reports.${
      isBlindMission(mission) ? "" : " tools.mission.read is read-only."}`,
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

  isAborted(): boolean {
    return this.signal?.aborted === true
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
    if (mission.autonomy || !mission.sessionID || this.signal?.aborted) return { mission, armed: false, changed: false }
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
    // `/goal` wakes the coordinator, so it must already run with its profile.
    await this.applyExecution(mission.sessionID, mission.profiles?.coordinator)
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
    if (mission.autonomy || !mission.sessionID) return
    const live = await this.readGoal(mission.sessionID)
    if (live && live !== "unavailable" && live.status === "active") await this.sendGoalCommand(mission.sessionID, "pause")
  }

  async clearGoal(mission: MissionDocV3): Promise<void> {
    if (mission.autonomy || !mission.sessionID) return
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

  /** Deletes the Mission's registered Automations; the caller clears their IDs. */
  async deleteAutomations(mission: MissionDocV3): Promise<void> {
    for (const schedule of mission.schedules) if (schedule.automationID) await this.deleteAutomation(schedule.automationID)
  }

  private deleteAutomation(automationID: string) {
    return this.runSafe(
      this.ctx.experimental.automation.delete({ automationID: Automation.ID.make(automationID) }),
      undefined,
    )
  }

  // Keep the old rules live until OpenCode accepts every replacement and the revision check succeeds.
  async saveScheduleEdit<T>(previous: MissionDocV3, next: MissionDocV3, save: (doc: MissionDocV3) => Promise<T>): Promise<T> {
    const staged: string[] = []
    const retire = new Set(previous.schedules.flatMap(s => s.automationID ? [s.automationID] : []))
    let persisted: MissionDocV3 | undefined = previous
    try {
      const schedules: MissionScheduleV3[] = []
      for (const { automationID, ...schedule } of next.schedules) {
        if (!schedule.enabled || (next.status !== "running" && next.status !== "idle")) {
          schedules.push(schedule)
          continue
        }
        const old = previous.schedules.find(s => s.id === schedule.id)
        if (automationID && old?.name === schedule.name && previous.sessionID === next.sessionID &&
            JSON.stringify(old.trigger) === JSON.stringify(schedule.trigger)) {
          retire.delete(automationID)
          schedules.push({ ...schedule, automationID })
          continue
        }
        const created = next.sessionID && await this.createAutomation(next.id, next.sessionID, schedule)
        if (!created) throw new MissionStoreError("invalid", "OpenCode refused the Mission schedule")
        staged.push(created.id)
        schedules.push({ ...schedule, automationID: created.id })
      }
      const candidate = { ...next, schedules }
      try {
        const result = await save(candidate)
        persisted = candidate
        return result
      } catch (error) {
        // A related document can fail after this Mission was written. Preserve
        // the live resources if storage cannot confirm which version won.
        persisted = await this.store.get(next.id).catch(() => undefined)
        throw error
      }
    } finally {
      if (persisted) {
        const live = new Set(persisted.schedules.map(s => s.automationID))
        for (const id of [...retire, ...staged]) if (!live.has(id)) await this.deleteAutomation(id)
        if (next.sessionID && next.sessionID !== previous.sessionID && next.sessionID !== persisted.sessionID) {
          await this.removeSession(next.sessionID)
        }
      }
    }
  }

  async syncAutomations(mission: MissionDocV3): Promise<MissionDocV3> {
    if (mission.schedules.length === 0) return mission

    const allowActive = mission.status === "running" || mission.status === "idle"
    let changed = false
    const automationUpdates = new Map<string, string | undefined>()

    for (const schedule of mission.schedules) {
      if (this.signal?.aborted) break
      const want = allowActive && schedule.enabled && Boolean(mission.sessionID)
      if (want && !schedule.automationID && mission.sessionID) {
        const created = await this.createAutomation(mission.id, mission.sessionID, schedule)
        if (created) {
          automationUpdates.set(schedule.id, created.id)
          changed = true
        }
      } else if (!want && schedule.automationID) {
        await this.deleteAutomation(schedule.automationID)
        if (!this.signal?.aborted) {
          automationUpdates.set(schedule.id, undefined)
          changed = true
        }
      }
    }

    if (!changed) return mission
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

  /** Queues the prompt; false when OpenCode refused it. */
  promptSession(sessionID: string, text: string): Promise<boolean> {
    return this.runSafe(
      this.ctx.session.prompt({ sessionID: Session.ID.make(sessionID), text, delivery: "queue" }).pipe(Effect.as(true)),
      false,
    )
  }

  /** Puts the session on this execution, switching only what differs; a failed read or switch leaves it as it was. */
  async applyExecution(sessionID: string, execution: MissionExecutionV3 | undefined): Promise<void> {
    if (!execution?.agent && !execution?.model) return
    const id = Session.ID.make(sessionID)
    const info = await this.runSafe(this.ctx.session.get({ sessionID: id }).pipe(Effect.map(value => value as Session.Info | undefined)), undefined)
    if (!info) return
    const { agent, model } = executionCreateFields(execution)
    if (agent && info.agent !== agent) {
      await this.runSafe(this.ctx.session.switchAgent({ sessionID: id, agent }).pipe(Effect.as(undefined)), undefined)
    }
    if (model && (info.model?.providerID !== model.providerID || info.model?.id !== model.id || info.model?.variant !== model.variant)) {
      await this.runSafe(this.ctx.session.switchModel({ sessionID: id, model }).pipe(Effect.as(undefined)), undefined)
    }
  }

  /** Whether the session is executing (its latest execution started after the previous one ended), and when it last went idle. */
  async sessionActivity(sessionID: string): Promise<{ busy: boolean; busyAt?: number; idleAt?: number } | "unavailable"> {
    const info = await this.runSafe(
      this.ctx.session.get({ sessionID: Session.ID.make(sessionID) }).pipe(Effect.map(value => value as Session.Info | undefined)),
      undefined,
    )
    if (!info) return "unavailable"
    const busyAt = info.time.busy === undefined ? undefined : DateTime.toEpochMillis(info.time.busy)
    const idleAt = info.time.idle === undefined ? undefined : DateTime.toEpochMillis(info.time.idle)
    return { busy: busyAt !== undefined && (idleAt === undefined || busyAt > idleAt), busyAt, idleAt }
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
