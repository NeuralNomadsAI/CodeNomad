import { BRIDGE_SECTION, CURRENT_FILE, EVIDENCES_ROOT, TODO_DIR, isTerminalStatus, normalizeStatus, resolveTaskFile, taskCache } from "./nomadworks-bridge-model"
import type { CreateTaskParams, CreateTaskResult, TaskLane, TaskStatus } from "./nomadworks-bridge-model"
import { deepResearchCriteria, resolveTaskRouting } from "./nomadworks-task-tracks"
import YAML from "yaml"
import { apiPut } from "../../plugins/tokidapp/orchestrator/starguard-client"
import crypto from "crypto"
import fs from "fs"
import path from "path"

/** A task ID no lane has yet: session prefix + random suffix. A finished task's ID also names its evidence folder. */
function generateTaskId(sessionId: string): string {
  const prefix = sessionId.replace(/[^a-zA-Z0-9]/g, "").slice(0, 8) || "task"
  let taskId: string
  do {
    taskId = `TASK-${prefix}-${crypto.randomUUID().slice(0, 8)}`
  } while (resolveTaskFile(taskId))
  return taskId
}

/** Ensure a directory exists (recursive). */
function ensureDir(dir: string): void {
  if (!fs.existsSync(dir)) {
    fs.mkdirSync(dir, { recursive: true })
  }
}

/** Parse YAML frontmatter from a task file. */
export function parseTaskFile(content: string, taskId: string, lane?: TaskLane): TaskStatus | null {
  const match = content.match(/^---\n([\s\S]*?)\n---/)
  if (!match) return null

  try {
    const frontmatter = YAML.parse(match[1])
    if (!frontmatter || typeof frontmatter !== "object") return null

    const rawStatus = frontmatter.status as string | undefined
    const status = normalizeStatus(rawStatus, lane)

    return {
      // Spread first so the normalized fields below always win — otherwise the
      // raw frontmatter `status` would overwrite the canonical one.
      ...frontmatter,
      taskId: (frontmatter.task_id as string) || taskId,
      status,
      rawStatus,
      lane,
      terminal: isTerminalStatus(status),
      complexity: frontmatter.complexity as string | undefined,
      track: frontmatter.track as string | undefined,
      slice: frontmatter.slice as string | undefined,
      title: frontmatter.title as string | undefined,
      createdAt: frontmatter.createdAt as string | undefined,
      updatedAt: frontmatter.updatedAt as string | undefined,
      // Frontmatter is snake_case; TaskStatus is camelCase. Without this
      // mapping progressStage/Message/Pct were always undefined, which silently
      // disabled the fs.watch progress-detection fallback in watchTask().
      progressStage: frontmatter.progress_stage as string | undefined,
      progressMessage: frontmatter.progress_message as string | undefined,
      progressPct:
        typeof frontmatter.progress_pct === "number" ? frontmatter.progress_pct : undefined,
    }
  } catch {
    return null
  }
}

// ── Core Functions ────────────────────────────────────────────

/**
 * Create a NomadWorks task file from a WS orchestration request.
 * Idempotent: same intent+track+sessionId returns existing result.
 */
export async function createTaskFile(params: CreateTaskParams): Promise<CreateTaskResult> {
  const { intent, context, sessionId, complexity = "standard", initialStage, initialMessage, extraFrontmatter, cacheKeyOverride } = params

  const { track, agentType } = resolveTaskRouting(params)

  // Check idempotency cache first
  const cacheKey = cacheKeyOverride || `${sessionId}::${track}::${intent}`
  const cached = taskCache.get(cacheKey)
  if (cached) return cached

  ensureDir(TODO_DIR)

  const taskId = generateTaskId(sessionId)
  const filename = `${taskId}.md`
  const taskFilePath = path.join(TODO_DIR, filename)
  const timestamp = new Date().toISOString()

  // Derive acceptance criteria from context; deep research has its own
  const contextEntries = Object.entries(context)
  const acLines = track === "deep_research"
    ? deepResearchCriteria(taskId).map((criterion, i) => `- AC-${i + 1}: ${criterion}`)
    : contextEntries.length > 0
      ? contextEntries.map(([key, val], i) => `- AC-${i + 1}: ${key}: ${String(val)}`)
      : ["- AC-1: Implement the requested functionality"]

    // Build the task file content
  const taskContent = [
    "---",
    `task_id: ${taskId}`,
    `sessionId: ${sessionId}`,
    // agentType + title live in frontmatter (not only prose) so progress
    // events can name the specialist and the work without re-reading the body.
    `agentType: ${agentType}`,
    `title: ${JSON.stringify(intent.slice(0, 120))}`,
    `complexity: ${complexity}`,
    `track: ${track}`,
    "slice: core",
    `status: created`,
    `createdAt: ${timestamp}`,
    `updatedAt: ${timestamp}`,
    ...(initialStage ? [`progress_stage: ${initialStage}`, `progress_message: ${initialMessage || ""}`, `progress_pct: 0`] : []),
    // Extra frontmatter from caller (e.g. executionNodeId, executionId)
    ...(extraFrontmatter ? Object.entries(extraFrontmatter).map(([k, v]) => `${k}: ${String(v)}`) : []),
    "---",
    "",
    `# ${intent.slice(0, 80)}`,
    "",
    "## Context",
    "",
    `Bridge-invoked task from TokiDAPP session ${sessionId}.`,
    "",
    `**Original intent:** ${intent}`,
    `**Assigned agent:** ${agentType}`,
    `**Created at:** ${timestamp}`,
    "",
    "## Requirements",
    "",
    ...contextEntries.map(([key, val]) => `- **${key}**: ${String(val)}`),
    "",
    "## Acceptance Criteria",
    "",
    ...acLines,
    "",
  ].join("\n")

  // "wx": never overwrite another task, even one a second process has just created
  fs.writeFileSync(taskFilePath, taskContent, { encoding: "utf-8", flag: "wx" })

  // Update tasks/current.md
  if (fs.existsSync(CURRENT_FILE)) {
    try {
      let currentContent = fs.readFileSync(CURRENT_FILE, "utf-8")
      const entry = `- **${taskId}**: ${intent.slice(0, 60)} — Created from TokiDAPP. Assigned to: ${agentType}. See \`tasks/todo/${filename}\``

      if (currentContent.includes(BRIDGE_SECTION)) {
        // Insert after the section header
        currentContent = currentContent.replace(
          `${BRIDGE_SECTION}\n`,
          `${BRIDGE_SECTION}\n${entry}\n`,
        )
      } else {
        // Append new section
        const trimmed = currentContent.endsWith("\n") ? currentContent : currentContent + "\n"
        currentContent = `${trimmed}\n${BRIDGE_SECTION}\n\n${entry}\n`
      }

      fs.writeFileSync(CURRENT_FILE, currentContent, "utf-8")
    } catch (err) {
      console.error("[nomadworks-bridge] Failed to update current.md:", err)
    }
  }

  const result: CreateTaskResult = { taskId, taskFilePath, track, agentType }
  taskCache.set(cacheKey, result)
  console.log(`[nomadworks-bridge] Created task ${taskId} at ${taskFilePath}`)
  return result
}

/**
 * Read current task status from its task file.
 * Searches tasks/todo/ first, then common locations.
 */
export async function readTaskStatus(taskId: string): Promise<TaskStatus | null> {
  const resolved = resolveTaskFile(taskId)
  if (!resolved) return null

  try {
    const content = fs.readFileSync(resolved.filePath, "utf-8")
    return parseTaskFile(content, taskId, resolved.lane)
  } catch {
    return null
  }
}

/**
 * Collect evidence from the evidence directory for a completed/failed task.
 */
export async function collectEvidence(
  taskId: string,
  sessionId: string,
  send: (msg: string) => void,
): Promise<void> {
  const evidenceDir = path.join(EVIDENCES_ROOT, taskId)
  const summaryPath = path.join(evidenceDir, "SUMMARY.md")

  if (!fs.existsSync(summaryPath)) {
    console.warn(`[nomadworks-bridge] No evidence found for ${taskId} at ${summaryPath}`)
    return
  }

  try {
    const summaryContent = fs.readFileSync(summaryPath, "utf-8")
    const hasLogs = fs.existsSync(path.join(evidenceDir, "logs"))
    const hasScreenshots = fs.existsSync(path.join(evidenceDir, "screenshots"))

    send(
      JSON.stringify({
        type: "nomadworks_evidence",
        taskId,
        evidenceSummary: summaryContent,
        evidencePath: summaryPath,
        hasLogs,
        hasScreenshots,
      }),
    )

    // Link evidence to execution node if this is an execution-scoped task
    try {
      const taskFilePath = path.join(TODO_DIR, `${taskId}.md`)
      if (fs.existsSync(taskFilePath)) {
        const frontmatterRaw = fs.readFileSync(taskFilePath, 'utf-8').match(/^---\n([\s\S]*?)\n---/)?.[1] || ''
        const frontmatter = YAML.parse(frontmatterRaw) || {}
        const executionNodeId = frontmatter.executionNodeId as string | undefined
        const executionId = frontmatter.executionId as string | undefined
        if (executionNodeId && executionId) {
          const evidenceSummaryPath = path.join(EVIDENCES_ROOT, taskId, 'SUMMARY.md')
          const hasSummary = fs.existsSync(evidenceSummaryPath)
          await apiPut(`/api/tokidapp/executions/${executionId}/nodes/${executionNodeId}`, {
            output: {
              evidencePath: `evidences/${taskId}/SUMMARY.md`,
              evidenceTaskId: taskId,
              evidenceCount: (() => {
                const logsDir = path.join(EVIDENCES_ROOT, taskId, 'logs')
                const screenshotsDir = path.join(EVIDENCES_ROOT, taskId, 'screenshots')
                let count = 0
                if (fs.existsSync(logsDir)) count += fs.readdirSync(logsDir).length
                if (fs.existsSync(screenshotsDir)) count += fs.readdirSync(screenshotsDir).length
                return count
              })(),
              completedAt: new Date().toISOString(),
              ...(hasSummary ? { summaryPath: evidenceSummaryPath } : {}),
            },
            status: 'COMPLETED',
            completedAt: new Date().toISOString(),
          })
        }
      }
    } catch (err) {
      // Non-critical — evidence is still collected, just the backlink failed
      console.error('Failed to link evidence to execution node:', err)
    }

    console.log(`[nomadworks-bridge] Evidence sent for ${taskId}`)
  } catch (err) {
    console.error(`[nomadworks-bridge] Failed to read evidence for ${taskId}:`, err)
  }
}
