/**
 * Session binding, orchestration, approvals, deploys, NomadWorks tasks and
 * interactive prompts: the messages the TokiDAPP and voice sockets have in common.
 */
import { isWsTransportSessionKey, resolveStarworldSessionId, sendOrchestratorStateForSession, STARGUARD_BASE, WORKSPACE_ROOT } from "./tokidapp-shared"
import { getUserIdFromSessionId, type WsSocketRef } from "../ws-socket-registry"
import { isOwnSession, mayAnswerApproval } from "../../lib/tokidapp-queries"
import { bridge } from "./nomadworks-bridge"
import { gitCommitPush, triggerVercelDeploy } from "../../plugins/tokidapp/concierge/codebase-tools"
import { handleOrchestrateMessage } from "./tokidapp-orchestrate"
import { APPROVAL_REFUSED, resolveApproval, submitApprovalDecision } from "../../plugins/tokidapp/orchestrator/approval-queue"
import { approveDestructive, OWNER_ONLY_MESSAGE } from "../../plugins/tokidapp/concierge/voice-tool-guard"
import { resolvePrompt } from "../../plugins/tokidapp/concierge/interactive-session"

/** What a connected chat or voice socket keeps between messages. */
export interface SocketContext {
  sessionId: string
  socketRef: WsSocketRef
  /** Owners may deploy, commit, read files and so on; other chat users may not. */
  isOwner: boolean
  /** StarWorld DB session, once the client has bound one. */
  dbSessionId: string | null
  /** Set while a guest's right to a chat session is looked up; later messages wait for it, to keep their order. */
  checking?: Promise<void>
  orchestratorSessions: Map<string, string>
  /** NomadWorks task ID → stop watching it. */
  taskWatchers: Map<string, () => void>
}

/** Whether this socket may use a StarWorld chat session. A failed lookup counts as a no. */
export async function maySocketUseSession(ctx: SocketContext, dbSessionId: string): Promise<boolean> {
  return ctx.isOwner || await isOwnSession(dbSessionId, getUserIdFromSessionId(ctx.sessionId) ?? "").catch(() => false)
}

/** Handles `msg` if it is a workspace message; returns whether it was one. */
export function handleWorkspaceMessage(ctx: SocketContext, msg: any): boolean {
  const { sessionId, socketRef, orchestratorSessions, taskWatchers } = ctx
  const guestId = ctx.isOwner ? null : getUserIdFromSessionId(sessionId) ?? ""

  if (msg.type === "session_bind" && msg.sessionId) {
    const candidate = String(msg.sessionId).trim()
    if (!candidate || isWsTransportSessionKey(candidate)) {
      socketRef.send(JSON.stringify({
        type: "error",
        content: "session_bind requires StarWorld DB sessionId",
      }))
      return true
    }
    const bind = () => {
      ctx.dbSessionId = candidate
      socketRef.send(JSON.stringify({ type: "session_bound", sessionId: candidate }))
    }
    if (ctx.isOwner) {
      bind()
      return true
    }
    ctx.checking = maySocketUseSession(ctx, candidate).then((allowed) => {
      if (allowed) return bind()
      ctx.dbSessionId = null
      socketRef.send(JSON.stringify({ type: "error", content: "This chat session does not exist or is not yours." }))
    })
    return true
  }

  if (msg.type === "orchestrate" && msg.intent) {
    handleOrchestrateMessage(
      sessionId,
      ctx.dbSessionId,
      msg.intent as string,
      (msg.context as Record<string, unknown>) || {},
      socketRef,
      orchestratorSessions,
      ctx.isOwner,
    )
    return true
  }

  if (msg.type === "approval_decision" && msg.approvalId) {
    // Resolve an approval decision in real-time
    ;(async () => {
      const decision = msg.decision as string
      if (decision === "approve" || decision === "reject") {
        // A failed lookup counts as a no
        const allowed = guestId === null
          || await mayAnswerApproval(String(msg.approvalId), guestId).catch(() => false)
        if (!allowed) {
          socketRef.send(JSON.stringify({ type: "error", content: APPROVAL_REFUSED }))
          return
        }

        resolveApproval(
          msg.approvalId as string,
          decision === "approve" ? "approved" : "rejected",
        )

        // Also persist to StarGuard
        await submitApprovalDecision(
          msg.approvalId as string,
          decision as "approve" | "reject",
          msg.comment as string | undefined,
        )

        socketRef.send(JSON.stringify({
          type: "approval_update",
          approvalId: msg.approvalId,
          status: decision === "approve" ? "APPROVED" : "REJECTED",
        }))
      }
    })()
    return true
  }

  if (msg.type === "dag_query") {
    // Return current DAG state
    ;(async () => {
      await sendOrchestratorStateForSession(sessionId, ctx.dbSessionId, orchestratorSessions, socketRef, guestId)
    })()
    return true
  }

  if (msg.type === "deploy" && msg.commitMsg) {
    if (!ctx.isOwner) {
      socketRef.send(JSON.stringify({ type: "deploy_status", status: "failed", commitMsg: msg.commitMsg, logs: OWNER_ONLY_MESSAGE }))
      return true
    }
    ;(async () => {
      const question = `Commit all changes as "${msg.commitMsg}", push them and deploy to production?`
      if (!(await approveDestructive("trigger_deploy", question, (outgoing) => socketRef.send(outgoing)))) {
        socketRef.send(JSON.stringify({ type: "deploy_status", status: "cancelled", commitMsg: msg.commitMsg }))
        return
      }
      const gitResult = await gitCommitPush(String(msg.commitMsg), WORKSPACE_ROOT, STARGUARD_BASE, (outgoing) => socketRef.send(outgoing))
      socketRef.send(JSON.stringify({ type: "deploy_status", status: "committed", commitMsg: msg.commitMsg, commitHash: gitResult }))

      const deployResult = await triggerVercelDeploy(WORKSPACE_ROOT, (outgoing) => socketRef.send(outgoing))
      socketRef.send(JSON.stringify({ type: "deploy_status", status: deployResult.includes("failed") ? "failed" : "building", logs: deployResult }))
    })()
    return true
  }

  if (msg.type === "nomadworks_invoke") {
    if (!ctx.isOwner) {
      socketRef.send(JSON.stringify({ type: "error", content: OWNER_ONLY_MESSAGE }))
      return true
    }
    ;(async () => {
      try {
        const starworldSessionId = resolveStarworldSessionId(ctx.dbSessionId)
        if (!starworldSessionId) {
          socketRef.send(JSON.stringify({
            type: "error",
            content: "StarWorld session not bound. Reconnect TokiDAPP from StarGuard.",
          }))
          return
        }
        const result = await bridge.createTaskFile({
          intent: msg.intent || "",
          agentType: msg.agentType,
          track: msg.track,
          context: (msg.context as Record<string, unknown>) || {},
          sessionId: starworldSessionId,
          complexity: msg.complexity as "tiny" | "standard" | "complex" | undefined,
        })
        socketRef.send(JSON.stringify({ type: "nomadworks_task_status", ...result, status: "created" }))

        // Start watching for task status changes and stream updates back to client.
        // onStatus auto-evicts from taskWatchers; signal enables AbortController cleanup.
        const unwatch = bridge.watchTask(
          result.taskId,
          (outgoing) => socketRef.send(outgoing),
          () => { taskWatchers?.delete(result.taskId ?? "") },
        )
        taskWatchers?.set(result.taskId ?? "", unwatch)
      } catch (err) {
        socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_invoke failed: ${(err as Error).message}` }))
      }
    })()
    return true
  }

  if ((msg.type === "nomadworks_status" || msg.type === "nomadworks_list") && !ctx.isOwner) {
    socketRef.send(JSON.stringify({ type: "error", content: OWNER_ONLY_MESSAGE }))
    return true
  }

  if (msg.type === "nomadworks_status") {
    ;(async () => {
      try {
        const status = await bridge.readTaskStatus(msg.taskId as string)
        if (status) {
          socketRef.send(JSON.stringify({ type: "nomadworks_task_status", ...status }))
        } else {
          socketRef.send(JSON.stringify({ type: "error", content: `Task ${msg.taskId} not found` }))
        }
      } catch (err) {
        socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_status failed: ${(err as Error).message}` }))
      }
    })()
    return true
  }

  if (msg.type === "nomadworks_list") {
    ;(async () => {
      try {
        const sessionId = msg.sessionId as string | undefined
        const tasks = await bridge.listTasks(sessionId)
        socketRef.send(JSON.stringify({
          type: "nomadworks_list",
          tasks,
        }))
      } catch (err) {
        socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_list failed: ${(err as Error).message}` }))
      }
    })()
    return true
  }

  if (msg.type === "interactive_response") {
    if (!msg.promptId || typeof msg.promptId !== "string") {
      socketRef.send(JSON.stringify({ type: "error", content: "interactive_response requires promptId" }))
      return true
    }
    try {
      const resolved = resolvePrompt(msg.promptId, (msg.response as Record<string, unknown>) || {})
      socketRef.send(JSON.stringify({
        type: "interactive_response_ack",
        promptId: msg.promptId,
        status: resolved ? "resolved" : "not_found",
      }))
    } catch (err) {
      socketRef.send(JSON.stringify({
        type: "error",
        content: `interactive_response failed: ${(err as Error).message}`,
      }))
    }
    return true
  }

  return false
}
