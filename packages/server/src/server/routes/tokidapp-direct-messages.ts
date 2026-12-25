import type { FastifyInstance } from "fastify"
import type { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { findMessagesBySessionPaginated, setSessionTitleFromFirstMessage } from "../../lib/tokidapp-queries"
import { getTokidappDb } from "../../lib/db"
import { mapRole } from "../../lib/message-role"
import { mayUseSession, requireAuth } from "./tokidapp-direct-helpers"

export function registerTokidappDirectMessagesRoutes(app: FastifyInstance, starGuardJwtHandler?: StarGuardJwtHandler) {
  // ── Messages (POST — save messages) ────────────────────────
  app.post("/api/tokidapp/messages", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth || typeof auth !== "object") return auth
    const body = (request.body ?? {}) as Record<string, unknown>

    const inputs = Array.isArray(body) ? body : [body]
    if (inputs.length === 0) {
      reply.code(400)
      return { error: "No messages provided" }
    }

    const sessionId = inputs[0].sessionId
    if (!sessionId || typeof sessionId !== "string") {
      reply.code(400)
      return { error: "sessionId is required" }
    }

    for (const id of new Set(inputs.map((input) => String(input.sessionId)))) {
      if (await mayUseSession(auth, id)) continue
      reply.code(404)
      return { error: "Session not found" }
    }

    const db = getTokidappDb()
    const now = new Date()
    const saved: string[] = []
    let hasFirstUserMessage = false

    for (const input of inputs) {
      try {
        const id = crypto.randomUUID()
        await db.insertInto("TokiDAPPMessage")
          .values({
            id,
            sessionId: String(input.sessionId),
            role: mapRole(String(input.role)),
            content: String(input.content),
            toolCallId: input.toolCallId ? String(input.toolCallId) : null,
            toolName: input.toolName ? String(input.toolName) : null,
            toolStatus: input.toolStatus ? String(input.toolStatus) : null,
            metadata: input.metadata ? JSON.stringify(input.metadata) : null,
            createdAt: input.createdAt ? new Date(String(input.createdAt)) : now,
            contentType: input.contentType ? String(input.contentType) : "text",
          })
          .execute()
        saved.push(id)
        if (mapRole(String(input.role)) === "USER") {
          hasFirstUserMessage = true
        }
      } catch (err) {
        console.error("[direct-messages] Failed to save:", err)
      }
    }

    // Auto-set title from first user message
    if (hasFirstUserMessage && saved.length > 0) {
      await setSessionTitleFromFirstMessage(sessionId)
    }

    return { saved: saved.length, total: inputs.length }
  })

  // ── Messages (GET — retrieve by session) ───────────────────
  app.get("/api/tokidapp/messages", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth || typeof auth !== "object") return auth
    const query = request.query as Record<string, string>
    const sessionId = query.sessionId

    if (!sessionId || !(await mayUseSession(auth, sessionId))) {
      return { messages: [], total: 0 }
    }

    const limit = Math.min(parseInt(query.limit || "500"), 1000)
    const offset = parseInt(query.offset || "0")

    const result = await findMessagesBySessionPaginated(sessionId, limit, offset)
    return result
  })

  // ── Attention — pending approvals/tasks ────────────────────
  app.get("/api/tokidapp/attention", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth || typeof auth !== "object") return auth
    const userId = auth.userId

    const db = getTokidappDb()
    const query = request.query as Record<string, string>
    const sessionFilter = query.sessionId

    // Get user's active sessions
    let sessionsQuery = db.selectFrom("TokiDAPPSession")
      .select(["id", "title"])
      .where("userId", "=", userId)
      .where("status", "=", "ACTIVE")
    if (sessionFilter) {
      sessionsQuery = sessionsQuery.where("id", "=", sessionFilter)
    }
    const sessions = await sessionsQuery.execute()

    const items: Array<{
      id: string
      kind: string
      title: string
      sessionId?: string
      source: string
      status: string
    }> = []

    // For each session, get orchestrator approvals and tasks
    for (const session of sessions) {
      // Get orchestrators for this session
      const orchestrators = await db.selectFrom("TokiDAPPOrchestratorSession")
        .select("id")
        .where("sessionId", "=", session.id)
        .execute()

      for (const orch of orchestrators) {
        const approvals = await db.selectFrom("TokiDAPPApprovalRequest")
          .select(["id", "title", "status"])
          .where("orchestratorId", "=", orch.id)
          .where("status", "=", "PENDING")
          .execute()

        for (const approval of approvals) {
          items.push({
            id: approval.id,
            kind: "approve",
            title: approval.title || "Approval required",
            sessionId: session.id,
            source: "approval",
            status: approval.status || "PENDING",
          })
        }
      }

      // Get pending tasks
      const tasks = await db.selectFrom("TokiDAPPTask")
        .select(["id", "title", "status"])
        .where("sessionId", "=", session.id)
        .execute()

      for (const task of tasks) {
        const status = String(task.status || "").toUpperCase()
        if (["PENDING", "ASSIGNED", "IN_PROGRESS"].includes(status)) {
          items.push({
            id: task.id,
            kind: "continue",
            title: task.title || "Task pending",
            sessionId: session.id,
            source: "task",
            status: task.status || "PENDING",
          })
        }
      }
    }

    return { items, total: items.length }
  })

}
