import type { VoiceEngine as FallbackVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { resolveDefaultVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { WebSocketServer } from "ws"
import { findOrchestratorById, findOrchestratorBySessionId, isOwnWorkflow } from "../../lib/tokidapp-queries"
import { visionAnalyze } from "../../plugins/tokidapp/concierge/codebase-tools"

export const WORKSPACE_ROOT = process.env.CLI_WORKSPACE_ROOT || process.cwd()
export const REALTIME_ENABLED = !!process.env.OPENAI_API_KEY
export const STARGUARD_BASE = process.env.STARGUARD_BASE_URL || "https://tokenizin.com"

/**
 * Voice engine selection — 'openai' (default, backward-compatible), 'deepgram',
 * 'local', 'ornith', or 'nomadworks-pma'. The canonical union lives in
 * voice-fallback.ts and also carries the terminal 'browser' tier, which is
 * client-side only and therefore never a valid voice_start request.
 */
export type VoiceEngine = FallbackVoiceEngine
const VALID_ENGINES: Set<string> = new Set([
  "ultron",
  "openai",
  "deepgram",
  "local",
  "ornith",
  "nomadworks-pma",
])

export function parseVoiceEngine(raw: unknown): VoiceEngine {
  if (typeof raw === "string" && VALID_ENGINES.has(raw)) return raw as VoiceEngine
  return resolveDefaultVoiceEngine()
}

export function parseVoiceLocale(raw: unknown): "en" | "id" | "auto" {
  if (raw === "id" || raw === "auto" || raw === "en") return raw
  return "en"
}

/** Public tunnel URL for constructing blob proxy URLs that OpenAI can fetch.
 *  The tunnel has the blob proxy route and doesn't require JWT auth. */
export const TUNNEL_PUBLIC_URL = (process.env.TUNNEL_PUBLIC_URL || "https://chat.tokenizin.com").replace(/\/+$/, "")

/** TokiDAPPEventType is a Postgres enum — unknown labels raise 22P02. */
const VALID_DB_EVENT_TYPES = new Set([
  "ORCHESTRATOR_CREATED", "ORCHESTRATOR_GREETED", "INTENT_CLASSIFIED",
  "DAG_BUILT", "NODE_STARTED", "NODE_COMPLETED", "NODE_FAILED",
  "NODE_RETRY", "NODE_SKIPPED", "APPROVAL_REQUESTED", "APPROVAL_APPROVED",
  "APPROVAL_REJECTED", "APPROVAL_EXPIRED", "BROADCAST_SENT",
  "LIFECYCLE_PHASE", "ERROR", "HEALING_ACTION", "WORKFLOW_COMPLETED",
])
const VALID_DB_SEVERITIES = new Set(["DEBUG", "INFO", "WARN", "ERROR", "CRITICAL"])

export function toDbEventType(raw: unknown): string {
  const v = String(raw ?? "").toUpperCase()
  return VALID_DB_EVENT_TYPES.has(v) ? v : "LIFECYCLE_PHASE"
}

export function toDbSeverity(raw: unknown): string {
  const v = String(raw ?? "").toUpperCase()
  return VALID_DB_SEVERITIES.has(v) ? v : "INFO"
}

/** WS registry keys (tokidapp_*, voice_*) — not StarWorld TokiDAPPSession ids. */
export function isWsTransportSessionKey(id: string): boolean {
  return id.startsWith("tokidapp_") || id.startsWith("voice_")
}

export function resolveStarworldSessionId(boundDbSessionId: string | null): string | null {
  if (!boundDbSessionId || isWsTransportSessionKey(boundDbSessionId)) return null
  return boundDbSessionId
}

async function lookupOrchestratorIdForDbSession(dbSessionId: string): Promise<string | null> {
  try {
    const session = await findOrchestratorBySessionId(dbSessionId)
    return session?.id ?? null
  } catch {
    return null
  }
}

export async function sendOrchestratorStateForSession(
  wsSessionId: string,
  dbSessionId: string | null,
  orchestratorSessions: Map<string, string>,
  socketRef: { send: (msg: string) => void },
  /** Set for a chat user who is not an owner: they only get their own workflow. */
  guestId: string | null,
): Promise<void> {
  let orchestratorId = orchestratorSessions.get(wsSessionId) ?? null
  if (!orchestratorId) {
    const starworldSessionId = resolveStarworldSessionId(dbSessionId)
    if (starworldSessionId) {
      orchestratorId = await lookupOrchestratorIdForDbSession(starworldSessionId)
      if (orchestratorId) orchestratorSessions.set(wsSessionId, orchestratorId)
    }
  }
  if (!orchestratorId) return
  try {
    if (guestId !== null && !(await isOwnWorkflow(orchestratorId, guestId))) return
    const data = await findOrchestratorById(orchestratorId)
    if (data) {
      socketRef.send(JSON.stringify({ type: "orchestrator_state", ...data }))
    }
  } catch { /* ignore */ }
}

/**
 * Parse a file-attachment context message for image proxy URLs and auto-analyze
 * them via vision API. Returns the enriched content with vision analysis prepended,
 * or the original content if no images are found.
 *
 * The file context message format (from TokiDAPPChatPanel.tsx) is:
 *   [File attachment: image.png (/api/.../proxy?blobUrl=...) — image. ...]
 */
export async function enrichAttachmentWithVision(content: string): Promise<string> {
  if (!content.startsWith("[File attachment:")) return content

  // Extract proxy URLs for images: "(url) — image"
  const imageRegex = /\((\/api\/tokidapp\/files\/proxy\?blobUrl=[^)]+)\)\s*—\s*image/gi
  const urls: string[] = []
  let match: RegExpExecArray | null
  while ((match = imageRegex.exec(content)) !== null) {
    urls.push(match[1])
  }

  if (urls.length === 0) return content

  // Limit to first 3 images to keep latency reasonable
  const imagesToAnalyze = urls.slice(0, 3)
  const results: string[] = []

  for (let i = 0; i < imagesToAnalyze.length; i++) {
    const relativeUrl = imagesToAnalyze[i]
    // Resolve against tunnel URL so OpenAI can fetch the image
    // (the tunnel has the blob proxy route and doesn't require JWT auth)
    const fullUrl = `${TUNNEL_PUBLIC_URL}${relativeUrl}`
    try {
      const analysis = await visionAnalyze(
        fullUrl,
        "Describe this image briefly. What kind of content is it? If it contains text, read it. If it's a diagram or chart, explain its structure.",
      )
      results.push(`[Image ${i + 1}: ${analysis}]`)
    } catch (err) {
      results.push(`[Image ${i + 1}: (vision analysis unavailable)]`)
    }
  }

  // Prepend analysis, keep original attachment info for context
  const visionBlock = `Auto-vision analysis of attached image(s):\n${results.join("\n\n")}`
  return `${visionBlock}\n\n${content}`
}

export const tokidappWss = new WebSocketServer({ noServer: true })

// ── CodeNomad Voice Realtime WebSocket ─────────────────────

export const voiceWss = new WebSocketServer({ noServer: true })

export interface VoiceRealtimeSocket {
  send: (msg: string) => void
  close: (code?: number, reason?: string) => void
}
