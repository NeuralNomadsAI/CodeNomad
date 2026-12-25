import type { FastifyInstance, FastifyRequest } from "fastify"
import { REALTIME_ENABLED, STARGUARD_BASE, WORKSPACE_ROOT } from "./tokidapp-shared"
import type { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { mayUseSession, readGuest } from "./tokidapp-direct-helpers"
import { uploadedFileHeaders } from "./tokidapp-uploads"
import { addLocalRecording, getLocalRecordings } from "./local-recordings"
import { createOrchestratorSession, createRecording, createSessionAutoId, ensureUserExists, findApprovalsByOrchestrator, findOrchestratorById, findRecordingsBySession, isOwnWorkflow, mayAnswerApproval } from "../../lib/tokidapp-queries"
import fs from "fs"
import { getTokidappSocket, tokidappSessionId } from "../ws-socket-registry"
import { getWorkflowDefinitions } from "./tokidapp-workflows"
import { gitCommitPush, triggerVercelDeploy } from "../../plugins/tokidapp/concierge/codebase-tools"
import os from "os"
import path from "path"
import { resolveVoiceWsUrl } from "../../lib/tokidapp/voice-ws-url"
import { isDestructiveVoiceTool } from "../../plugins/tokidapp/concierge/voice-tool-guard"
import { APPROVAL_REFUSED, submitApprovalDecision } from "../../plugins/tokidapp/orchestrator/approval-queue"
import { z } from "zod"

// ── Routes ────────────────────────────────────────────────────

export function registerTokidappRoutes(app: FastifyInstance, starGuardJwtHandler?: StarGuardJwtHandler) {
  // Proxy: serve workflow definitions from StarGuard with local cache
  app.get("/api/tokidapp/workflows", async () => {
    const workflows = await getWorkflowDefinitions()
    return { version: 1, updatedAt: new Date().toISOString().split("T")[0], workflows, digitalAssets: [] }
  })

  // Health / status
  app.get("/api/tokidapp/status", async () => {
    // Check OpenAI API connectivity if key is configured
    let openaiStatus = "not_configured"
    if (REALTIME_ENABLED) {
      try {
        const response = await fetch("https://api.openai.com/v1/models", {
          method: "HEAD",
          headers: { Authorization: `Bearer ${process.env.OPENAI_API_KEY}` },
          signal: AbortSignal.timeout(5000),
        })
        openaiStatus = response.ok ? "reachable" : `error_${response.status}`
      } catch (e) {
        openaiStatus = "unreachable"
      }
    }
    return {
      status: "ok",
      activeSockets: 0, // computed by StarGuard // TODO: restore active socket count via registry
      workspaceRoot: WORKSPACE_ROOT,
      vercelCliAvailable: true,
      realtimeEnabled: REALTIME_ENABLED,
      openaiApiStatus: openaiStatus,
    }
  })

  // Session creation — direct DB call (no :8548 proxy)
  // Creates a TokiDAPPSession row and returns a WebSocket URL for the Realtime voice loop.
  app.post("/api/tokidapp/session", async (request, reply) => {
    try {
      const authHeader = (request.headers.authorization ?? "") as string
      const token = authHeader.startsWith("Bearer ") ? authHeader.slice(7) : ""

      if (!token) {
        reply.code(401)
        return { error: "Unauthorized" }
      }

      if (!starGuardJwtHandler) {
        reply.code(503)
        return { error: "Auth not configured" }
      }

      const payload = await starGuardJwtHandler.verify(token)
      if (!payload) {
        reply.code(401)
        return { error: "Invalid or expired token" }
      }

      const userId = payload.userId
      if (!userId) {
        reply.code(401)
        return { error: "Invalid token payload" }
      }

      // Ensure User row exists (FK safety net for cross-environment JWTs)
      await ensureUserExists(
        userId,
        payload.walletAddress,
        payload.role,
        payload.email,
      )

      // Create session row
      const sessionId = await createSessionAutoId(userId)

      // Mint WS URL pointing back at CodeNomad's voice WebSocket
      const wsUrl = await resolveVoiceWsUrl(token)

      return { sessionId, wsUrl }
    } catch (error) {
      request.log.error({ err: error }, "TokiDAPP session creation failed")
      reply.code(500)
      return { error: "Session creation failed" }
    }
  })

  // Deploy shortcut (HTTP POST, no WebSocket needed)
  const DeployBodySchema = z.object({
    commitMsg: z.string().min(1),
    // Nobody can be asked over HTTP, so the caller states that a person approved this deploy
    approved: z.boolean().optional(),
  })

  app.post("/api/tokidapp/deploy", async (request, reply) => {
    try {
      const body = DeployBodySchema.parse(request.body ?? {})
      if (!body.approved && isDestructiveVoiceTool("trigger_deploy")) {
        reply.code(403)
        return { error: "This commits, pushes and deploys to production. Send approved: true once a person has approved it." }
      }
      const send = (msg: string) => {} // no-op for HTTP path
      const gitResult = await gitCommitPush(body.commitMsg, WORKSPACE_ROOT, STARGUARD_BASE, send)
      const deployResult = await triggerVercelDeploy(WORKSPACE_ROOT, send)
      return { git: gitResult, deploy: deployResult }
    } catch (error) {
      request.log.error({ err: error }, "TokiDAPP deploy failed")
      reply.code(500)
      return { error: (error as Error).message }
    }
  })

  // WS session info
  const SessionQuerySchema = z.object({
    token: z.string().min(1),
  })

  app.get("/api/tokidapp/ws/info", async (request, reply) => {
    try {
      const query = SessionQuerySchema.parse(request.query)
      return { sessionId: tokidappSessionId(query.token), active: !!getTokidappSocket(tokidappSessionId(query.token)) }
    } catch {
      reply.code(400)
      return { error: "token required" }
    }
  })

  // ── Recording Routes ───────────────────────────────────────
  // The client uploads audio directly to Vercel Blob; we store metadata here.

  app.post("/api/tokidapp/recordings", async (request, reply) => {
    try {
      const { blobUrl: rawBlobUrl, sessionId, duration } = (request.body ?? {}) as Record<string, unknown>
      if (!rawBlobUrl || typeof rawBlobUrl !== "string") {
        reply.code(400)
        return { error: "blobUrl is required" }
      }

      const safeSessionId: string = typeof sessionId === "string" ? sessionId : "unknown"
      const guest = await readGuest(request, starGuardJwtHandler)
      if (guest && !(await mayUseSession(guest, safeSessionId))) {
        reply.code(404)
        return { error: "Session not found" }
      }
      // `duration` on the wire is MILLISECONDS — same contract the portal's own
      // /api/tokidapp/recordings route uses, where it is assigned straight to
      // durationMs. Clients that count in seconds must convert before posting;
      // this route deliberately does not guess.
      const safeDurationMs: number = typeof duration === "number" ? duration : typeof duration === "string" ? Number(duration) || 0 : 0

      // Build recording object
      const recording = {
        id: crypto.randomUUID(),
        blobUrl: rawBlobUrl as string,
        sessionId: safeSessionId,
        durationMs: safeDurationMs,
      }

      // Persist to DB (non-fatal if unreachable)
      try {
        await createRecording({
          id: recording.id,
          sessionId: recording.sessionId,
          blobUrl: recording.blobUrl,
          durationMs: recording.durationMs,
          mimeType: 'audio/webm',
        })
      } catch (dbErr) {
        request.log.warn({ err: dbErr }, 'DB unavailable, recording persisted locally only')
      }

      // Persist locally so recordings survive server restarts
      addLocalRecording({
        id: recording.id,
        sessionId: recording.sessionId,
        blobUrl: recording.blobUrl,
        durationMs: recording.durationMs,
        createdAt: new Date().toISOString(),
      })

      return recording
    } catch (error) {
      request.log.error({ err: error }, "Failed to save recording")
      reply.code(500)
      return { error: "Failed to save recording" }
    }
  })

  app.get("/api/tokidapp/recordings", async (request, reply) => {
    try {
      const query = request.query as Record<string, string>
      const sessionId = query.sessionId

      if (!sessionId) {
        return { recordings: [] }
      }
      const guest = await readGuest(request, starGuardJwtHandler)
      if (guest && !(await mayUseSession(guest, sessionId))) return { recordings: [] }

      // Try DB first; fall back to local store if unavailable
      try {
        const dbRecordings = await findRecordingsBySession(sessionId)
        return { recordings: dbRecordings }
      } catch {
        request.log.warn("DB unavailable, reading recordings from local store")
      }

      // Fall back to locally-persisted recordings
      const localRecordings = getLocalRecordings(sessionId)
      return { recordings: localRecordings }
    } catch {
      // Even on unexpected errors, return empty rather than 500
      return { recordings: [] }
    }
  })

  // ── Translation Route (EN ↔ ID) ────────────────────────────

  app.post("/api/tokidapp/translate", async (request, reply) => {
    try {
      const { text, source, target } = (request.body ?? {}) as Record<string, string>
      if (!text) {
        reply.code(400)
        return { error: "text is required" }
      }

      const apiKey = process.env.OPENAI_API_KEY
      const xaiKey = process.env.XAI_API_KEY

      if (!apiKey && !xaiKey) {
        // No translation provider available — return original text
        return { translation: text }
      }

      // Prefer OpenAI; fall back to Grok/xAI when OpenAI key is unavailable
      const useGrok = !apiKey && !!xaiKey
      const baseUrl = useGrok ? (process.env.XAI_BASE_URL || "https://api.x.ai/v1") : "https://api.openai.com/v1"
      const model = useGrok ? (process.env.VOICE_PMA_GROK_MODEL || "grok-2-latest") : "gpt-4o-mini"
      const authHeader = useGrok ? `Bearer ${xaiKey}` : `Bearer ${apiKey}`

      const response = await fetch(`${baseUrl}/chat/completions`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: authHeader,
        },
        body: JSON.stringify({
          model,
          messages: [
            {
              role: "system",
              content: `You are a translator. Translate the following text from ${source || "en"} to ${target || "id"}. Return ONLY the translated text, no explanations, no quotes.`,
            },
            {
              role: "user",
              content: text,
            },
          ],
          max_tokens: 200,
        }),
      })

      if (!response.ok) {
        request.log.error({ status: response.status }, "Translation API failed")
        return { translation: text }
      }

      const data = await response.json() as { choices?: Array<{ message?: { content?: string } }> }
      const translation = data?.choices?.[0]?.message?.content?.trim() ?? text
      return { translation }
    } catch (error) {
      request.log.error({ err: error }, "Translation failed")
      return { translation: (request.body as Record<string, string>)?.text ?? "" }
    }
  })

  /** The caller's user ID if they are not an owner. */
  const guestId = async (request: FastifyRequest): Promise<string | null> => {
    const guest = await readGuest(request, starGuardJwtHandler)
    return guest && (guest.userId ?? "")
  }

  // ── Orchestrator Routes ────────────────────────────────────

  app.post("/api/tokidapp/orchestrator", async (request, reply) => {
    try {
      const { sessionId } = (request.body || {}) as Record<string, unknown>
      const safeSessionId = typeof sessionId === "string" ? sessionId : ""

      const orchId = crypto.randomUUID()
      await createOrchestratorSession({
        id: orchId,
        sessionId: safeSessionId,
        status: "ACTIVE",
      })

      return { id: orchId, status: "ACTIVE" }
    } catch (error) {
      reply.code(500)
      return { error: (error as Error).message }
    }
  })

  app.get("/api/tokidapp/orchestrator/:id", async (request, reply) => {
    try {
      const { id } = request.params as Record<string, string>
      const guest = await guestId(request)
      const result = guest === null || (await isOwnWorkflow(id, guest)) ? await findOrchestratorById(id) : null
      if (!result) {
        reply.code(404)
        return { error: "Not found" }
      }
      return result
    } catch (error) {
      reply.code(500)
      return { error: (error as Error).message }
    }
  })

  // ── Approval Routes ────────────────────────────────────────

  app.get("/api/tokidapp/approvals", async (request, reply) => {
    try {
      const query = request.query as Record<string, string>
      if (query.orchestratorId) {
        const approvals = await findApprovalsByOrchestrator(query.orchestratorId)
        const guest = await guestId(request)
        if (guest === null || (await isOwnWorkflow(query.orchestratorId, guest))) return approvals
        return approvals.filter((approval) => approval.assignedToUserId === guest)
      }
      return []
    } catch {
      reply.code(500)
      return { error: "Failed to fetch approvals" }
    }
  })

  app.post("/api/tokidapp/approvals/:id/approve", async (request, reply) => {
    try {
      const { id } = request.params as Record<string, string>
      const { comment } = (request.body || {}) as Record<string, string>
      const guest = await guestId(request)
      if (guest !== null && !(await mayAnswerApproval(id, guest))) {
        reply.code(403)
        return { error: APPROVAL_REFUSED }
      }
      const success = await submitApprovalDecision(id, "approve", comment)
      if (!success) {
        reply.code(409)
        return { error: "Could not approve" }
      }
      return { approved: id }
    } catch (error) {
      reply.code(500)
      return { error: (error as Error).message }
    }
  })

  app.post("/api/tokidapp/approvals/:id/reject", async (request, reply) => {
    try {
      const { id } = request.params as Record<string, string>
      const { comment } = (request.body || {}) as Record<string, string>
      const guest = await guestId(request)
      if (guest !== null && !(await mayAnswerApproval(id, guest))) {
        reply.code(403)
        return { error: APPROVAL_REFUSED }
      }
      const success = await submitApprovalDecision(id, "reject", comment)
      if (!success) {
        reply.code(409)
        return { error: "Could not reject" }
      }
      return { rejected: id }
    } catch (error) {
      reply.code(500)
      return { error: (error as Error).message }
    }
  })

  // ── File Blob Proxy ─────────────────────────────────────────
  // Proxies private Vercel Blob files so they can be accessed from:
  //   - Browser <img>/<video> tags served through the tunnel
  //   - OpenAI Vision API (via vision_analyze tool)
  //   - OpenAI Realtime API (via input_image items)
  // Uses BLOB_READ_WRITE_TOKEN to fetch from Vercel Blob's private store.
  app.get("/api/tokidapp/files/proxy", async (request, reply) => {
    const query = request.query as { blobUrl?: string }
    if (!query.blobUrl) {
      reply.code(400)
      return { error: "blobUrl query parameter is required" }
    }

    // local:// scheme: serve from local file storage
    if (query.blobUrl.startsWith("local://")) {
      try {
        const localPath = query.blobUrl.slice("local://".length)
        // localPath is expected to be {sessionId}/{filename}
        const uploadsDir = path.join(os.homedir(), ".config", "codenomad", "uploads")
        const normalized = path.normalize(localPath).replace(/^(\.\.(\/|\\|$))+/, "")
        const filePath = path.join(uploadsDir, normalized)

        if (!filePath.startsWith(uploadsDir) || !fs.existsSync(filePath)) {
          reply.code(404)
          return { error: "File not found" }
        }

        const ext = path.extname(filePath).toLowerCase()
        const mimeMap: Record<string, string> = {
          ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg",
          ".gif": "image/gif", ".webp": "image/webp", ".svg": "image/svg+xml",
          ".bmp": "image/bmp", ".pdf": "application/pdf", ".docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
          ".doc": "application/msword", ".xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
          ".xls": "application/vnd.ms-excel", ".txt": "text/plain", ".csv": "text/csv",
          ".json": "application/json", ".xml": "application/xml", ".md": "text/markdown",
          ".mp4": "video/mp4", ".webm": "video/webm", ".mp3": "audio/mpeg", ".wav": "audio/wav",
          ".zip": "application/zip", ".tar": "application/x-tar", ".gz": "application/gzip",
        }
        const contentType = mimeMap[ext] || "application/octet-stream"

        return reply
          .type(contentType)
          .headers({
            "Cache-Control": "private, max-age=3600",
            ...uploadedFileHeaders(filePath),
          })
          .send(fs.readFileSync(filePath))
      } catch (error) {
        request.log.error({ err: error }, "Local file proxy failed")
        reply.code(500)
        return { error: "Failed to serve local file" }
      }
    }

    // Vercel Blob URL (deprecated): proxy from blob storage via auth token.
    // New uploads use local:// URLs from the upload-local endpoint.
    // Keep this handler for backward compatibility with existing Vercel Blob files.
    if (!query.blobUrl.includes("blob.vercel-storage.com")) {
      reply.code(400)
      return { error: "Invalid blob URL" }
    }

    request.log.warn({ blobUrl: query.blobUrl.slice(0, 60) }, "[files/proxy] Deprecated Vercel Blob proxy used — existing file served via blob.vercel-storage.com")

    const token = process.env.BLOB_READ_WRITE_TOKEN
    if (!token) {
      request.log.error("BLOB_READ_WRITE_TOKEN not configured")
      reply.code(500)
      return { error: "Blob proxy not configured" }
    }

    try {
      const res = await fetch(query.blobUrl, {
        headers: { Authorization: `Bearer ${token}` },
        signal: AbortSignal.timeout(15_000),
      })

      if (!res.ok) {
        request.log.error({ status: res.status, blobUrl: query.blobUrl.slice(0, 80) }, "Blob fetch failed")
        reply.code(res.status === 404 ? 404 : 502)
        return { error: `Blob fetch failed: ${res.status}` }
      }

      const contentType = res.headers.get("content-type") || "application/octet-stream"
      const arrayBuffer = await res.arrayBuffer()

      return reply
        .type(contentType)
        .headers({
          "Cache-Control": "private, max-age=3600",
          "X-Content-Type-Options": "nosniff",
        })
        .send(Buffer.from(arrayBuffer))
    } catch (error) {
      request.log.error({ err: error }, "Blob proxy fetch failed")
      reply.code(502)
      return { error: "Failed to fetch blob" }
    }
  })
}
