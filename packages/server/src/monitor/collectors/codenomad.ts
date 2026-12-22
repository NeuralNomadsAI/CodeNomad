import type { HistoryMessage, LocalSession, LocalEngineStore } from "../../local-engine/store.js"
import type { ChannelConversation, ChannelMessage, ChannelStatusRow } from "../types.js"
import { clip, iso, textMessages, type CollectorResult } from "./shared.js"

const MAX_SESSIONS = 30

export interface CodeNomadCollectorDeps {
  store: Pick<LocalEngineStore, "listSessions" | "readHistory">
  /** Keys of sessions with a turn running right now (the local engine's `activeRuns`). */
  isRunning: (sessionId: string) => boolean
  startedAt?: number
}

export function lastMessagePreview(messages: HistoryMessage[]): string | null {
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    const preview = clip(messages[i]?.text)
    if (preview) return preview
  }
  return null
}

export function normalizeCodeNomadSessions(
  sessions: LocalSession[],
  deps: Pick<CodeNomadCollectorDeps, "isRunning"> & { preview: (id: string) => string | null },
): ChannelConversation[] {
  return sessions.slice(0, MAX_SESSIONS).map((session) => {
    const running = deps.isRunning(session.id)
    const status = running ? "running" : session.workflow?.status ?? null
    return {
      id: `codenomad:${session.id}`,
      source: "codenomad" as const,
      channel: "local-engine",
      peerId: session.id,
      title: session.title?.trim() || session.id,
      preview: deps.preview(session.id) ?? session.folder,
      status,
      lastMessageAt: iso(session.updatedAt),
      updatedAt: iso(session.updatedAt),
    }
  })
}

/** CodeNomad itself: the server is up if this runs; the channel is its local chat engine's sessions. */
export function collectCodeNomadMonitor(deps: CodeNomadCollectorDeps): CollectorResult {
  let sessions: LocalSession[] = []
  let error: string | null = null
  try {
    sessions = deps.store.listSessions(undefined, { includeTasks: false })
  } catch (err) {
    error = err instanceof Error ? err.message : String(err)
  }

  const running = sessions.filter((session) => deps.isRunning(session.id)).length
  const conversations = normalizeCodeNomadSessions(sessions, {
    isRunning: deps.isRunning,
    preview: (id) => {
      try {
        return lastMessagePreview(deps.store.readHistory(id))
      } catch {
        return null
      }
    },
  })

  const channel: ChannelStatusRow = {
    id: "codenomad:server",
    source: "codenomad",
    label: "CodeNomad (local engine)",
    health: error ? "degraded" : "up",
    detail: error ?? `${sessions.length} session${sessions.length === 1 ? "" : "s"}, ${running} running`,
    lastMessageAt: conversations[0]?.lastMessageAt ?? null,
    metadata: { sessions: sessions.length, running },
  }

  return {
    channels: [channel],
    conversations,
    alerts: error
      ? [
          {
            id: `codenomad-store-${Date.now()}`,
            severity: "warning",
            code: "CHANNEL_CODENOMAD_STORE",
            title: "Local engine store unreadable",
            message: error,
            at: Date.now(),
            source: "codenomad",
          },
        ]
      : [],
  }
}

export function fetchCodeNomadThread(
  store: Pick<LocalEngineStore, "readHistory">,
  sessionId: string,
): ChannelMessage[] {
  const history = store.readHistory(sessionId).slice(-80)
  return textMessages(
    history.map((message) => ({
      id: message.id,
      role: message.role === "user" ? "user" : "assistant",
      content: message.text,
      at: iso(message.createdAt),
    })),
  )
}
