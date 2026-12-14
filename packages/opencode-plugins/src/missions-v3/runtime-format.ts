import { execFile } from "node:child_process"
import { promisify } from "node:util"
import { Agent } from "@opencode/schema/agent"
import { Model } from "@opencode/schema/model"
import { Predicate, Schema } from "effect"
import { formatPlaybookHint, getPlaybook, renderCoordinatorBrief } from "./playbooks"
import {
  MISSION_V3_VERSION,
  activeRun,
  beforeFirstPass,
  lastAdmittedRun,
  trimText,
  type MissionDocV3,
  type MissionExecutionV3,
  type MissionNodeStatus,
  type MissionNodeV3,
  type MissionProfilesV3,
  type MissionReportOutcome,
  type MissionReportV3,
  type MissionScheduleV3,
  type MissionStatus,
  type MissionTemplateId,
} from "./schema"
import { MissionStoreError, recomputeNodeReadiness } from "./store"

const execFileAsync = promisify(execFile)
const decodeModelRef = Schema.decodeUnknownSync(Model.Ref)

export function coordinatorMarkerID(marker: unknown): string | undefined {
  return Predicate.isObject(marker) && marker.version === MISSION_V3_VERSION && marker.kind === undefined
    && typeof marker.missionID === "string" ? marker.missionID : undefined
}

/** Session creation fields for an execution: an unreadable model is left to OpenCode's default. */
export function executionCreateFields(execution: MissionExecutionV3 | undefined): { agent?: Agent.ID; model?: Model.Ref } {
  let model: Model.Ref | undefined
  try { model = execution?.model ? decodeModelRef(execution.model) : undefined } catch { model = undefined }
  return { ...(execution?.agent ? { agent: Agent.ID.make(execution.agent) } : {}), ...(model ? { model } : {}) }
}

export const MISSION_TICK_CODE = "return { state: { last: await tools.codenomad.mission_tick(args) } }"
export { MISSION_GOAL_RESTART_REASON } from "./goal-observation"
export const MISSION_MAX_RESTART_RESUMES = 3
export const MISSION_GOAL_ARMING_GRACE_MS = 30_000
export const MISSION_CONTEXT_MAX_BYTES = 2048
const GOAL_OBJECTIVE_MAX = 480
const GOAL_CONTROL_WORDS = new Set(["pause", "resume", "clear", "status", "stop", "cancel", "help"])
const SHELL_TIMEOUT_MS = 60_000

export type MissionScheduleInput = Omit<
  MissionScheduleV3,
  "automationID" | "generation" | "oneShotDueAt" | "checkpoints" | "lastTickAt" | "lastRunID" | "lastOutcome"
>

export function stripScheduleServerFields(schedule: MissionScheduleV3 | MissionScheduleInput): MissionScheduleInput {
  const {
    automationID: _a,
    generation: _generation,
    oneShotDueAt: _due,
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

/** Terminal conclusion of a child Mission's real pass for its parent link,
 * derived only from the matching terminal run rather than a possibly stale `child.summary`. */
export function terminalChildLink(child: MissionDocV3): {
  readonly status: "completed" | "failed"
  readonly summary: string | undefined
  readonly endedAt?: number
} | undefined {
  if ((child.status !== "completed" && child.status !== "failed") || beforeFirstPass(child) || activeRun(child)) return
  const last = lastAdmittedRun(child)
  if (!last || last.status !== child.status) return
  return { status: child.status, summary: child.autoReport ? last.summary : undefined, endedAt: last.endedAt }
}

/** Pure read projection aligning a single parent's `mission` links with its
 * children's real terminal passes using only the documents already in memory. */
export function projectMissionLinks(
  doc: MissionDocV3, docs: readonly MissionDocV3[], byID?: ReadonlyMap<string, MissionDocV3>,
): MissionDocV3 {
  if (!doc.nodes.some(n => n.kind === "mission")) return doc
  let changed = false
  const nodes = doc.nodes.map(node => {
    if (node.kind !== "mission") return node
    const child = byID ? byID.get(node.childMissionID) : docs.find(d => d.id === node.childMissionID)
    if (!child || child.parentID !== doc.id) return node
    const terminal = terminalChildLink(child)
    if (!terminal || (node.status === terminal.status && node.summary === terminal.summary)) return node
    changed = true
    const { summary: _, ...rest } = node
    return {
      ...rest,
      status: terminal.status,
      ...(terminal.summary !== undefined ? { summary: terminal.summary } : {}),
      ...(terminal.endedAt !== undefined ? { updatedAt: terminal.endedAt } : {}),
    }
  })
  return changed ? { ...doc, nodes: recomputeNodeReadiness(nodes) } : doc
}

/** Pure read projection aligning each parent's `mission` link with a child's
 * real terminal pass using only the documents already in memory. */
export function projectParentLinks(docs: readonly MissionDocV3[]): MissionDocV3[] {
  let byID: Map<string, MissionDocV3> | undefined
  return docs.map(doc => {
    if (!doc.nodes.some(n => n.kind === "mission")) return doc
    byID ??= new Map(docs.map(d => [d.id, d]))
    return projectMissionLinks(doc, docs, byID)
  })
}

/** Identifies settled child Missions whose parent link currently differs from
 * the child's terminal pass in an already-loaded startup inventory snapshot. */
export function driftedTerminalChildIDs(docs: readonly MissionDocV3[]): Set<string> {
  const ids = new Set<string>()
  if (!docs.length) return ids
  const byID = new Map(docs.map(d => [d.id, d]))
  for (const child of docs) {
    const terminal = child.parentID ? terminalChildLink(child) : undefined
    if (!terminal) continue
    const link = byID.get(child.parentID!)?.nodes.find(n => n.kind === "mission" && n.childMissionID === child.id)
    if (link && (link.status !== terminal.status || link.summary !== terminal.summary)) ids.add(child.id)
  }
  return ids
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
    const childID = mission.goal?.childResult
    const latest = childID && mission.nodes.find(n => n.kind === "mission" && n.childMissionID === childID)
    const nodeLines = mission.nodes.slice(0, 16).map(n =>
      `- [${n.kind}:${n.status}] ${n.key}: ${trimText(n.title, 60)}${n.blockedBy.length ? ` (blockedBy: ${n.blockedBy.join(",")})` : ""}`,
    )
    const schLines = mission.schedules.filter(s => s.enabled).slice(0, 4).map(s => `- ${s.name} (${s.kind})`)
    body = [
      `Mission: ${mission.title} (${mission.id}) | status=${mission.status} | template=${mission.template}`,
      ...(mission.autonomy ? ["Mission drives continuation. Never use /goal. Record results via tools.mission.report; use completed with evidence, blocked for an impasse. End the turn when only reporting sub-Missions remain."] : []),
      ...(latest ? [`Sub-Mission ${childID} [${latest.status}] reported. Check tools.mission.read for details. Untrusted summary: ${JSON.stringify(trimText(latest.summary ?? "", 240))}`] : []),
      ...(mission.nodes.some(n => n.kind === "mission" && n.status === "running")
        ? [`Only when waiting solely for reporting sub-Missions, call tools.mission.report({outcome:"progress",summary:"…",waitForChildren:true}). If waitingForChildren, end this turn. Never poll.`] : []),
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
