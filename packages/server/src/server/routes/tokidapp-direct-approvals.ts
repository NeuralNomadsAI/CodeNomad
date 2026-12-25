import type { FastifyInstance } from "fastify"
import type { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { getTokidappDb } from "../../lib/db"
import { mayUseSession, requireAuth } from "./tokidapp-direct-helpers"
import { isOwnerIdentity } from "../../auth/owner-allowlist"
import { isOwnSession, isOwnWorkflow, mayAnswerApproval, mayViewApproval } from "../../lib/tokidapp-queries"
import { APPROVAL_REFUSED } from "../../plugins/tokidapp/orchestrator/approval-queue"

export function registerTokidappDirectApprovalsRoutes(app: FastifyInstance, starGuardJwtHandler?: StarGuardJwtHandler) {
  // ── Causal Graph (GET — list) ───────────────────────────────
  app.get("/api/tokidapp/causal-graph", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const query = request.query as Record<string, string>
    const sessionId = query.sessionId
    const orchestratorId = query.orchestratorId

    if (!sessionId && !orchestratorId) {
      reply.code(400)
      return { error: "sessionId or orchestratorId required" }
    }

    if (!isOwnerIdentity(auth)
      && ((sessionId && !(await isOwnSession(sessionId, auth.userId)))
        || (orchestratorId && !(await isOwnWorkflow(orchestratorId, auth.userId))))) {
      return { nodes: [], total: 0 }
    }

    const db = getTokidappDb()
    let nodeQuery = db.selectFrom("CausalNodeRecord").orderBy("createdAt", "asc")
    if (sessionId) nodeQuery = nodeQuery.where("sessionId", "=", sessionId)
    if (orchestratorId) nodeQuery = nodeQuery.where("orchestratorId", "=", orchestratorId)

    const nodes = await nodeQuery.selectAll().execute()

    // Fetch edges for each node
    const nodesWithEdges = await Promise.all(
      nodes.map(async (node) => {
        const outgoingEdges = await db.selectFrom("CausalEdgeRecord")
          .where("sourceNodeId", "=", node.id)
          .selectAll()
          .execute()
        const incomingEdges = await db.selectFrom("CausalEdgeRecord")
          .where("targetNodeId", "=", node.id)
          .selectAll()
          .execute()
        return { ...node, outgoingEdges, incomingEdges }
      })
    )

    return { nodes: nodesWithEdges, total: nodesWithEdges.length }
  })

  // ── Context System Prompt (PUT) ─────────────────────────────
  app.put("/api/tokidapp/context/system-prompt", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const body = (request.body ?? {}) as Record<string, unknown>
    const { sessionId, systemPrompt, reset } = body

    if (!sessionId) {
      reply.code(400)
      return { error: "sessionId required" }
    }

    const db = getTokidappDb()
    const session = await db.selectFrom("TokiDAPPSession")
      .select(["id", "metadata"])
      .where("id", "=", String(sessionId))
      .executeTakeFirst()

    if (!session || !(await mayUseSession(auth, session.id))) {
      reply.code(404)
      return { error: "Session not found" }
    }

    // Parse existing metadata
    let metadata: Record<string, unknown> = {}
    if (session.metadata) {
      try {
        metadata = JSON.parse(String(session.metadata))
      } catch {
        metadata = {}
      }
    }

    if (reset || !systemPrompt) {
      delete metadata.systemPromptOverride
    } else {
      metadata.systemPromptOverride = String(systemPrompt)
    }

    await db.updateTable("TokiDAPPSession")
      .set({ metadata: JSON.stringify(metadata), updatedAt: new Date() })
      .where("id", "=", String(sessionId))
      .execute()

    return { ok: true }
  })

  // ── Approvals (POST — create) ───────────────────────────────
  app.post("/api/tokidapp/approvals", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const body = (request.body ?? {}) as Record<string, unknown>
    const { orchestratorId, title, description, assignedToUserId } = body

    if (!orchestratorId || !title) {
      reply.code(400)
      return { error: "orchestratorId and title required" }
    }

    const db = getTokidappDb()
    const id = crypto.randomUUID()
    await db.insertInto("TokiDAPPApprovalRequest")
      .values({
        id,
        orchestratorId: String(orchestratorId),
        nodeId: null,
        title: String(title),
        description: description ? String(description) : null,
        status: "PENDING",
        priority: 0,
        assignedToUserId: assignedToUserId ? String(assignedToUserId) : null,
        createdAt: new Date(),
        updatedAt: new Date(),
      })
      .execute()

    return { id, status: "PENDING" }
  })

  // ── Approvals (GET — by ID) ─────────────────────────────────
  app.get("/api/tokidapp/approvals/:id", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const { id } = request.params as Record<string, string>
    const db = getTokidappDb()
    const approval = await db.selectFrom("TokiDAPPApprovalRequest")
      .where("id", "=", id)
      .selectAll()
      .executeTakeFirst()

    if (!approval || (!isOwnerIdentity(auth) && !(await mayViewApproval(id, auth.userId)))) {
      reply.code(404)
      return { error: "Not found" }
    }
    return approval
  })

  // ── Approvals (PUT — update decision) ───────────────────────
  app.put("/api/tokidapp/approvals/:id", async (request, reply) => {
    const auth = await requireAuth(request, reply, starGuardJwtHandler)
    if (!auth) return

    const { id } = request.params as Record<string, string>
    const body = (request.body ?? {}) as Record<string, unknown>
    const { status, comment } = body

    if (!status || !["APPROVED", "REJECTED", "CANCELLED"].includes(String(status))) {
      reply.code(400)
      return { error: "status must be APPROVED, REJECTED, or CANCELLED" }
    }

    const db = getTokidappDb()
    const existing = await db.selectFrom("TokiDAPPApprovalRequest")
      .select(["id", "status", "orchestratorId"])
      .where("id", "=", id)
      .executeTakeFirst()

    if (!existing) {
      reply.code(404)
      return { error: "Not found" }
    }

    if (!isOwnerIdentity(auth) && !(await mayAnswerApproval(id, auth.userId))) {
      reply.code(403)
      return { error: APPROVAL_REFUSED }
    }

    if (existing.status !== "PENDING") {
      reply.code(409)
      return { error: `Approval already ${existing.status}` }
    }

    const decidedAt = new Date()
    await db.updateTable("TokiDAPPApprovalRequest")
      .set({
        status: String(status),
        decision: String(status),
        comment: comment ? String(comment) : null,
        decidedByUserId: auth.userId,
        decidedAt,
        updatedAt: decidedAt,
      })
      .where("id", "=", id)
      .execute()

    // Log the decision event. orchestratorId is NOT NULL, so it comes from the
    // approval row rather than being left null.
    await db.insertInto("TokiDAPPEventLog")
      .values({
        id: crypto.randomUUID(),
        orchestratorId: existing.orchestratorId,
        nodeId: null,
        eventType: String(status) === "APPROVED"
          ? "APPROVAL_APPROVED"
          : String(status) === "REJECTED"
            ? "APPROVAL_REJECTED"
            : "APPROVAL_EXPIRED",
        severity: "INFO",
        title: `Approval ${status}`,
        description: comment ? String(comment) : null,
        metadata: JSON.stringify({ approvalId: id, status, comment, decidedBy: auth.userId }),
        correlationId: id,
        source: "codenomad-direct",
        createdAt: decidedAt,
      })
      .execute()

    return { ok: true, status }
  })

}
