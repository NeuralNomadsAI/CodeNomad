import { bridge } from "./nomadworks-bridge"
import { findAgent } from "../../plugins/tokidapp/concierge/command-registry"
import { OWNER_ONLY_MESSAGE } from "../../plugins/tokidapp/concierge/voice-tool-guard"
import { resolveStarworldSessionId } from "./tokidapp-shared"

// ── Agent-Aware Routing Helper ──────────────────────────────

/** Route a message to a specific NomadWorks agent type.
  *  Creates a task file via the bridge and streams status updates.
  *  Stores the unwatch function in taskWatchers when provided for proper cleanup. */
export async function handleAgentRouting(
  agentType: string,
  content: string,
  dbSessionId: string | null,
  send: (msg: string) => void,
  isOwner: boolean,
  taskWatchers?: Map<string, () => void>,
): Promise<void> {
  if (!isOwner) {
    send(JSON.stringify({ type: 'message', content: OWNER_ONLY_MESSAGE }))
    return
  }

  const starworldSessionId = resolveStarworldSessionId(dbSessionId)
  if (!starworldSessionId) {
    send(JSON.stringify({
      type: 'error',
      content: 'Session not bound. Reconnect TokiDAPP from StarGuard.',
    }))
    return
  }

  // ── Agent availability check ──
  const agent = findAgent(agentType)
  if (!agent) {
    send(JSON.stringify({
      type: 'error',
      content: `Unknown agent: "@${agentType}". Use /agent to list available agents.`,
    }))
    return
  }

  try {
    const result = await bridge.createTaskFile({
      intent: content,
      agentType,
      context: {},
      sessionId: starworldSessionId,
      initialStage: "thinking",
      initialMessage: "Creating task and analyzing request...",
    })
    send(JSON.stringify({
      type: 'nomadworks_task_status',
      ...result,
      status: 'created',
      agentType,
      progress_stage: "thinking",
      progress_message: "Creating task and analyzing request...",
    }))
     // Start watching for task status changes — store unwatch for cleanup.
    // onStatus callback auto-evicts from taskWatchers so the Map doesn't leak.
    const unwatch = bridge.watchTask(
      result.taskId,
      (outgoing) => send(outgoing),
      () => { taskWatchers?.delete(result.taskId) },
    )
    if (taskWatchers) {
      taskWatchers.set(result.taskId, unwatch)
    }
  } catch (err) {
    send(JSON.stringify({
      type: 'error',
      content: `Agent routing failed: ${(err as Error).message}`,
    }))
  }
}
