import type { DAGDefinition, DAGNode, ExecutionCallbacks } from "../../plugins/tokidapp/orchestrator/types"
import { REALTIME_ENABLED, resolveStarworldSessionId, toDbEventType, toDbSeverity } from "./tokidapp-shared"
import { buildLifecycleDAG, executeDAG } from "../../plugins/tokidapp/orchestrator/dag-engine"
import { createApprovalRequest, waitForApprovalDecision } from "../../plugins/tokidapp/orchestrator/approval-queue"
import { approveDestructive, requiresOwner } from "../../plugins/tokidapp/concierge/voice-tool-guard"
import { createEvent, createOrchestratorSession } from "../../lib/tokidapp-queries"

// ── Orchestrate Message Handler ──────────────────────────────

export async function handleOrchestrateMessage(
  wsSessionId: string,
  dbSessionId: string | null,
  intent: string,
  context: Record<string, unknown>,
  socketRef: { send: (msg: string) => void },
  orchestratorSessions: Map<string, string>,
  isOwner: boolean,
): Promise<void> {
  try {
    const starworldSessionId = resolveStarworldSessionId(dbSessionId)
    if (!starworldSessionId) {
      socketRef.send(JSON.stringify({
        type: "error",
        content: "StarWorld session not bound. Reconnect TokiDAPP from StarGuard.",
      }))
      return
    }

    const orchestratorId = crypto.randomUUID()
    try {
      await createOrchestratorSession({
        id: orchestratorId,
        sessionId: starworldSessionId,
        status: "ACTIVE",
      })
    } catch {
      socketRef.send(JSON.stringify({ type: "error", content: "Failed to create orchestrator session" }))
      return
    }
    orchestratorSessions.set(wsSessionId, orchestratorId)

    socketRef.send(JSON.stringify({ type: "orchestrator_state", orchestratorId, status: "created", voiceMode: REALTIME_ENABLED }))

    // Build DAG from intent
    const { nodes, phases } = buildLifecycleDAG(
      (context.intentType as string) || "QUERY_INFO",
      intent,
      (context.entities as Record<string, string>) || {},
    )

    const dag: DAGDefinition = {
      id: `dag_${Date.now()}`,
      nodes,
      createdAt: new Date().toISOString(),
    }

    socketRef.send(JSON.stringify({
      type: "message",
      content: `Analyzing: ${phases.join(" → ")}`,
    }))

    // Callbacks stream progress back via socketRef
    const callbacks: ExecutionCallbacks = {
      onNodeStart: (node: DAGNode) => {
        socketRef.send(JSON.stringify({
          type: "dag_node_status",
          nodeId: node.title,
          nodeName: node.title,
          status: "RUNNING",
          progress: 0,
        }))
      },
      onNodeComplete: (node: DAGNode) => {
        socketRef.send(JSON.stringify({
          type: "dag_node_status",
          nodeId: node.title,
          nodeName: node.title,
          status: "COMPLETED",
          progress: 100,
          output: node.toolOutput,
        }))
      },
      onNodeFail: (node: DAGNode, error: string) => {
        socketRef.send(JSON.stringify({
          type: "dag_node_status",
          nodeId: node.title,
          nodeName: node.title,
          status: "FAILED",
          progress: 0,
          error,
        }))
      },
      authorizeTool: async (tool) => {
        if (requiresOwner(tool) && !isOwner) return false
        return approveDestructive(tool, `Run "${tool}" for: ${intent}?`, (outgoing) => socketRef.send(outgoing))
      },
      onApprovalRequired: async (node: DAGNode, ctx: Record<string, unknown>) => {
        const approvalId = await createApprovalRequest(
          orchestratorId,
          node,
          ctx,
          (node.metadata?.assignedToUserId as string) || undefined,
        )

        socketRef.send(JSON.stringify({
          type: "approval_request",
          approvalId,
          title: node.title,
          context: ctx,
          nodeId: node.title,
        }))

        const decision = await waitForApprovalDecision(approvalId)

        socketRef.send(JSON.stringify({
          type: "approval_update",
          approvalId,
          status: decision === "approved" ? "APPROVED" : "REJECTED",
        }))

        return decision
      },
      onBroadcast: (channel: string, event: string, data: unknown) => {
        socketRef.send(JSON.stringify({
          type: "broadcast",
          channel,
          event,
          data,
        }))
      },
      onCausalGraphUpdate: (nodes, edges) => {
        socketRef.send(JSON.stringify({
          type: "causal_graph_update",
          causalNodes: nodes,
          causalEdges: edges,
        }))
      },
      onLog: (eventType: string, severity: string, title: string, metadata?: Record<string, unknown>) => {
        socketRef.send(JSON.stringify({
          type: "event_log",
          eventType,
          severity,
          summary: title,
          metadata,
          timestamp: new Date().toISOString(),
        }))

        // Also persist event to DB (fire-and-forget, non-fatal)
        createEvent({
          id: crypto.randomUUID(),
          orchestratorId,
          eventType: toDbEventType(eventType),
          severity: toDbSeverity(severity),
          title: title || "Orchestrator event",
          metadata,
        }).catch((e: Error) => {
          console.error("[tokidapp] Failed to create event:", e.message)
        })
      },
    }

    // Execute the DAG
    const result = await executeDAG(orchestratorId, dag, callbacks)

    socketRef.send(JSON.stringify({
      type: "orchestrator_state",
      orchestratorId,
      status: result.success ? "completed" : "failed",
      result: {
        success: result.success,
        completedNodes: result.completedNodes,
        failedNodes: result.failedNodes,
        skippedNodes: result.skippedNodes,
        totalNodes: result.totalNodes,
        durationMs: result.durationMs,
      },
    }))

    if (result.success) {
      socketRef.send(JSON.stringify({
        type: "voice_task_complete",
        content: `Your workflow finished. ${result.completedNodes} steps completed. Would you like a quick overview, or should I fast-track the next planned tasks?`,
        completedNodes: result.completedNodes,
        durationMs: result.durationMs,
      }))
      socketRef.send(JSON.stringify({
        type: "message",
        content: `✅ Orchestration complete! ${result.completedNodes} tasks completed in ${(result.durationMs / 1000).toFixed(1)}s.`,
      }))
    } else {
      socketRef.send(JSON.stringify({
        type: "error",
        content: `Orchestration finished with errors: ${result.failedNodes} failed, ${result.skippedNodes} skipped. ${result.error || ""}`,
      }))
    }
  } catch (e) {
    socketRef.send(JSON.stringify({
      type: "error",
      content: `Orchestration error: ${(e as Error).message}`,
    }))
  }
}
