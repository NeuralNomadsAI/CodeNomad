import fs from "fs"
import os from "os"
import path from "path"
import type { ChannelConversation, ChannelMessage, ChannelStatusRow } from "../types.js"

const DEFAULT_WA_BASE = "http://127.0.0.1:9989"

export interface WaStatusPayload {
  engine?: {
    live?: boolean
    error?: string | null
    url?: string
    session?: { id?: string; name?: string; status?: string; lastActive?: string | null } | null
  }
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

/** Read the first of `keys` found in the process env, then the starworld .env.local/.env files. */
function resolveStarworldEnv(keys: string[], env: NodeJS.ProcessEnv = process.env): string | undefined {
  for (const key of keys) {
    const direct = env[key]?.trim()
    if (direct) return direct
  }
  const roots = [env.STARWORLD, env.CLI_WORKSPACE_ROOT, path.join(os.homedir(), "starworld")]
  for (const root of roots) {
    if (!root?.trim()) continue
    for (const file of [".env.local", ".env"]) {
      try {
        const lines = fs.readFileSync(path.join(root.trim(), file), "utf8").split(/\r?\n/)
        for (const key of keys) {
          const line = lines.find((l) => l.startsWith(`${key}=`))
          if (!line) continue
          const value = line.split("=").slice(1).join("=").trim().replace(/^(["'])(.*)\1$/, "$2")
          if (value) return value
        }
      } catch {
        // continue
      }
    }
  }
  return undefined
}

function resolveWaBase(env: NodeJS.ProcessEnv = process.env): string {
  const value = resolveStarworldEnv(["WA_API_BASE", "WA_SIDECAR_URL"], env)
  return value ? value.replace(/\/+$/, "") : DEFAULT_WA_BASE
}

/** Read-only loopback token accepted by wa (wa/src/monitor-token.ts); without it wa answers 401. */
function resolveWaMonitorToken(env: NodeJS.ProcessEnv = process.env): string | undefined {
  return resolveStarworldEnv(["WA_MONITOR_TOKEN"], env)
}

type WaFetch<T> = { ok: true; data: T } | { ok: false; status: number }

async function fetchWaJson<T>(baseUrl: string, pathname: string, fetchImpl: typeof fetch = fetch): Promise<WaFetch<T>> {
  try {
    const headers: Record<string, string> = { accept: "application/json" }
    const token = resolveWaMonitorToken()
    if (token) headers.authorization = `Bearer ${token}`
    const res = await fetchImpl(`${baseUrl}${pathname}`, { headers, signal: AbortSignal.timeout(12_000) })
    if (!res.ok) return { ok: false, status: res.status }
    return { ok: true, data: (await res.json()) as T }
  } catch {
    return { ok: false, status: 0 }
  }
}

async function probe(url: string, fetchImpl: typeof fetch, timeoutMs = 5000): Promise<boolean> {
  return fetchImpl(url, { signal: AbortSignal.timeout(timeoutMs) })
    .then((r) => r.ok)
    .catch(() => false)
}

export function normalizeWaChannels(
  status: WaStatusPayload | null,
  reachable: boolean,
  opts: { authRequired?: boolean; publicOk?: boolean | null } = {},
): ChannelStatusRow[] {
  if (!reachable) {
    return [
      {
        id: "wa:inbox",
        source: "wa",
        label: "WhatsApp inbox (wa)",
        health: "down",
        detail: "Unreachable on loopback",
      },
    ]
  }

  const label = "WhatsApp inbox (wa)"
  const metadata = {
    queueAlert: status?.queueAlert ?? null,
    needsReview: status?.stats?.needsReview,
    pendingDrafts: status?.stats?.pendingDrafts,
    publicOk: opts.publicOk ?? null,
  }

  if (!status) {
    return [
      {
        id: "wa:inbox",
        source: "wa",
        label,
        health: opts.authRequired ? "degraded" : "unknown",
        detail: opts.authRequired
          ? "Process is up, but wa rejected the monitor (401). Set WA_MONITOR_TOKEN in starworld/.env.local and restart wa."
          : "Process is up, but status could not be read.",
        metadata,
      },
    ]
  }

  const session = status.engine?.session ?? null
  const sessionName = session?.name ? `"${session.name}"` : "session"
  let health: ChannelStatusRow["health"]
  let detail: string | undefined
  if (status.engine?.live === true) {
    health = "up"
    detail = `WhatsApp ${sessionName} connected`
  } else if (session) {
    health = "down"
    detail = `WhatsApp ${sessionName} is ${session.status ?? "not connected"} — re-pair it in the OpenWA dashboard`
  } else if (status.engine?.error) {
    health = "degraded"
    detail = status.engine.error
  } else {
    health = "unknown"
    detail = "No WhatsApp session reported by the engine"
  }
  if (health === "up" && status.ai && status.ai.ok === false) {
    health = "degraded"
    detail = `${detail}; AI drafting offline${status.ai.error ? ` (${status.ai.error})` : ""}`
  }
  if (opts.publicOk === false) {
    if (health === "up") health = "degraded"
    detail = `${detail ?? ""}${detail ? "; " : ""}wa.tokenizin.com is not reachable through the tunnel`
  }

  return [{ id: "wa:inbox", source: "wa", label, health, detail, metadata }]
}

/** One row for a service that has a loopback port and a public tunnel hostname. */
export function tunnelChannelRow(input: {
  id: string
  label: string
  localOk: boolean
  publicOk: boolean | null
  publicHost: string
}): ChannelStatusRow {
  const { id, label, localOk, publicOk, publicHost } = input
  if (!localOk) {
    return { id, source: "wa", label, health: "down", detail: "Unreachable on loopback", metadata: { publicOk } }
  }
  if (publicOk === false) {
    return {
      id,
      source: "wa",
      label,
      health: "degraded",
      detail: `Running locally, but ${publicHost} is not reachable through the tunnel`,
      metadata: { publicOk },
    }
  }
  return {
    id,
    source: "wa",
    label,
    health: "up",
    detail: publicOk ? publicHost : "Running locally",
    metadata: { publicOk },
  }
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

const ENGINE_LOCAL = "http://127.0.0.1:2785"
const OPENWA_SIDECAR_LOCAL = "http://127.0.0.1:9963"

/** Tunnel reachability: any HTTP answer below 500 means the hostname routes (a 401 is still a live service). */
async function probePublic(url: string, fetchImpl: typeof fetch): Promise<boolean | null> {
  if (process.env.CHANNEL_MONITOR_PUBLIC_PROBES === "0") return null
  return fetchImpl(url, { signal: AbortSignal.timeout(6000), redirect: "manual" })
    .then((r) => r.status < 500)
    .catch(() => false)
}

export async function collectWaMonitor(fetchImpl: typeof fetch = fetch): Promise<{
  baseUrl: string
  reachable: boolean
  authRequired: boolean
  status: WaStatusPayload | null
  channels: ChannelStatusRow[]
  conversations: ChannelConversation[]
}> {
  const baseUrl = resolveWaBase()
  const [healthOk, engineOk, sidecarOk, waPublic, enginePublic, sidecarPublic] = await Promise.all([
    probe(`${baseUrl}/health`, fetchImpl),
    probe(`${ENGINE_LOCAL}/api/health`, fetchImpl),
    probe(`${OPENWA_SIDECAR_LOCAL}/health`, fetchImpl),
    probePublic("https://wa.tokenizin.com/health", fetchImpl),
    probePublic("https://whatsapp.tokenizin.com/api/health", fetchImpl),
    probePublic("https://openwa.tokenizin.com/health", fetchImpl),
  ])

  const infra: ChannelStatusRow[] = [
    tunnelChannelRow({
      id: "wa:engine",
      label: "OpenWA engine",
      localOk: engineOk,
      publicOk: enginePublic,
      publicHost: "whatsapp.tokenizin.com",
    }),
    tunnelChannelRow({
      id: "wa:sidecar",
      label: "OpenWA sidecar",
      localOk: sidecarOk,
      publicOk: sidecarPublic,
      publicHost: "openwa.tokenizin.com",
    }),
  ]

  if (!healthOk) {
    return {
      baseUrl,
      reachable: false,
      authRequired: false,
      status: null,
      channels: [...normalizeWaChannels(null, false), ...infra],
      conversations: [],
    }
  }

  const [statusRes, conversationsRes] = await Promise.all([
    fetchWaJson<WaStatusPayload>(baseUrl, "/api/status", fetchImpl),
    fetchWaJson<{ conversations?: WaConversationRow[] }>(baseUrl, "/api/conversations", fetchImpl),
  ])
  const status = statusRes.ok ? statusRes.data : null
  const authRequired = !statusRes.ok && statusRes.status === 401

  return {
    baseUrl,
    reachable: true,
    authRequired,
    status,
    channels: [...normalizeWaChannels(status, true, { authRequired, publicOk: waPublic }), ...infra],
    conversations: normalizeWaConversations(conversationsRes.ok ? (conversationsRes.data.conversations ?? []) : []),
  }
}

export async function fetchWaThread(chatId: string, fetchImpl: typeof fetch = fetch): Promise<ChannelMessage[]> {
  const baseUrl = resolveWaBase()
  const payload = await fetchWaJson<{ messages?: WaMessageRow[] }>(
    baseUrl,
    `/api/monitor/messages/${encodeURIComponent(chatId)}?limit=80`,
    fetchImpl,
  )
  return normalizeWaMessages(payload.ok ? (payload.data.messages ?? []) : [])
}
