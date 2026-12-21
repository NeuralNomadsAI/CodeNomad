import {
  resolveUltronConfig,
  type UltronConfig,
} from "../../plugins/tokidapp/concierge/ultron-client.js"
import type { ChannelConversation, ChannelMessage, ChannelStatusRow } from "../types.js"

const MONITOR_PREFIX = "/v1/ultron/monitor"

function authHeaders(config: UltronConfig): Record<string, string> {
  return config.apiKey ? { authorization: `Bearer ${config.apiKey}` } : {}
}

async function fetchJson<T>(
  config: UltronConfig,
  path: string,
  fetchImpl: typeof fetch = fetch,
): Promise<T | null> {
  try {
    const res = await fetchImpl(`${config.baseUrl}${path}`, {
      headers: { accept: "application/json", ...authHeaders(config) },
      signal: AbortSignal.timeout(12_000),
    })
    if (!res.ok) return null
    return (await res.json()) as T
  } catch {
    return null
  }
}

export interface UltronMonitorChannelsPayload {
  channels?: Array<{
    id?: string
    channel_type?: string
    label?: string
    health?: string
    detail?: string
    last_message_at?: string | null
  }>
  adapters?: Array<{ name?: string; status?: string }>
  error?: string
}

export interface UltronMonitorConversationsPayload {
  conversations?: Array<{
    channel_type?: string
    sender_id?: string
    updated_at?: string | null
    preview?: string | null
    message_count?: number
  }>
}

export interface UltronMonitorThreadPayload {
  channel?: string
  sender_id?: string
  messages?: Array<{ role?: string; content?: string; at?: string | null }>
}

export function normalizeUltronChannels(payload: UltronMonitorChannelsPayload | null, reachable: boolean): ChannelStatusRow[] {
  if (!reachable) {
    return [
      {
        id: "ultron:core",
        source: "ultron",
        label: "Ultron (Kiri)",
        health: "down",
        detail: "Unreachable on loopback",
      },
    ]
  }

  const rows: ChannelStatusRow[] = [
    {
      id: "ultron:core",
      source: "ultron",
      label: "Ultron (Kiri)",
      health: payload?.error ? "degraded" : "up",
      detail: payload?.error,
    },
  ]

  for (const ch of payload?.channels ?? []) {
    const channelType = ch.channel_type ?? ch.id ?? "unknown"
    rows.push({
      id: `ultron:${channelType}`,
      source: "ultron",
      label: ch.label ?? channelType,
      health: mapHealth(ch.health),
      detail: ch.detail,
      lastMessageAt: ch.last_message_at ?? null,
    })
  }

  return rows
}

function mapHealth(raw?: string): ChannelStatusRow["health"] {
  switch ((raw ?? "").toLowerCase()) {
    case "up":
    case "connected":
    case "ok":
      return "up"
    case "degraded":
    case "warning":
      return "degraded"
    case "down":
    case "error":
    case "disconnected":
      return "down"
    default:
      return "unknown"
  }
}

export function normalizeUltronConversations(payload: UltronMonitorConversationsPayload | null): ChannelConversation[] {
  if (!payload?.conversations?.length) return []
  return payload.conversations.map((row) => {
    const channel = row.channel_type ?? "unknown"
    const peerId = row.sender_id ?? "unknown"
    return {
      id: `ultron:${channel}:${peerId}`,
      source: "ultron",
      channel,
      peerId,
      title: peerId,
      preview: redactPreview(row.preview),
      lastMessageAt: row.updated_at ?? null,
      updatedAt: row.updated_at ?? null,
    }
  })
}

export function normalizeUltronThread(payload: UltronMonitorThreadPayload | null): ChannelMessage[] {
  if (!payload?.messages?.length) return []
  return payload.messages.map((m, index) => ({
    id: `${payload.sender_id ?? "thread"}:${index}`,
    role: mapRole(m.role),
    content: redactPreview(m.content) ?? "",
    at: m.at ?? null,
  }))
}

function mapRole(raw?: string): ChannelMessage["role"] {
  switch ((raw ?? "").toLowerCase()) {
    case "user":
      return "user"
    case "assistant":
      return "assistant"
    case "system":
      return "system"
    default:
      return "unknown"
  }
}

function redactPreview(text?: string | null): string | null {
  if (!text) return null
  const trimmed = text.trim()
  if (trimmed.length <= 280) return trimmed
  return `${trimmed.slice(0, 277)}…`
}

export async function collectUltronMonitor(
  fetchImpl: typeof fetch = fetch,
): Promise<{
  reachable: boolean
  channels: ChannelStatusRow[]
  conversations: ChannelConversation[]
}> {
  const config = resolveUltronConfig()
  const healthOk = await fetchImpl(`${config.baseUrl}/health`, {
    headers: authHeaders(config),
    signal: AbortSignal.timeout(5000),
  })
    .then((r) => r.ok)
    .catch(() => false)

  if (!healthOk) {
    return {
      reachable: false,
      channels: normalizeUltronChannels(null, false),
      conversations: [],
    }
  }

  const [channelsPayload, conversationsPayload] = await Promise.all([
    fetchJson<UltronMonitorChannelsPayload>(config, `${MONITOR_PREFIX}/channels`, fetchImpl),
    fetchJson<UltronMonitorConversationsPayload>(config, `${MONITOR_PREFIX}/conversations`, fetchImpl),
  ])

  return {
    reachable: true,
    channels: normalizeUltronChannels(channelsPayload, true),
    conversations: normalizeUltronConversations(conversationsPayload),
  }
}

export async function fetchUltronThread(
  channel: string,
  sender: string,
  fetchImpl: typeof fetch = fetch,
): Promise<ChannelMessage[]> {
  const config = resolveUltronConfig()
  const encoded = `${encodeURIComponent(channel)}/${encodeURIComponent(sender)}`
  const payload = await fetchJson<UltronMonitorThreadPayload>(
    config,
    `${MONITOR_PREFIX}/conversations/${encoded}`,
    fetchImpl,
  )
  return normalizeUltronThread(payload)
}