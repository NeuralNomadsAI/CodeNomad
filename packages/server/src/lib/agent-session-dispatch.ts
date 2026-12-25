import { randomUUID } from "node:crypto"
import { realpathSync } from "node:fs"
import path from "node:path"
import type { Logger } from "../logger.js"
import { createOpenCodeClient, getServerAuthHeaders, type AuthHeaderResolver } from "../opencode-sdk/instance.js"
import type { WorkspaceManager } from "../workspaces/manager.js"

export type AgentSessionStatus = "queued" | "running" | "waiting_for_approval" | "done" | "error"
export interface AgentSessionMetadata { source?: string; threadId?: string; requestedBy?: string }
export interface AgentSessionRecord {
  sessionId: string
  status: AgentSessionStatus
  summary: string | null
  updatedAt: string
  metadata: AgentSessionMetadata
  /** The API key that created the session; only that key may read it, because the summary holds the agent's answer. */
  ownerKeyId?: string
  /** Internal OpenCode session id; never exposed to the machine API. */
  upstreamSessionId?: string
}

export interface AgentStartOptions {
  /** Folder of an open workspace to run in. Without it, the first ready workspace is used. */
  workspace?: string
  /** Called when a run starts or stops waiting for a person. */
  onProgress?: (status: "running" | "waiting_for_approval", summary: string | null) => void
}

export interface OpenCodeAdapter {
  start(agent: string, prompt: string, options?: AgentStartOptions): Promise<{ sessionId: string; status?: AgentSessionStatus; summary?: string | null }>
}

/** A failure whose message is a fixed text, safe to show to the caller of the machine API. */
export class AgentSessionError extends Error {}

export interface OpenCodeAgentAdapterOptions {
  fetchImpl?: typeof fetch
  now?: () => number
  sleep?: (milliseconds: number) => Promise<void>
  pollIntervalMs?: number
  timeoutMs?: number
}

const MAX_RECORDS = 100
const TERMINAL_TTL_MS = 60 * 60 * 1000
const MAX_PROMPT_LENGTH = 20_000
const MAX_METADATA_LENGTH = 2_000
/** Quiet polls after activity before a run without a final answer counts as stopped. */
const MAX_QUIET_POLLS = 10

interface OpenCodeMessage {
  info?: { role?: string; finish?: string; time?: { completed?: number }; error?: { name?: string } }
  parts?: { type?: string; text?: string; synthetic?: boolean }[]
}

function realFolder(folder: string): string {
  try { return realpathSync(folder) } catch { return path.resolve(folder) }
}

function boundedMetadata(metadata: unknown): AgentSessionMetadata {
  if (!metadata || typeof metadata !== "object" || Array.isArray(metadata)) return {}
  const value = metadata as Record<string, unknown>
  const result: AgentSessionMetadata = {}
  for (const key of ["source", "threadId", "requestedBy"] as const) {
    if (typeof value[key] === "string") result[key] = value[key].slice(0, 500)
  }
  return JSON.stringify(result).length <= MAX_METADATA_LENGTH ? result : {}
}

export class AgentSessionRegistry {
  private readonly records = new Map<string, AgentSessionRecord>()

  constructor(private readonly now: () => number = Date.now) {}

  create(metadata: unknown, ownerKeyId?: string): AgentSessionRecord {
    this.evict()
    while (this.records.size >= MAX_RECORDS) this.records.delete(this.records.keys().next().value!)
    const record: AgentSessionRecord = {
      sessionId: `agent_${randomUUID()}`,
      status: "queued",
      summary: null,
      updatedAt: new Date(this.now()).toISOString(),
      metadata: boundedMetadata(metadata),
      ...(ownerKeyId ? { ownerKeyId } : {}),
    }
    this.records.set(record.sessionId, record)
    return record
  }

  get(sessionId: string): AgentSessionRecord | null {
    this.evict()
    return this.records.get(sessionId) ?? null
  }

  update(sessionId: string, status: AgentSessionStatus, summary?: string | null, upstreamSessionId?: string): AgentSessionRecord | null {
    const record = this.records.get(sessionId)
    if (!record) return null
    record.status = status
    record.summary = summary === undefined ? record.summary : summary?.slice(0, 2_000) ?? null
    record.updatedAt = new Date(this.now()).toISOString()
    if (upstreamSessionId) record.upstreamSessionId = upstreamSessionId
    return record
  }

  size(): number { return this.records.size }

  private evict() {
    const cutoff = this.now() - TERMINAL_TTL_MS
    for (const [id, record] of this.records) {
      if ((record.status === "done" || record.status === "error") && Date.parse(record.updatedAt) < cutoff) this.records.delete(id)
    }
  }
}

export class OpenCodeAgentAdapter implements OpenCodeAdapter {
  private readonly fetchImpl: typeof fetch
  private readonly now: () => number
  private readonly sleep: (milliseconds: number) => Promise<void>
  private readonly pollIntervalMs: number
  private readonly timeoutMs: number

  constructor(private readonly workspaceManager: WorkspaceManager, options: OpenCodeAgentAdapterOptions = {}) {
    this.fetchImpl = options.fetchImpl ?? fetch
    this.now = options.now ?? Date.now
    this.sleep = options.sleep ?? ((milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds)))
    this.pollIntervalMs = options.pollIntervalMs ?? 500
    this.timeoutMs = options.timeoutMs ?? 2 * 60 * 60 * 1000
  }

  async start(agent: string, prompt: string, options: AgentStartOptions = {}): Promise<{ sessionId: string; status?: AgentSessionStatus; summary?: string | null }> {
    const ready = this.workspaceManager.list().filter((item) => item.status === "ready" && item.port)
    const folder = options.workspace ? realFolder(options.workspace) : null
    const workspace = folder ? ready.find((item) => realFolder(item.path) === folder) : ready[0]
    if (!workspace) {
      throw new AgentSessionError(folder ? "The requested project is not open in CodeNomad" : "No project is open in CodeNomad")
    }
    // Per-instance auth is resolved ONCE through the shared opencode-sdk helper and
    // baked into a client scoped to this instance. The client can therefore never
    // send another instance's header or a global/process default — see
    // opencode-sdk/instance.ts (getServerAuthHeaders / createOpenCodeClient).
    const resolver: AuthHeaderResolver = {
      getInstanceAuthorizationHeader: (id) => this.workspaceManager.getInstanceAuthorizationHeader(id),
    }
    const client = createOpenCodeClient(workspace, {
      authorization: getServerAuthHeaders(workspace, resolver).authorization,
      fetch: this.fetchImpl,
    })

    const read = async (route: string): Promise<unknown> => client.getJson(route)
    const created = await client.postJson("/session", { title: `Hyperagent ${agent}`, agent })
    if (!created.ok) throw new Error(`OpenCode session creation failed (${created.status})`)
    const session = (await created.json()) as { id?: string }
    if (!session.id) throw new Error("OpenCode returned no session id")
    const id = session.id
    const prompted = await client.postJson(`/session/${encodeURIComponent(id)}/prompt_async`, {
      parts: [{ type: "text", text: prompt }],
      agent,
    })
    if (!prompted.ok) throw new Error(`OpenCode prompt failed (${prompted.status})`)

    // prompt_async acknowledges enqueueing, not completion. OpenCode lists only
    // active sessions in /session/status, so a finished one is simply missing.
    // Missing or idle also describes a run that has not begun, so only the
    // agent's finished answer in the transcript counts as done.
    const parents = new Map<string, string | undefined>()
    /** True for this session and the sessions its agent started. */
    const isOurs = async (sessionId: string): Promise<boolean> => {
      let current: string | undefined = sessionId
      for (let depth = 0; current && depth < 10; depth++) {
        if (current === id) return true
        if (!parents.has(current)) {
          const info = await read(`/session/${encodeURIComponent(current)}`) as { parentID?: string }
          parents.set(current, info.parentID)
        }
        current = parents.get(current)
      }
      return false
    }
    /** What the run waits for, or null. OpenCode keeps this apart from the session status. */
    const waitingFor = async (): Promise<string | null> => {
      for (const item of await read("/permission") as { sessionID: string; permission: string }[]) {
        if (await isOurs(item.sessionID)) return `Waiting for permission in CodeNomad: ${item.permission}`
      }
      for (const item of await read("/question") as { sessionID: string }[]) {
        if (await isOurs(item.sessionID)) return "Waiting for an answer to a question in CodeNomad"
      }
      return null
    }
    let observedBusy = false
    let quietPolls = 0
    let waiting: string | null = null
    const deadline = this.now() + this.timeoutMs
    while (this.now() < deadline) {
      await this.sleep(this.pollIntervalMs)
      const statuses = await read("/session/status") as Record<string, { type?: string } | undefined>
      const type = statuses[id]?.type ?? "idle"
      const nowWaiting = await waitingFor()
      if (nowWaiting !== waiting) {
        waiting = nowWaiting
        options.onProgress?.(waiting ? "waiting_for_approval" : "running", waiting)
      }
      if (type !== "idle") observedBusy = true
      if (type !== "idle" || waiting) {
        quietPolls = 0
        continue
      }
      const messages = await read(`/session/${encodeURIComponent(id)}/message`) as OpenCodeMessage[]
      const last = messages[messages.length - 1]
      if (last?.info?.role === "assistant" && last.info.error) {
        throw new AgentSessionError(last.info.error.name === "MessageAbortedError" ? "The run was stopped in CodeNomad" : "The agent's model reported an error")
      }
      if (last?.info?.role === "assistant" && last.info.time?.completed && last.info.finish !== "tool-calls") {
        const answer = (last.parts ?? []).filter((part) => part.type === "text" && !part.synthetic).map((part) => part.text ?? "").join("\n").trim()
        return { sessionId: id, status: "done", summary: answer || "OpenCode run completed" }
      }
      if (observedBusy && ++quietPolls >= MAX_QUIET_POLLS) throw new AgentSessionError("The run stopped without an answer")
    }

    // Preserve truth: the run may still be going, we only stopped watching it.
    return { sessionId: id, status: "running", summary: "OpenCode run remains active; status reconciliation timed out" }
  }
}

export class AgentSessionDispatcher {
  constructor(
    private readonly adapter: OpenCodeAdapter,
    private readonly registry = new AgentSessionRegistry(),
    private readonly logger?: Logger,
  ) {}

  create(agent: string, prompt: string, metadata: unknown, ownerKeyId?: string): AgentSessionRecord {
    if (prompt.length > MAX_PROMPT_LENGTH) throw new Error(`prompt must be at most ${MAX_PROMPT_LENGTH} characters`)
    return this.registry.create(metadata, ownerKeyId)
  }

  /** Start work on the next event turn, leaving the queued state observable. */
  enqueue(record: AgentSessionRecord, agent: string, prompt: string, workspace?: string): void {
    setImmediate(() => { void this.run(record.sessionId, agent, prompt, workspace) })
  }

  get(sessionId: string): AgentSessionRecord | null { return this.registry.get(sessionId) }
  get size(): number { return this.registry.size() }

  private async run(sessionId: string, agent: string, prompt: string, workspace?: string) {
    this.registry.update(sessionId, "running")
    try {
      const result = await this.adapter.start(agent, prompt, {
        workspace,
        onProgress: (status, summary) => { this.registry.update(sessionId, status, summary) },
      })
      this.registry.update(sessionId, result.status ?? "done", result.summary, result.sessionId)
    } catch (error) {
      this.registry.update(sessionId, "error", error instanceof AgentSessionError ? error.message : "Agent session failed")
      this.logger?.warn({ action: "run", sessionId, agent, status: "error", outcome: "error" }, "agent session failed")
    }
  }
}

export const agentSessionLimits = { MAX_RECORDS, TERMINAL_TTL_MS, MAX_PROMPT_LENGTH, MAX_METADATA_LENGTH }
