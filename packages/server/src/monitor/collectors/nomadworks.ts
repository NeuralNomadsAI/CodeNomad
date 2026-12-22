import fs from "fs"
import { resolveTaskFile } from "../../server/routes/nomadworks-bridge-model.js"
import { listTasks } from "../../server/routes/nomadworks-bridge-watch.js"
import type { TaskStatus } from "../../server/routes/nomadworks-bridge-model.js"
import type { ChannelConversation, ChannelMessage, ChannelStatusRow, MonitorAlert } from "../types.js"
import { clip, iso, type CollectorResult } from "./shared.js"

const MAX_TASKS = 40
const MAX_BODY_CHARS = 6000

/** Active work first (in progress / blocked / review), then most recently updated. */
const STATUS_RANK: Record<string, number> = { in_progress: 0, blocked: 1, review: 2, queued: 3, created: 4 }

function ts(task: TaskStatus): number {
  return Date.parse(task.updatedAt ?? task.createdAt ?? "") || 0
}

export function normalizeNomadWorksTasks(tasks: TaskStatus[]): ChannelConversation[] {
  return [...tasks]
    .sort((a, b) => (STATUS_RANK[a.status] ?? 9) - (STATUS_RANK[b.status] ?? 9) || ts(b) - ts(a))
    .slice(0, MAX_TASKS)
    .map((task) => ({
      id: `nomadworks:${task.taskId}`,
      source: "nomadworks" as const,
      channel: task.lane ?? "tasks",
      peerId: task.taskId,
      title: task.title?.trim() || task.taskId,
      preview: clip(task.progressMessage) ?? task.taskId,
      status: typeof task.progressPct === "number" ? `${task.status} ${task.progressPct}%` : task.status,
      lastMessageAt: iso(task.updatedAt ?? task.createdAt),
      updatedAt: iso(task.updatedAt ?? task.createdAt),
    }))
}

export function summarizeNomadWorks(tasks: TaskStatus[]): { channel: ChannelStatusRow; alerts: MonitorAlert[] } {
  const count = (status: string) => tasks.filter((task) => task.status === status).length
  const inProgress = count("in_progress")
  const blocked = count("blocked")
  const failed = count("failed")
  const now = Date.now()
  const newest = tasks.reduce((max, task) => Math.max(max, ts(task)), 0)

  const alerts: MonitorAlert[] = []
  if (blocked > 0) {
    alerts.push({
      id: `nomadworks-blocked-${now}`,
      severity: "warning",
      code: "CHANNEL_NOMADWORKS_BLOCKED",
      title: "NomadWorks tasks blocked",
      message: `${blocked} task${blocked === 1 ? " is" : "s are"} in the blocked lane.`,
      at: now,
      source: "nomadworks",
    })
  }

  const channel: ChannelStatusRow = {
    id: "nomadworks:tasks",
    source: "nomadworks",
    label: "NomadWorks (tasks)",
    health: blocked > 0 || failed > 0 ? "degraded" : tasks.length === 0 ? "unknown" : "up",
    detail:
      tasks.length === 0
        ? "No task files found"
        : `${inProgress} in progress · ${blocked} blocked · ${tasks.length} total`,
    lastMessageAt: newest ? new Date(newest).toISOString() : null,
    metadata: { total: tasks.length, inProgress, blocked, failed },
  }
  return { channel, alerts }
}

export async function collectNomadWorksMonitor(): Promise<CollectorResult> {
  let tasks: TaskStatus[] = []
  try {
    tasks = await listTasks()
  } catch {
    tasks = []
  }
  const { channel, alerts } = summarizeNomadWorks(tasks)
  return { channels: [channel], conversations: normalizeNomadWorksTasks(tasks), alerts }
}

export async function fetchNomadWorksThread(taskId: string): Promise<ChannelMessage[]> {
  const resolved = resolveTaskFile(taskId)
  if (!resolved) return []
  let body = ""
  try {
    body = fs.readFileSync(resolved.filePath, "utf8")
  } catch {
    return []
  }
  const messages: ChannelMessage[] = [
    {
      id: `${taskId}:meta`,
      role: "system",
      content: `Lane: ${resolved.lane}`,
    },
    {
      id: `${taskId}:body`,
      role: "assistant",
      content: body.length > MAX_BODY_CHARS ? `${body.slice(0, MAX_BODY_CHARS)}\n…` : body,
    },
  ]
  return messages
}
