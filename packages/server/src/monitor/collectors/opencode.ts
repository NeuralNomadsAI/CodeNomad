import type { WorkspaceDescriptor } from "../../api-types.js"
import type { ChannelConversation, ChannelMessage, ChannelStatusRow, MonitorAlert } from "../types.js"
import { iso, textMessages, type CollectorResult } from "./shared.js"

const MAX_SESSIONS_PER_WORKSPACE = 15
const MAX_SESSIONS = 50
const FETCH_TIMEOUT_MS = 4000

export interface OpenCodeCollectorDeps {
  listWorkspaces: () => WorkspaceDescriptor[]
  getPort: (workspaceId: string) => number | undefined
  getAuthorization: (workspaceId: string) => string | undefined
  fetchImpl?: typeof fetch
}

interface OpenCodeSession {
  id: string
  title?: string
  directory?: string
  parentID?: string
  time?: { created?: number; updated?: number }
}

interface OpenCodeMessage {
  info?: { id?: string; role?: string; time?: { created?: number } }
  parts?: Array<{ type?: string; text?: string; synthetic?: boolean }>
}

async function instanceJson<T>(
  deps: OpenCodeCollectorDeps,
  workspaceId: string,
  pathname: string,
): Promise<T | null> {
  const port = deps.getPort(workspaceId)
  if (!port) return null
  const headers: Record<string, string> = { accept: "application/json" }
  const authorization = deps.getAuthorization(workspaceId)
  if (authorization) headers.authorization = authorization
  try {
    const res = await (deps.fetchImpl ?? fetch)(`http://127.0.0.1:${port}${pathname}`, {
      headers,
      signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
    })
    if (!res.ok) return null
    return (await res.json()) as T
  } catch {
    return null
  }
}

export function summarizeOpenCode(workspaces: WorkspaceDescriptor[]): { channel: ChannelStatusRow; alerts: MonitorAlert[] } {
  const ready = workspaces.filter((workspace) => workspace.status === "ready")
  const errored = workspaces.filter((workspace) => workspace.status === "error")
  const now = Date.now()

  const alerts: MonitorAlert[] = errored.map((workspace) => ({
    id: `opencode-error-${workspace.id}-${now}`,
    severity: "warning" as const,
    code: "CHANNEL_OPENCODE_WORKSPACE_ERROR",
    title: "OpenCode instance failed",
    message: `${workspace.name || workspace.path}: ${workspace.error ?? "instance reported an error"}`,
    at: now,
    source: "opencode" as const,
  }))

  let health: ChannelStatusRow["health"]
  let detail: string
  if (workspaces.length === 0) {
    health = "unknown"
    detail = "No workspaces open"
  } else if (errored.length > 0) {
    health = ready.length > 0 ? "degraded" : "down"
    detail = `${ready.length} ready · ${errored.length} failed · ${workspaces.length} open`
  } else if (ready.length === 0) {
    health = "degraded"
    detail = `${workspaces.length} starting or stopped`
  } else {
    health = "up"
    detail = `${ready.length} instance${ready.length === 1 ? "" : "s"} ready`
  }

  return {
    channel: {
      id: "opencode:instances",
      source: "opencode",
      label: "OpenCode (instances)",
      health,
      detail,
      metadata: { workspaces: workspaces.length, ready: ready.length, errored: errored.length },
    },
    alerts,
  }
}

export function normalizeOpenCodeSessions(workspace: WorkspaceDescriptor, sessions: OpenCodeSession[]): ChannelConversation[] {
  return sessions
    .filter((session) => session?.id && !session.parentID)
    .sort((a, b) => (b.time?.updated ?? 0) - (a.time?.updated ?? 0))
    .slice(0, MAX_SESSIONS_PER_WORKSPACE)
    .map((session) => ({
      id: `opencode:${workspace.id}:${session.id}`,
      source: "opencode" as const,
      channel: workspace.id,
      peerId: session.id,
      title: session.title?.trim() || session.id,
      preview: workspace.name || session.directory || workspace.path,
      status: null,
      lastMessageAt: iso(session.time?.updated ?? session.time?.created),
      updatedAt: iso(session.time?.updated ?? session.time?.created),
    }))
}

export async function collectOpenCodeMonitor(deps: OpenCodeCollectorDeps): Promise<CollectorResult> {
  const workspaces = deps.listWorkspaces()
  const { channel, alerts } = summarizeOpenCode(workspaces)

  const ready = workspaces.filter((workspace) => workspace.status === "ready")
  const perWorkspace = await Promise.all(
    ready.map(async (workspace) => {
      const sessions = await instanceJson<OpenCodeSession[]>(deps, workspace.id, "/session")
      return Array.isArray(sessions) ? normalizeOpenCodeSessions(workspace, sessions) : []
    }),
  )

  const conversations = perWorkspace
    .flat()
    .sort((a, b) => (Date.parse(b.updatedAt ?? "") || 0) - (Date.parse(a.updatedAt ?? "") || 0))
    .slice(0, MAX_SESSIONS)

  return {
    channels: [{ ...channel, lastMessageAt: conversations[0]?.lastMessageAt ?? null }],
    conversations,
    alerts,
  }
}

export async function fetchOpenCodeThread(
  deps: OpenCodeCollectorDeps,
  workspaceId: string,
  sessionId: string,
): Promise<ChannelMessage[]> {
  const rows = await instanceJson<OpenCodeMessage[]>(
    deps,
    workspaceId,
    `/session/${encodeURIComponent(sessionId)}/message?limit=80`,
  )
  if (!Array.isArray(rows)) return []
  return textMessages(
    rows.slice(-80).map((row, index) => ({
      id: row.info?.id ?? `${sessionId}:${index}`,
      role: row.info?.role === "user" ? ("user" as const) : ("assistant" as const),
      content: (row.parts ?? [])
        .filter((part) => part.type === "text" && !part.synthetic && part.text)
        .map((part) => part.text as string)
        .join("\n\n"),
      at: iso(row.info?.time?.created),
    })),
  )
}
