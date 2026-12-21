import fs from "fs"
import os from "os"
import path from "path"
import type { ChannelConversation, ChannelMessage, ChannelStatusRow } from "../types.js"

const DEFAULT_WA_BASE = "http://127.0.0.1:9989"

export interface WaStatusPayload {
  engine?: { live?: boolean; error?: string | null; url?: string }
  ai?: { ok?: boolean; error?: string }
  queueAlert?: { severity?: string; pending?: number; message?: string | null } | null
  stats?: { needsReview?: number; pendingDrafts?: number }
}

export interface WaConversationRow {
  chat_id: string
  channel?: string
  name?: string | null
  phone?: string | null
  status?: string
  last_message_at?: string | null
  last_message_text?: string | null
  unread_count?: number
  updated_at?: string
}

export interface WaMessageRow {
  id: number
  direction?: "in" | "out"
  author?: string
  body?: string | null
  created_at?: string
  at?: string
}

function resolveWaBase(env: NodeJS.ProcessEnv = process.env): string {
  const direct = env.WA_API_BASE?.trim() || env.WA_SIDECAR_URL?.trim()
  if (direct) return direct.replace(/\/+$/, "")
  const roots = [env.STARWORLD, env.CLI_WORKSPACE_ROOT, path.join(os.homedir(), "starworld")]
  for (const root of roots) {
    if (!root?.trim()) continue
    for (const file of [".env.local", ".env"]) {
      try {
        const line = fs
          .readFileSync(path.join(root.trim(), file), "utf8")
          .split(/\r?\n/)
          .find((l) => l.startsWith("WA_SIDECAR_URL=") || l.startsWith("WA_API_BASE="))
        if (line) {
          const value = line.split("=").slice(1).join("=").trim().replace(/^(["'])(.*)\1$/, "$2")
          if (value) return value.replace(/\/+$/, "")
        }
      } catch {
        // continue
      }
    }
  }
  return DEFAULT_WA_BASE
}

async function fetchWaJson<T>(baseUrl: string, pathname: string, fetchImpl: typeof fetch = fetch): Promise<T | null> {
  try {
    const res = await fetchImpl(`${baseUrl}${pathname}`, {
      headers: { accept: "application/json" },
      signal: AbortSignal.timeout(12_000),
    })
    if (!res.ok) return null
    return (await res.json()) as T
  } catch {
    return null
  }
}

export function normalizeWaChannels(status: WaStatusPayload | null, reachable: boolean): ChannelStatusRow[] {
  if (!reachable) {
    return [
      {
        id: "wa:inbox",
        source: "wa",
        label: "WhatsApp inbox",
        health: "down",
        detail: "Unreachable on loopback",
      },
    ]
  }

  const engineLive = status?.engine?.live === true
  const engineError = status?.engine?.error ?? undefined
  return [
    {
      id: "wa:inbox",
      source: "wa",
      label: "WhatsApp inbox (wa)",
      health: engineLive ? "up" : engineError ? "degraded" : "unknown",
      detail: engineError,
      metadata: {
        queueAlert: status?.queueAlert ?? null,
        needsReview: status?.stats?.needsReview,
        pendingDrafts: status?.stats?.pendingDrafts,
      },
    },
  ]
}

export function normalizeWaConversations(rows: WaConversationRow[]): ChannelConversation[] {
  return rows.map((row) => {
    const title = row.name?.trim() || row.phone?.trim() || row.chat_id
    return {
      id: `wa:${row.chat_id}`,
      source: "wa",
      channel: row.channel ?? "whatsapp",
      peerId: row.chat_id,
      title,
      preview: redactPreview(row.last_message_text),
      status: row.status ?? null,
      unreadCount: row.unread_count,
      lastMessageAt: row.last_message_at ?? null,
      updatedAt: row.updated_at ?? row.last_message_at ?? null,
    }
  })
}

export function normalizeWaMessages(rows: WaMessageRow[]): ChannelMessage[] {
  return rows.map((row) => ({
    id: String(row.id),
    role: mapWaAuthor(row.author, row.direction),
    content: redactPreview(row.body) ?? "",
    at: row.at ?? row.created_at ?? null,
    direction: row.direction,
  }))
}

function mapWaAuthor(author?: string, direction?: "in" | "out"): ChannelMessage["role"] {
  switch (author) {
    case "customer":
      return "customer"
    case "merchant":
      return "merchant"
    case "ai":
      return "ai"
    default:
      return direction === "in" ? "customer" : direction === "out" ? "merchant" : "unknown"
  }
}

function redactPreview(text?: string | null): string | null {
  if (!text) return null
  const trimmed = text.trim()
  if (trimmed.length <= 280) return trimmed
  return `${trimmed.slice(0, 277)}…`
}

export async function collectWaMonitor(fetchImpl: typeof fetch = fetch): Promise<{
  baseUrl: string
  reachable: boolean
  status: WaStatusPayload | null
  channels: ChannelStatusRow[]
  conversations: ChannelConversation[]
}> {
  const baseUrl = resolveWaBase()
  const healthOk = await fetchImpl(`${baseUrl}/health`, { signal: AbortSignal.timeout(5000) })
    .then((r) => r.ok)
    .catch(() => false)

  if (!healthOk) {
    return {
      baseUrl,
      reachable: false,
      status: null,
      channels: normalizeWaChannels(null, false),
      conversations: [],
    }
  }

  const [status, conversationsPayload] = await Promise.all([
    fetchWaJson<WaStatusPayload>(baseUrl, "/api/status", fetchImpl),
    fetchWaJson<{ conversations?: WaConversationRow[] }>(baseUrl, "/api/conversations", fetchImpl),
  ])

  return {
    baseUrl,
    reachable: true,
    status,
    channels: normalizeWaChannels(status, true),
    conversations: normalizeWaConversations(conversationsPayload?.conversations ?? []),
  }
}

export async function fetchWaThread(chatId: string, fetchImpl: typeof fetch = fetch): Promise<ChannelMessage[]> {
  const baseUrl = resolveWaBase()
  const encoded = encodeURIComponent(chatId)
  const payload = await fetchWaJson<{ messages?: WaMessageRow[] }>(
    baseUrl,
    `/api/conversations/${encoded}/messages?limit=80`,
    fetchImpl,
  )
  return normalizeWaMessages(payload?.messages ?? [])
}