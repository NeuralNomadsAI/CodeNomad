import { STAGE_TO_STATUS, TODO_DIR, VALID_STAGES, isTerminalStatus, normalizeStatus, progressBus, resolveTaskFile } from "./nomadworks-bridge-model"
import type { AgentProgressStage } from "./nomadworks-bridge-model"
import YAML from "yaml"
import fs from "fs"
import { parseTaskFile } from "./nomadworks-bridge-tasks"
import path from "path"

/**
 * Create a causal graph update from a task's status and its dependencies.
 */
export async function streamCausalUpdate(
  taskId: string,
  sessionId: string,
  send: (msg: string) => void,
): Promise<void> {
  const filePath = path.join(TODO_DIR, `${taskId}.md`)

  if (!fs.existsSync(filePath)) {
    console.warn(`[nomadworks-bridge] Cannot stream causal update for ${taskId}: file not found`)
    return
  }

  try {
    const content = fs.readFileSync(filePath, "utf-8")
    const status = parseTaskFile(content, taskId)
    if (!status) {
      console.warn(`[nomadworks-bridge] Cannot parse task file for ${taskId}`)
      return
    }

    const node = {
      id: `nomadworks-${taskId}`,
      nodeType: "Evidence" as const,
      label: status.title || taskId,
      description: `Status: ${status.status}`,
      status: status.status,
      sourceStepId: sessionId,
    }

    const edges: Array<{ sourceId: string; targetId: string; label: string; description?: string }> = []
    const dependsOn = (status as any).dependsOn as string[] | undefined
    if (Array.isArray(dependsOn)) {
      for (const dep of dependsOn) {
        edges.push({
          sourceId: dep,
          targetId: `nomadworks-${taskId}`,
          label: "REQUIRES",
          description: `${taskId} depends on ${dep}`,
        })
      }
    }

    send(
      JSON.stringify({
        type: "nomadworks_causal_update",
        causalNodes: [node],
        causalEdges: edges,
      }),
    )

    console.log(`[nomadworks-bridge] Causal update sent for ${taskId}`)
  } catch (err) {
    console.error(`[nomadworks-bridge] Failed to stream causal update for ${taskId}:`, err)
  }
}

/**
 * Update the progress fields in a task file's YAML frontmatter.
 * This is called by the PMA agent as it progresses through task stages.
 *
 * After writing to disk for persistence, emits an event to the in-memory
 * ProgressEventBus so WebSocket subscribers receive the update immediately
 * without waiting for the fs.watch polling round-trip.
 *
 * fs.watch remains as a fallback for file changes that bypass this function
 * (external editor, git operations, agent writes from another instance).
 */
export function updateTaskProgress(
  taskId: string,
  stage: AgentProgressStage,
  message: string,
  pct?: number,
): void {
  if (!VALID_STAGES.has(stage)) {
    console.warn(
      `[nomadworks-bridge] Rejected unknown stage "${stage}" for ${taskId}. ` +
        `Valid stages: ${[...VALID_STAGES].join(", ")}`,
    )
    return
  }

  const resolved = resolveTaskFile(taskId)
  if (!resolved) {
    console.warn(`[nomadworks-bridge] Cannot update progress for ${taskId}: file not found`)
    return
  }
  const { filePath, lane } = resolved

  try {
    const content = fs.readFileSync(filePath, "utf-8")
    const match = content.match(/^---\n([\s\S]*?)\n---/)

    if (!match) {
      console.warn(`[nomadworks-bridge] Cannot parse frontmatter for ${taskId}`)
      return
    }

    const frontmatter = YAML.parse(match[1])
    if (!frontmatter || typeof frontmatter !== "object") return

    // The stage the agent reports IS the state transition — record it as
    // `status` too, or the task stays "created" forever at 100% and no
    // subscriber can ever tell that it finished.
    const nextStatus = STAGE_TO_STATUS[stage]
    const prevStatus = normalizeStatus(frontmatter.status, lane)

    frontmatter.progress_stage = stage
    frontmatter.progress_message = message
    frontmatter.progress_pct =
      pct ?? (stage === "complete" ? 100 : (frontmatter.progress_pct ?? 0))
    frontmatter.status = nextStatus
    frontmatter.updatedAt = new Date().toISOString()
    if (isTerminalStatus(nextStatus)) {
      frontmatter.completedAt = frontmatter.completedAt || frontmatter.updatedAt
    }

    // Rebuild the file with updated frontmatter
    const newFrontmatter = YAML.stringify(frontmatter, {
      lineWidth: 0,
      indent: 2,
    })

    const bodyAfterFrontmatter = content.slice(match[0].length)
    const newContent = `---\n${newFrontmatter}---${bodyAfterFrontmatter}`
    fs.writeFileSync(filePath, newContent, "utf-8")

    console.log(`[nomadworks-bridge] Progress update for ${taskId}: ${stage} — ${message}`)

    // ── Emit to in-memory event bus ──
    // Subscribers (watchTask handlers) receive this directly, bypassing fs.watch.
    // The rawPayload is pre-serialized so WS sends are zero-cost.
    const rawPayload = JSON.stringify({
      type: "agent_progress",
      taskId,
      agentType: (frontmatter.agentType as string) || "developer",
      sessionId: (frontmatter.sessionId as string) || "",
      title: (frontmatter.title as string) || "",
      stepId: `${taskId}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      stage,
      content: message,
      pct: frontmatter.progress_pct,
      status: nextStatus,
      previousStatus: prevStatus,
      statusChanged: prevStatus !== nextStatus,
      terminal: isTerminalStatus(nextStatus),
      lane,
      timestamp: frontmatter.updatedAt,
    })
    progressBus.emit({
      taskId,
      type: "agent_progress",
      stage,
      message,
      pct: frontmatter.progress_pct,
      rawPayload,
    })

    // Also emit a nomadworks_task_status event for status-polling subscribers
    const taskStatusPayload = JSON.stringify({
      type: "nomadworks_task_status",
      taskId,
      status: nextStatus,
      previousStatus: prevStatus,
      statusChanged: prevStatus !== nextStatus,
      terminal: isTerminalStatus(nextStatus),
      lane,
      title: (frontmatter.title as string) || "",
      agentType: (frontmatter.agentType as string) || "developer",
      sessionId: (frontmatter.sessionId as string) || "",
      complexity: frontmatter.complexity,
      track: frontmatter.track,
      progress_stage: stage,
      progress_message: message,
      progress_pct: frontmatter.progress_pct,
      updatedAt: frontmatter.updatedAt,
    })
    progressBus.emit({
      taskId,
      type: "nomadworks_task_status",
      stage,
      status: nextStatus,
      rawPayload: taskStatusPayload,
    })
  } catch (err) {
    console.error(`[nomadworks-bridge] Failed to update progress for ${taskId}:`, err)
  }
}
