import fs from "fs"
import path from "path"
import type { TaskTrack } from "./nomadworks-task-tracks"

/** Root of the repository (set by environment or cwd). */
const REPO_ROOT = process.env.CLI_WORKSPACE_ROOT || process.cwd()
const TASKS_ROOT = path.join(REPO_ROOT, "tasks")
export const TODO_DIR = path.join(TASKS_ROOT, "todo")
export const BLOCKED_DIR = path.join(TASKS_ROOT, "blocked")
export const DONE_DIR = path.join(TASKS_ROOT, "done")
export const CURRENT_FILE = path.join(TASKS_ROOT, "current.md")
export const BRIDGE_SECTION = "## Bridge-Initiated Tasks"
export const EVIDENCES_ROOT = path.join(REPO_ROOT, "evidences")

/**
 * Task lanes, in resolution order. A task is a file in exactly one of these;
 * moving the file between them IS the lifecycle transition, so every lookup
 * has to consider all three or a moved task silently becomes unreadable.
 */
export type TaskLane = "todo" | "blocked" | "done"

export const TASK_LANES: ReadonlyArray<{ lane: TaskLane; dir: string }> = [
  { lane: "todo", dir: TODO_DIR },
  { lane: "blocked", dir: BLOCKED_DIR },
  { lane: "done", dir: DONE_DIR },
]

/**
 * Canonical task states. Task files on disk carry ~11 different spellings
 * (`active`/`Active`/`todo`/`done`/`Done`/`completed`/`complete`/`pending`/
 * `created`/`review`/`ready-for-close`, plus free text), and the frontmatter
 * routinely disagrees with the directory. Everything the bridge reports is
 * normalized through `normalizeStatus` so subscribers see one vocabulary.
 */
export type CanonicalTaskStatus =
  | "created"
  | "queued"
  | "in_progress"
  | "blocked"
  | "review"
  | "completed"
  | "failed"
  | "cancelled"

const TERMINAL_STATUSES: ReadonlySet<CanonicalTaskStatus> = new Set([
  "completed",
  "failed",
  "cancelled",
])

/** Raw frontmatter spelling → canonical status. */
const STATUS_ALIASES: Readonly<Record<string, CanonicalTaskStatus>> = {
  created: "created",
  new: "created",
  todo: "queued",
  pending: "queued",
  queued: "queued",
  ready: "queued",
  active: "in_progress",
  "in progress": "in_progress",
  in_progress: "in_progress",
  inprogress: "in_progress",
  running: "in_progress",
  wip: "in_progress",
  blocked: "blocked",
  waiting: "blocked",
  "on hold": "blocked",
  review: "review",
  "in review": "review",
  "ready-for-close": "review",
  "ready for close": "review",
  done: "completed",
  complete: "completed",
  completed: "completed",
  closed: "completed",
  shipped: "completed",
  failed: "failed",
  error: "failed",
  cancelled: "cancelled",
  canceled: "cancelled",
  abandoned: "cancelled",
  superseded: "cancelled",
}

/**
 * Normalize a raw frontmatter `status:` value to the canonical vocabulary.
 * Free-text statuses like `Active (Batch 2 complete in bcd876e3; ...)` are
 * matched on their leading word. `lane` breaks ties when frontmatter is
 * missing or contradicts the file's directory — the directory wins for
 * `blocked`/`done`, because moving the file is the deliberate act.
 */
export function normalizeStatus(raw: unknown, lane?: TaskLane): CanonicalTaskStatus {
  if (lane === "blocked") return "blocked"

  const text = typeof raw === "string" ? raw.trim().toLowerCase() : ""
  if (text) {
    const exact = STATUS_ALIASES[text]
    if (exact) return lane === "done" && !TERMINAL_STATUSES.has(exact) ? "completed" : exact

    // Free text — match the leading word (e.g. "Active (implementation ...)").
    const lead = text.split(/[\s(—–:,;]/)[0]
    const byLead = STATUS_ALIASES[lead]
    if (byLead) return lane === "done" && !TERMINAL_STATUSES.has(byLead) ? "completed" : byLead
  }

  if (lane === "done") return "completed"
  if (lane === "todo") return "queued"
  return "created"
}

/** True when a status means no further updates are expected. */
export function isTerminalStatus(status: CanonicalTaskStatus): boolean {
  return TERMINAL_STATUSES.has(status)
}

/** Stage the agent reports → the task status it implies. */
export const STAGE_TO_STATUS: Readonly<Record<AgentProgressStage, CanonicalTaskStatus>> = {
  thinking: "in_progress",
  tool_call: "in_progress",
  tool_result: "in_progress",
  executing: "in_progress",
  reviewing: "review",
  blocked: "blocked",
  complete: "completed",
  error: "failed",
}

export const VALID_STAGES: ReadonlySet<string> = new Set(Object.keys(STAGE_TO_STATUS))

/**
 * Resolve a taskId to its file and lane, searching todo → blocked → done.
 * Returns null when the task has no file in any lane.
 */
export function resolveTaskFile(
  taskId: string,
): { filePath: string; lane: TaskLane } | null {
  for (const { lane, dir } of TASK_LANES) {
    const candidate = path.join(dir, `${taskId}.md`)
    if (fs.existsSync(candidate)) return { filePath: candidate, lane }
  }
  return null
}

// ── Event Bus (In-Memory Progress Notifications) ─────────────
// Replaces the fs.watch polling round-trip for progress updates.
// updateTaskProgress() writes to disk (persistence) AND emits to this bus.
// watchTask() subscribes for immediate delivery; keeps fs.watch as fallback.

/** Progress event payload emitted by the bus. */
export interface ProgressEvent {
  taskId: string
  type: "agent_progress" | "nomadworks_task_status"
  stage?: string
  message?: string
  pct?: number
  status?: string
  /** Pre-serialized WS message for immediate send (avoids redundant JSON.stringify). */
  rawPayload: string
}

type ProgressCallback = (event: ProgressEvent) => void

/**
 * Lightweight in-memory event bus for NomadWorks progress notifications.
 *
 * Subscribers are registered per-taskId by watchTask(). When
 * updateTaskProgress() writes its change to disk, it also emits to
 * this bus so subscribers receive the event immediately — no
 * fs.watch polling round-trip needed.
 *
 * fs.watch is kept as a fallback for changes that bypass
 * updateTaskProgress() (external editor, git operations, agent writes
 * from another OpenCode instance).
 */
export class ProgressEventBus {
  private subscribers = new Map<string, Set<ProgressCallback>>()
  private allSubscribers = new Set<ProgressCallback>()

  /**
   * Emit a progress event to all subscribers of this taskId,
   * plus any catch-all subscribers.
   */
  emit(event: ProgressEvent): void {
    const taskSubs = this.subscribers.get(event.taskId)
    if (taskSubs) {
      for (const cb of taskSubs) {
        try { cb(event) } catch { /* subscriber failed — skip */ }
      }
    }
    for (const cb of this.allSubscribers) {
      try { cb(event) } catch { /* subscriber failed — skip */ }
    }
  }

  /**
   * Subscribe to events for a specific taskId.
   * Returns an unsubscribe function.
   */
  subscribe(taskId: string, callback: ProgressCallback): () => void {
    if (!this.subscribers.has(taskId)) {
      this.subscribers.set(taskId, new Set())
    }
    this.subscribers.get(taskId)!.add(callback)
    return () => {
      this.subscribers.get(taskId)?.delete(callback)
      if (this.subscribers.get(taskId)?.size === 0) {
        this.subscribers.delete(taskId)
      }
    }
  }

  /**
   * Subscribe to ALL progress events (for catch-all listeners).
   */
  subscribeAll(callback: ProgressCallback): () => void {
    this.allSubscribers.add(callback)
    return () => { this.allSubscribers.delete(callback) }
  }

  /** Remove all subscribers for a task (cleanup on task completion). */
  unsubscribeAll(taskId: string): void {
    this.subscribers.delete(taskId)
  }

  /** Remove all subscribers globally. */
  clear(): void {
    this.subscribers.clear()
    this.allSubscribers.clear()
  }
}

// ── Idempotency Cache ─────────────────────────────────────────
// key = `${sessionId}::${track}::${intent}` — avoids duplicate task files
export const taskCache = new Map<string, CreateTaskResult>()

// ── Active Watchers ───────────────────────────────────────────
// key = taskId — ensures at most one watcher per task
export const activeWatchers = new Map<string, () => void>()

// ── Last Known Progress ───────────────────────────────────────
// key = taskId — tracks last progress_stage + progress_message to avoid duplicate events
interface LastProgress {
  stage?: string
  message?: string
}
export const lastProgressMap = new Map<string, LastProgress>()

// ── ClickFlow Idempotency ─────────────────────────────────────
// key = `${taskId}::${promptId}` — prevents re-processing the same prompt
// Scoped per-taskId so completed tasks evict their entries (was global Set — leaked across sessions).
export const processedClickflowPrompts = new Map<string, Set<string>>()

// ── Public Types ──────────────────────────────────────────────

export type AgentProgressStage =
  | 'thinking'
  | 'tool_call'
  | 'tool_result'
  | 'executing'
  | 'reviewing'
  | 'blocked'
  | 'complete'
  | 'error'

export interface CreateTaskParams {
  intent: string
  /** Defaults to the track's own agent (see `resolveTaskRouting`). */
  agentType?: string
  /** Type of work. Defaults to `implementation`, or to `deep_research` for the research agent. */
  track?: TaskTrack
  context: Record<string, unknown>
  sessionId: string
  complexity?: "tiny" | "standard" | "complex"
  initialStage?: AgentProgressStage
  initialMessage?: string
  /** Extra YAML frontmatter fields to embed (e.g. executionNodeId, executionId) */
  extraFrontmatter?: Record<string, string>
  /** Override the idempotency cache key. Use `${executionId}::${nodeId}` for execution nodes. */
  cacheKeyOverride?: string
}

export interface TaskStatus {
  taskId: string
  /** Canonical status — see `normalizeStatus`. */
  status: CanonicalTaskStatus
  /** Raw frontmatter `status:` value, preserved for display/debugging. */
  rawStatus?: string
  /** Which directory the task file currently lives in. */
  lane?: TaskLane
  /** True when no further updates are expected. */
  terminal?: boolean
  complexity?: string
  track?: string
  slice?: string
  title?: string
  createdAt?: string
  updatedAt?: string
  hasEvidence?: boolean
  evidenceSummary?: string
  progressStage?: string
  progressMessage?: string
  progressPct?: number
  [key: string]: unknown
}

export interface CreateTaskResult {
  taskId: string
  track: TaskTrack
  agentType: string
  taskFilePath: string
}

export interface NomadworksBridge {
  createTaskFile(params: CreateTaskParams): Promise<CreateTaskResult>
  readTaskStatus(taskId: string): Promise<TaskStatus | null>
  watchTask(taskId: string, send: (msg: string) => void, onStatus?: (status: TaskStatus) => void, signal?: AbortSignal): () => void
  listTasks(sessionId?: string): Promise<TaskStatus[]>
  updateTaskProgress(taskId: string, stage: AgentProgressStage, message: string, pct?: number): void
  /** In-memory event bus for real-time progress notifications. */
  eventBus: ProgressEventBus
}

// ── Helpers ───────────────────────────────────────────────────

/** Global ProgressEventBus instance shared by updateTaskProgress and watchTask. */
export const progressBus = new ProgressEventBus()
