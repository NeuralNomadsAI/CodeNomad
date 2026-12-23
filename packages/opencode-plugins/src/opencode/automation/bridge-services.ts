import { MemoryError } from "../../memory/model"
import type { MemoryErrorCode } from "../../memory/model"
import type { MemoryOperation, MemoryResult } from "../../memory/api"
import type { MemoryInstructionContext } from "../../memory/contract"
import { registrations, type DiscoveredBridgeRegistration } from "./bridge-registry"
import {
  callBridge,
  OWNERSHIP_PROBE_TIMEOUT_MS,
  PROBE_CONCURRENCY,
  PROBE_TIMEOUT_MS,
  REQUEST_TIMEOUT_MS,
} from "./bridge-transport"

const QUOTA_RETRY_TIMEOUT_MS = 18_000

export interface QuotaRetryRequest {
  model: { providerID: string; id: string; variant?: string }
  error: { type: string; message: string; status?: number; retryAfterMs?: number; body?: string }
  attempt: number
  proposed: { retry: false } | { retry: true; delay: number }
}

export type QuotaRetryResponse =
  | { decision: "keep" }
  | { decision: "retry"; delayMs: number }
  | { decision: "stop" }

export interface DirectPublishCommand {
  threadId?: string
  title?: string
  label?: string
  missionId?: string
  kind?: "info" | "update" | "question" | "decision"
  text: string
  choices?: ReadonlyArray<{ id: string; label: string }>
  sourceRef?: { kind: string; id: string; version?: string }
  clientMessageId?: string
}

export interface DirectReadCommand {
  threadId?: string
}

/** Discover independently of desktop capabilities; never pick between owning backends. */
export async function sendMemoryInput(sessionID: string, command: MemoryOperation, signal?: AbortSignal): Promise<MemoryResult> {
  return sendMemoryBridge(sessionID, "memory-input", command, signal) as Promise<MemoryResult>
}

export async function requestMemoryContext(sessionID: string, signal?: AbortSignal): Promise<MemoryInstructionContext> {
  return sendMemoryBridge(sessionID, "memory-context", undefined, signal) as Promise<MemoryInstructionContext>
}

export async function sendDirectPublish(sessionID: string, command: DirectPublishCommand, signal?: AbortSignal): Promise<unknown> {
  return sendDirectBridge(sessionID, "direct-publish", command, signal)
}

export async function sendDirectRead(sessionID: string, command?: DirectReadCommand, signal?: AbortSignal): Promise<unknown> {
  return sendDirectBridge(sessionID, "direct-read", command, signal)
}

async function probeOwner(operation: "quota-retry" | "memory-context" | "memory-input" | "direct-publish" | "direct-read",
  sessionID: string, signal?: AbortSignal): Promise<DiscoveredBridgeRegistration | "conflict" | "unowned" | "unreadable"> {
  signal?.throwIfAborted()
  const active = await registrations({ strict: true }, signal).catch(() => [])
  signal?.throwIfAborted()
  if (!active.length) return "unreadable"
  // Context and quota routes verify ownership themselves on a single backend.
  if (active.length === 1 && operation !== "memory-input" && operation !== "direct-publish") return active[0]
  const mode = operation === "quota-retry"
    ? "quota-probe"
    : operation === "direct-publish" || operation === "direct-read"
      ? "direct-probe"
      : "memory-probe"
  const timeout = mode === "memory-probe" || mode === "direct-probe" ? OWNERSHIP_PROBE_TIMEOUT_MS : PROBE_TIMEOUT_MS
  let owner: DiscoveredBridgeRegistration | undefined
  // Backends that only reach the session's folder (`open: false`): used when none has its project open.
  const folders: DiscoveredBridgeRegistration[] = []
  for (let index = 0; index < active.length; index += PROBE_CONCURRENCY) {
    signal?.throwIfAborted()
    const batch = active.slice(index, index + PROBE_CONCURRENCY)
    const probes = await Promise.allSettled(batch.map(registration => callBridge(registration, { mode, sessionID, folders: true }, timeout, signal)))
    signal?.throwIfAborted()
    for (const [i, probe] of probes.entries()) {
      if (probe.status === "rejected") return "unreadable"
      const { status, body } = probe.value
      // Older bridges also returned 400/404 when ownership could not be verified.
      if (body?.owned === false && (mode === "memory-probe" ? status === 400 && body.code === "invalid" : status === 404)) continue
      const result = body?.result as { available?: unknown; open?: unknown } | undefined
      if (status !== 200 || result?.available !== true) return "unreadable"
      if (result.open === false) {
        folders.push(batch[i]!)
        continue
      }
      if (owner) return "conflict"
      owner = batch[i]
    }
  }
  return owner ?? (folders.length > 1 ? "conflict" : folders[0] ?? "unowned")
}

/** Ask the single owning CodeNomad backend to rotate accounts or pause until quota reset. */
export async function requestQuotaRetry(
  sessionID: string,
  payload: QuotaRetryRequest,
  signal?: AbortSignal,
): Promise<QuotaRetryResponse | undefined> {
  const target = await probeOwner("quota-retry", sessionID, signal)
  if (typeof target === "string") return undefined
  try {
    const response = await callBridge(target, { mode: "quota-retry", sessionID, ...payload }, QUOTA_RETRY_TIMEOUT_MS, signal)
    if (response.status !== 200) return undefined
    const result = response.body.result as Record<string, unknown> | undefined
    if (!result || typeof result !== "object") return undefined
    if (result.decision === "retry" && typeof result.delayMs === "number" && Number.isFinite(result.delayMs) && result.delayMs >= 0) {
      return { decision: "retry", delayMs: result.delayMs }
    }
    if (result.decision === "stop") return { decision: "stop" }
    if (result.decision === "keep") return { decision: "keep" }
    return undefined
  } catch {
    return undefined
  }
}

async function sendMemoryBridge(sessionID: string, mode: "memory-input" | "memory-context", command?: MemoryOperation, signal?: AbortSignal): Promise<unknown> {
  const target = await probeOwner(mode, sessionID, signal)
  // Global plugin activation also covers Locations outside CodeNomad. Only an
  // explicit ownership refusal clears stale context there. Context callers also
  // attempt cleanup on transport failures; memory mutations retain strict ownership.
  if (mode === "memory-context" && target === "unowned") return { supported: true, value: null }
  if (typeof target === "string") throw new MemoryError(target === "conflict" ? "conflict" : "unreadable", "Memory requires exactly one owning CodeNomad backend")
  const response = await callBridge(target, { mode, sessionID, ...(command ? { command } : {}) }, REQUEST_TIMEOUT_MS, signal)
  if (response.status !== 200) {
    const codes: MemoryErrorCode[] = ["disabled", "full", "conflict", "invalid", "unreadable", "git_unavailable", "malformed"]
    const code = codes.find(code => code === response.body.code) ?? "unreadable"
    throw new MemoryError(code, code === "full" ? "Memory is full. Merge or delete entries before retrying." : `Memory operation failed: ${code}`, response.body.titles)
  }
  return response.body.result
}

async function sendDirectBridge(
  sessionID: string,
  mode: "direct-publish" | "direct-read",
  command?: DirectPublishCommand | DirectReadCommand,
  signal?: AbortSignal,
): Promise<unknown> {
  const target = await probeOwner(mode, sessionID, signal)
  if (typeof target === "string") {
    throw new Error(target === "conflict"
      ? "Direct channel requires a single owning CodeNomad backend"
      : "No owning CodeNomad backend is reachable for this session")
  }
  const response = await callBridge(target, { mode, sessionID, ...(command ? { command } : {}) }, REQUEST_TIMEOUT_MS, signal)
  if (response.status !== 200) {
    const detail = typeof response.body?.error === "string" ? response.body.error : `HTTP ${response.status}`
    throw new Error(detail)
  }
  return response.body.result
}
