import type { FastifyInstance } from "fastify"
import type { ExpressionBuilder } from "kysely"
import type { StarGuardJwtHandler, StarGuardPayload } from "../../auth/starguard-jwt"
import { coerceEventType, coerceSeverity, requireAuth } from "./tokidapp-direct-helpers"
import { getTokidappDb, type TokiDAPPDB } from "../../lib/db"
import { isOwnerIdentity } from "../../auth/owner-allowlist"

/** Owners reach every task, other chat users only those they created or were assigned. */
function taskAccess(auth: StarGuardPayload) {
  return (eb: ExpressionBuilder<TokiDAPPDB, "TokiDAPPTask">) =>
    isOwnerIdentity(auth)
      ? eb.lit(true)
      : eb.or([eb("userId", "=", auth.userId), eb("assignedToUserId", "=", auth.userId)])
}

export function registerTokidappDirectTasksRoutes(app: FastifyInstance, starGuardJwtHandler?: StarGuardJwtHandler) {
  // ── Events (GET — list) ─────────────────────────────────────
  app.get("/api/tokidapp/events", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    // Admin-only check
    if (auth.role !== "ADMIN" && auth.role !== "SUPER_ADMIN") {
      reply.code(403)
      return { error: "Admin access required" }
    }

    const query = request.query as Record<string, string>
    const orchestratorId = query.orchestratorId
    const eventType = query.eventType
    const severity = query.severity
    const limit = Math.min(parseInt(query.limit || "100"), 500)

    const db = getTokidappDb()
    let baseQuery = db.selectFrom("TokiDAPPEventLog").orderBy("createdAt", "desc").limit(limit)
    if (orchestratorId) baseQuery = baseQuery.where("orchestratorId", "=", orchestratorId)
    if (eventType) baseQuery = baseQuery.where("eventType", "=", eventType)
    if (severity) baseQuery = baseQuery.where("severity", "=", severity)

    const events = await baseQuery.selectAll().execute()
    return events
  })

  // ── Events (POST — create) ──────────────────────────────────
  app.post("/api/tokidapp/events", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const body = (request.body ?? {}) as Record<string, unknown>
    const { orchestratorId, eventType, title, severity, description, metadata, nodeId } = body

    // TokiDAPPEventLog.orchestratorId is NOT NULL — an event always belongs
    // to an orchestrator run, so a missing id is a 400 rather than a 500.
    if (!orchestratorId) {
      reply.code(400)
      return { error: "orchestratorId is required" }
    }
    if (!eventType || !title) {
      reply.code(400)
      return { error: "eventType and title required" }
    }

    const db = getTokidappDb()
    const id = crypto.randomUUID()
    await db.insertInto("TokiDAPPEventLog")
      .values({
        id,
        orchestratorId: String(orchestratorId),
        nodeId: nodeId ? String(nodeId) : null,
        eventType: coerceEventType(eventType),
        severity: coerceSeverity(severity),
        title: String(title),
        description: description ? String(description) : null,
        metadata: metadata ? JSON.stringify(metadata) : null,
        correlationId: null,
        source: "codenomad-direct",
        createdAt: new Date(),
      })
      .execute()

    return { id }
  })

  // ── Tasks (GET — list) ──────────────────────────────────────
  app.get("/api/tokidapp/tasks", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const query = request.query as Record<string, string>
    const sessionId = query.sessionId
    const status = query.status

    const db = getTokidappDb()
    let baseQuery = db.selectFrom("TokiDAPPTask").where(taskAccess(auth)).orderBy("createdAt", "desc")
    if (sessionId) baseQuery = baseQuery.where("sessionId", "=", sessionId)
    if (status) baseQuery = baseQuery.where("status", "=", status)

    const tasks = await baseQuery.selectAll().execute()
    return { tasks }
  })

  // ── Tasks (POST — create) ───────────────────────────────────
  app.post("/api/tokidapp/tasks", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const body = (request.body ?? {}) as Record<string, unknown>
    const { sessionId, title, description, agentType, priority, scheduledFor, assignedToUserId } = body

    if (!sessionId || !title) {
      reply.code(400)
      return { error: "sessionId and title required" }
    }

    const db = getTokidappDb()
    const id = crypto.randomUUID()
    await db.insertInto("TokiDAPPTask")
      .values({
        id,
        sessionId: String(sessionId),
        userId: auth.userId,
        title: String(title),
        description: description ? String(description) : null,
        agentType: agentType ? String(agentType) : "OPENCODE",
        priority: typeof priority === "number" ? priority : 0,
        status: assignedToUserId ? "ASSIGNED" : "PENDING",
        assignedToUserId: assignedToUserId ? String(assignedToUserId) : null,
        scheduledFor: scheduledFor ? new Date(String(scheduledFor)) : null,
        createdAt: new Date(),
        updatedAt: new Date(),
      })
      .execute()

    return { id }
  })

  // ── Tasks (GET — by ID) ─────────────────────────────────────
  app.get("/api/tokidapp/tasks/:id", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const { id } = request.params as Record<string, string>
    const db = getTokidappDb()
    const task = await db.selectFrom("TokiDAPPTask").where("id", "=", id).where(taskAccess(auth)).selectAll().executeTakeFirst()

    if (!task) {
      reply.code(404)
      return { error: "Not found" }
    }
    return task
  })

  // ── Tasks (PUT — update) ────────────────────────────────────
  app.put("/api/tokidapp/tasks/:id", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const { id } = request.params as Record<string, string>
    const body = (request.body ?? {}) as Record<string, unknown>

    const db = getTokidappDb()
    const existing = await db.selectFrom("TokiDAPPTask").select("id").where("id", "=", id).where(taskAccess(auth)).executeTakeFirst()
    if (!existing) {
      reply.code(404)
      return { error: "Not found" }
    }

    const data: Record<string, unknown> = { updatedAt: new Date() }
    if (body.title !== undefined) data.title = String(body.title)
    if (body.status !== undefined) data.status = String(body.status)
    if (body.assignedToUserId !== undefined) data.assignedToUserId = body.assignedToUserId ? String(body.assignedToUserId) : null

    // Auto-set completedAt for terminal statuses
    const status = String(body.status || "").toUpperCase()
    if (["COMPLETED", "FAILED"].includes(status)) {
      data.completedAt = new Date()
    }

    await db.updateTable("TokiDAPPTask").set(data).where("id", "=", id).execute()
    return { ok: true }
  })

  // ── Tasks (POST — assign) ───────────────────────────────────
  app.post("/api/tokidapp/tasks/:id/assign", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const { id } = request.params as Record<string, string>
    const body = (request.body ?? {}) as Record<string, unknown>
    const { assignedToUserId } = body

    const db = getTokidappDb()
    const existing = await db.selectFrom("TokiDAPPTask").select("id").where("id", "=", id).where(taskAccess(auth)).executeTakeFirst()
    if (!existing) {
      reply.code(404)
      return { error: "Not found" }
    }

    await db.updateTable("TokiDAPPTask")
      .set({
        assignedToUserId: assignedToUserId ? String(assignedToUserId) : null,
        status: assignedToUserId ? "ASSIGNED" : "PENDING",
        updatedAt: new Date(),
      })
      .where("id", "=", id)
      .execute()

    return { ok: true }
  })

}
