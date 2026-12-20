import { preparePromptDisplayText } from "../lib/prompt-display-metadata"
import { instances } from "./instances"
import { getRootClient } from "./opencode-client"
import { syncLocalTaskSessions } from "./local-task-sessions"
import { registerLocalWorkflows, getRustCatalogModels } from "./session-api"
// Registers how a run this tab did not start is followed live (a workflow's notification turn, a runner, a run from before a reload).
import "./local-run-attach"
import { getOpenCodeWorkspaceIdForSession } from "./opencode-workspaces"
import { getWorktreeDirectoryForSession } from "./worktrees"

import {
  addRecentModelPreference,
  getModelThinkingSelection,
  preferences,
  setAgentModelPreference,
} from "./preferences"
import { getSessionFamily, getSessionRoot, providers, sessions, setSessionStatus, withSession } from "./session-state"
import { mapSdkSessionStatus, type SessionStatus } from "../types/session"
import { getDefaultModel, isModelValid } from "./session-models"
import { updateSessionInfo } from "./message-v2/session-info"
import { messageStoreBus } from "./message-v2/bus"
import { removeMessagePartV2, removeMessageV2 } from "./message-v2/bridge"
import { getLogger } from "../lib/logger"
import { OpencodeApiError, requestData } from "../lib/opencode-api"
import { clearConversationPlaybackForSession } from "./conversation-speech"
import { recordLocalUsage } from "./local-usage"
import { settleLocalQuestions, syncLocalQuestions } from "./local-questions"
import { serverApi } from "../lib/api-client"
import {
  buildLocalEnginePrompt,
  isLocalSessionId,
  localEngineRuns,
  localRunKey,
  openCodeModelForSession,
  RUST_DEFAULT_AGENT,
  RUST_PROVIDER_ID,
  toOpencodePart,
  type HistoryPart,
  isUnauthorizedError,
  readLocalEngineStream,
  type LocalEngineReply,
  type LocalTaskView,
  type LocalEngineAttachment,
  type LocalEngineUsage,
  usageToTokens,
} from "../lib/local-engine"

const log = getLogger("actions")

async function getSessionWorkspacePayload(instanceId: string, sessionId: string): Promise<{ workspace?: string }> {
  const workspace = await getOpenCodeWorkspaceIdForSession(instanceId, sessionId)
  // OpenCode requires workspace query values to start with "wrk"; anything else → 500.
  if (workspace && workspace.startsWith("wrk")) {
    return { workspace }
  }
  return {}
}

function getVariantKeysForModel(instanceId: string, model: { providerId: string; modelId: string }): string[] {
  if (!model.providerId || !model.modelId) return []
  const instanceProviders = providers().get(instanceId) || []
  const provider = instanceProviders.find((p) => p.id === model.providerId)
  const match = provider?.models.find((m) => m.id === model.modelId)
  return match?.variantKeys ?? []
}

function getThinkingVariantToSend(instanceId: string, model: { providerId: string; modelId: string }): string | undefined {
  const selected = getModelThinkingSelection(model)
  if (!selected) return undefined
  const keys = getVariantKeysForModel(instanceId, model)
  if (keys.length === 0) return undefined
  return keys.includes(selected) ? selected : undefined
}

const ID_LENGTH = 26
const BASE62_CHARS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"

let lastTimestamp = 0
let localCounter = 0

function randomBase62(length: number): string {
  let result = ""
  const cryptoObj = (globalThis as unknown as { crypto?: Crypto }).crypto
  if (cryptoObj && typeof cryptoObj.getRandomValues === "function") {
    const bytes = new Uint8Array(length)
    cryptoObj.getRandomValues(bytes)
    for (let i = 0; i < length; i++) {
      result += BASE62_CHARS[bytes[i] % BASE62_CHARS.length]
    }
  } else {
    for (let i = 0; i < length; i++) {
      const idx = Math.floor(Math.random() * BASE62_CHARS.length)
      result += BASE62_CHARS[idx]
    }
  }
  return result
}

function createId(prefix: string): string {
  const timestamp = Date.now()
  if (timestamp !== lastTimestamp) {
    lastTimestamp = timestamp
    localCounter = 0
  }
  localCounter++

  const value = (BigInt(timestamp) << BigInt(12)) + BigInt(localCounter)
  const bytes = new Array<number>(6)
  for (let i = 0; i < 6; i++) {
    const shift = BigInt(8 * (5 - i))
    bytes[i] = Number((value >> shift) & BigInt(0xff))
  }
  const hex = bytes.map((b) => b.toString(16).padStart(2, "0")).join("")
  const random = randomBase62(ID_LENGTH - 12)

  return `${prefix}_${hex}${random}`
}

// ---------------------------------------------------------------- Claude Code (Rust)
// CodeNomad's local engine: build-your-own-claude-code's Rust agent, run by the
// CodeNomad server (not the official Claude Code app or CLI).

/** OpenCode's own agents; Claude Code (Rust) uses the configured default agent instead. */
const OPENCODE_DEFAULT_AGENTS = new Set(["build", "general", "explore"])

function hasLocalEngineRun(instanceId: string, sessionId: string): boolean {
  return localEngineRuns.has(localRunKey(instanceId, sessionId))
}

async function abortLocalEngineRun(instanceId: string, sessionId: string): Promise<void> {
  const controller = localEngineRuns.get(localRunKey(instanceId, sessionId))
  // Stop tells the server to kill the agent (closing the page alone doesn't).
  await serverApi.abortLocalEngine(sessionId).catch((error) => log.warn("local engine abort failed", error))
  controller?.abort()
}

/** The --agent value for a session: none for the full agent or OpenCode's built-ins. */
function rustAgentFor(sessionAgent: string | undefined): string | undefined {
  const agent = sessionAgent || ""
  if (!agent || OPENCODE_DEFAULT_AGENTS.has(agent)) {
    const fallback = preferences().rustPlaygroundDefaultAgent
    return fallback && fallback !== RUST_DEFAULT_AGENT ? fallback : undefined
  }
  return agent === RUST_DEFAULT_AGENT ? undefined : agent
}

type LocalEngineSendArgs = {
  instanceId: string
  sessionId: string
  folder: string | undefined
  session: { agent?: string; model: { providerId: string; modelId: string } }
  prompt: string
  extraParts: any[]
  userMessage: { id: string; parts: any[]; createdAt: number; displayMetadata: any }
}

async function sendViaLocalEngine(args: LocalEngineSendArgs): Promise<void> {
  const { instanceId, sessionId, session, userMessage } = args
  const ui = preferences()
  const store = messageStoreBus.getOrCreate(instanceId)
  const key = localRunKey(instanceId, sessionId)
  if (localEngineRuns.has(key)) {
    throw new Error("Claude Code (Rust) is already running in this session")
  }

  const assistantId = createId("msg")
  const agent = rustAgentFor(session.agent)
  // Models picked from the Claude Code (Rust) provider go to the agent as --model.
  const model = session.model.providerId === RUST_PROVIDER_ID && session.model.modelId ? session.model.modelId : undefined
  const attachments: LocalEngineAttachment[] = args.extraParts.map((part) =>
    part.type === "file"
      ? { type: "file" as const, url: String(part.url ?? ""), filename: part.filename, mime: part.mime }
      : { type: "text" as const, text: String(part.text ?? "") },
  )
  const built = buildLocalEnginePrompt(args.prompt, attachments)

  const upsertAssistant = (parts: HistoryPart[], status: "streaming" | "complete" | "error") => {
    store.upsertMessage({
      id: assistantId,
      sessionId,
      role: "assistant",
      status,
      // Text and tool parts, shaped like OpenCode's so the same cards render.
      // Not synthetic: the message view hides synthetic assistant text.
      parts: parts.map((part, index) => ({ ...toOpencodePart(sessionId, assistantId, part, index), synthetic: false })),
      createdAt: userMessage.createdAt,
      updatedAt: Date.now(),
      isEphemeral: true,
    })
  }
  const textOnly = (text: string): HistoryPart[] => [{ type: "text", text }]
  // OpenCode would echo the prompt back as real parts; the local engine doesn't,
  // so the optimistic (synthetic, partly hidden) parts become the real ones.
  const userParts = userMessage.parts.map((part) => ({ ...part, synthetic: false }))
  const upsertUser = (status: "sending" | "complete") => {
    store.upsertMessage({
      id: userMessage.id,
      sessionId,
      role: "user",
      status,
      parts: userParts,
      createdAt: userMessage.createdAt,
      updatedAt: Date.now(),
      isEphemeral: true,
      clientPromptDisplayMetadata: userMessage.displayMetadata,
    })
  }

  upsertUser("sending")
  upsertAssistant(textOnly("Running Claude Code (Rust)…"), "streaming")
  setSessionStatus(instanceId, sessionId, "working")

  const controller = new AbortController()
  localEngineRuns.set(key, controller)

  // Re-render at most every 60 ms while the reply streams in.
  let pending: HistoryPart[] | null = null
  let flushTimer: ReturnType<typeof setTimeout> | null = null
  // Delegated tasks (protocol 2) get sessions of their own, filled in as they run.
  const folder = args.folder || instances().get(instanceId)?.folder || ""
  const pendingTasks = new Map<string, LocalTaskView>()
  // Assigned from the stream callback, which the compiler cannot see.
  let liveReply = null as LocalEngineReply | null
  const syncTasks = (tasks: LocalTaskView[]) => syncLocalTaskSessions(instanceId, folder, tasks)
  const flush = () => {
    flushTimer = null
    // Tasks first: the parent's Task card opens its task's session, which must exist by then.
    if (pendingTasks.size) {
      const tasks = [...pendingTasks.values()]
      pendingTasks.clear()
      syncTasks(tasks)
    }
    if (pending) upsertAssistant(pending, "streaming")
    pending = null
    // After the reply's parts, so a question finds the tool card it belongs to.
    if (liveReply) syncLocalQuestions(instanceId, liveReply, { sessionId, assistantId })
  }
  let lastParts: HistoryPart[] = []

  try {
    log.info("sendMessage.claudeCodeRust", { instanceId, sessionId, agent, model, cwd: args.folder })
    const response = await serverApi.runLocalEngine(
      {
        prompt: built.prompt,
        cwd: args.folder || undefined,
        sessionKey: sessionId,
        agent,
        model,
        variant: getThinkingVariantToSend(instanceId, session.model),
        persist: ui.rustPlaygroundPersist,
        uploads: built.uploads,
        attachmentNames: built.attachmentNames,
        displayText: args.prompt,
        // Saved history reuses these ids, so a reload shows the same messages.
        messageIds: { user: userMessage.id, assistant: assistantId },
      },
      controller.signal,
    )
    // The server has the message now; it's saved even if this page goes away.
    upsertUser("complete")
    const result = await readLocalEngineStream(response, (ev, reply, changed) => {
      liveReply = reply
      if (ev.type === "usage") recordLocalUsage(instanceId, sessionId, assistantId, reply.usage, reply.model || model || session.model.modelId, userMessage.createdAt + 1)
      for (const task of reply.takeChangedTasks()) pendingTasks.set(task.taskId, task)
      // A workflow the manager started runs in a session of its own: list it now, and keep looking for its notification.
      const started = reply.takeNewWorkflows()
      if (started.length > 0) registerLocalWorkflows(instanceId, folder, sessionId, started)
      const questionsChanged = reply.hasQuestionChanges()
      if (!changed && pendingTasks.size === 0 && !questionsChanged) return
      if (changed) {
        // Copy: the reply keeps mutating its parts as events arrive.
        lastParts = reply.parts.map((p) => ({ ...p }))
        pending = lastParts
      }
      if (!flushTimer) flushTimer = setTimeout(flush, 60)
    })
    if (flushTimer) clearTimeout(flushTimer)
    // Final state of every task, then the reply that links to them.
    syncTasks(result.tasks)
    pendingTasks.clear()
    upsertUser("complete")
    upsertAssistant(result.parts, result.isError ? "error" : "complete")
    if (liveReply) settleLocalQuestions(instanceId, liveReply, { sessionId, assistantId })
    recordLocalUsage(instanceId, sessionId, assistantId, result.usage, result.model || model || session.model.modelId, userMessage.createdAt + 1)
  } catch (error) {
    if (flushTimer) clearTimeout(flushTimer)
    // Tasks still running when the stream broke did not finish: stopped by the user, or cut off.
    if (liveReply) {
      liveReply.closeOpenTasks(controller.signal.aborted ? "aborted" : "failed")
      settleLocalQuestions(instanceId, liveReply, { sessionId, assistantId })
      syncTasks(liveReply.tasks)
      pendingTasks.clear()
    }
    if (controller.signal.aborted) {
      upsertUser("complete")
      const stopped = lastParts.map((p) =>
        p.type === "tool" && p.status === "running" ? { ...p, status: "error" as const, output: "Stopped", endedAt: Date.now() } : p,
      )
      upsertAssistant([...stopped, { type: "text", text: "_(stopped)_" }], "complete")
      return
    }
    log.error("Claude Code (Rust) run failed", error)
    const message = isUnauthorizedError(error)
      ? "CodeNomad says this browser is not signed in. Sign in again at /login, then resend."
      : error instanceof Error
        ? error.message
        : String(error)
    upsertAssistant(textOnly(message), "error")
    throw error
  } finally {
    localEngineRuns.delete(key)
    setSessionStatus(instanceId, sessionId, "idle")
    // The server names a new local session after its first prompt; mirror that.
    if (isLocalSessionId(sessionId) && args.prompt.trim()) {
      withSession(instanceId, sessionId, (current) => {
        if (current.title === "New Session") current.title = args.prompt.trim().replace(/\s+/g, " ").slice(0, 60)
      })
    }
  }
}

/** Revert for sessions run by Claude Code (Rust): drop the message and everything after it. */
async function revertLocalEngineSession(instanceId: string, sessionId: string, messageId: string): Promise<void> {
  await serverApi.truncateLocalHistory(sessionId, messageId)
  const store = messageStoreBus.getOrCreate(instanceId)
  const ids = store.getSessionMessageIds(sessionId)
  const index = ids.indexOf(messageId)
  if (index >= 0) for (const id of ids.slice(index)) removeMessageV2(instanceId, id)
  updateSessionInfo(instanceId, sessionId)
}

async function sendMessage(
  instanceId: string,
  sessionId: string,
  prompt: string,
  attachments: any[] = [],
): Promise<void> {
  const instance = instances().get(instanceId)
  if (!instance) {
    throw new Error("Instance not ready")
  }

  // Local sessions exist only in CodeNomad, so they always use the local engine.
  const useRust = preferences().useRustPlaygroundEngine || isLocalSessionId(sessionId)
  if (!useRust && !instance.client) {
    throw new Error("Instance not ready")
  }

  const instanceSessions = sessions().get(instanceId)
  const session = instanceSessions?.get(sessionId)
  if (!session) {
    throw new Error("Session not found")
  }

  const messageId = createId("msg")
  const textPartId = createId("prt")

  const preparedPrompt = preparePromptDisplayText(prompt, attachments)

  const optimisticParts: any[] = [
    {
      id: textPartId,
      type: "text" as const,
      text: preparedPrompt.promptToSend,
      synthetic: true,
      renderCache: undefined,
    },
  ]

  const requestParts: any[] = [
    {
      type: "text" as const,
      text: preparedPrompt.promptToSend,
    },
  ]

  if (attachments.length > 0) {
    for (const att of attachments) {
      const source = att.source
      if (source.type === "file") {
        const partId = createId("prt")
        requestParts.push({
          type: "file" as const,
          url: att.url,
          mime: source.mime,
          filename: att.filename,
        })
        optimisticParts.push({
          id: partId,
          type: "file" as const,
          url: att.url,
          mime: source.mime,
          filename: att.filename,
          synthetic: true,
        })
      } else if (source.type === "text") {
        const display: string | undefined = att.display
        const value: unknown = source.value
        const isPastedPlaceholder = typeof display === "string" && /^pasted #\d+/.test(display)
        const isPathPlaceholder = typeof display === "string" && /^path:/.test(display)

        // Skip path: attachments from being sent as separate parts (content is already in prompt)
        // Skip pasted placeholders too (already resolved in prompt)
        if (isPastedPlaceholder || isPathPlaceholder || typeof value !== "string") {
          continue
        }

        const partId = createId("prt")
        requestParts.push({
          type: "text" as const,
          text: value,
        })
        optimisticParts.push({
          id: partId,
          type: "text" as const,
          text: value,
          synthetic: true,
          renderCache: undefined,
        })
      }
    }
  }

  const store = messageStoreBus.getOrCreate(instanceId)
  const createdAt = Date.now()

  clearConversationPlaybackForSession(instanceId, sessionId)

  store.upsertMessage({
    id: messageId,
    sessionId,
    role: "user",
    status: "sending",
    parts: optimisticParts,
    createdAt,
    updatedAt: createdAt,
    isEphemeral: true,
    clientPromptDisplayMetadata: preparedPrompt.displayMetadata,
  })

  withSession(instanceId, sessionId, () => {
    /* trigger reactivity for legacy session data */
  })

  if (useRust) {
    const worktreeFolder = getWorktreeDirectoryForSession(instanceId, sessionId, instance.folder)
    await sendViaLocalEngine({
      instanceId,
      sessionId,
      folder: worktreeFolder,
      session,
      prompt: preparedPrompt.promptToSend,
      extraParts: requestParts.slice(1),
      userMessage: {
        id: messageId,
        parts: optimisticParts,
        createdAt,
        displayMetadata: preparedPrompt.displayMetadata,
      },
    })
    return
  }

  const client = getRootClient(instanceId)

  // Resolve the session model through the engine-boundary helper so a stale
  // claude-code-rust/* selection never reaches the OpenCode promptAsync
  // payload. Variant is sent only on exact pass-through (unmapped model).
  const resolvedModel = openCodeModelForSession(
    session.model,
    providers().get(instanceId) || [],
    getRustCatalogModels(instanceId),
  )
  const isPassThrough =
    !!resolvedModel &&
    resolvedModel.providerId === session.model.providerId &&
    resolvedModel.modelId === session.model.modelId

  const requestBody = {
    parts: requestParts,
    ...(session.agent && { agent: session.agent }),
    ...(resolvedModel && {
      model: {
        providerID: resolvedModel.providerId,
        modelID: resolvedModel.modelId,
      },
    }),
    ...(isPassThrough &&
      (() => {
        const variant = getThinkingVariantToSend(instanceId, session.model)
        return variant ? { variant } : {}
      })()),
  }

  log.info("sendMessage", {
    instanceId,
    sessionId,
    requestBody,
  })

  try {
    log.info("session.promptAsync", { instanceId, sessionId, requestBody })
    const workspacePayload = await getSessionWorkspacePayload(instanceId, sessionId)
    await requestData(
      client.session.promptAsync({
        sessionID: sessionId,
        ...workspacePayload,
        ...(requestBody as any),
      }),
      "session.promptAsync",
    )
  } catch (error) {
    log.error("Failed to send prompt", error)
    throw error
  }
}

async function executeCustomCommand(
  instanceId: string,
  sessionId: string,
  commandName: string,
  args: string,
): Promise<void> {
  const instance = instances().get(instanceId)
  // Claude Code (Rust) runs its skills itself: "/name args" is a normal prompt to it.
  if (instance && (preferences().useRustPlaygroundEngine || isLocalSessionId(sessionId))) {
    await sendMessage(instanceId, sessionId, `/${commandName}${args.trim() ? ` ${args.trim()}` : ""}`)
    return
  }
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  const client = getRootClient(instanceId)

  const session = sessions().get(instanceId)?.get(sessionId)
  if (!session) {
    throw new Error("Session not found")
  }

  const body: {
    command: string
    arguments: string
    messageID: string
    agent?: string
    model?: string
    variant?: string
  } = {
    command: commandName,
    arguments: args,
    messageID: createId("msg"),
  }

  if (session.agent) {
    body.agent = session.agent
  }

  // Resolve through the engine-boundary helper so claude-code-rust/* never
  // reaches the OpenCode session.command payload. Variant is sent only on
  // exact pass-through (unmapped model).
  const resolvedModel = openCodeModelForSession(
    session.model,
    providers().get(instanceId) || [],
    getRustCatalogModels(instanceId),
  )
  if (resolvedModel) {
    body.model = `${resolvedModel.providerId}/${resolvedModel.modelId}`
    const isPassThrough =
      resolvedModel.providerId === session.model.providerId && resolvedModel.modelId === session.model.modelId
    if (isPassThrough) {
      const variant = getThinkingVariantToSend(instanceId, session.model)
      if (variant) body.variant = variant
    }
  }

  await requestData(
    client.session.command({
      sessionID: sessionId,
      ...(await getSessionWorkspacePayload(instanceId, sessionId)),
      ...(body as any),
    }),
    "session.command",
  )
}

async function runShellCommand(instanceId: string, sessionId: string, command: string): Promise<void> {
  const instance = instances().get(instanceId)
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  const client = getRootClient(instanceId)

  const session = sessions().get(instanceId)?.get(sessionId)
  if (!session) {
    throw new Error("Session not found")
  }

  const agent = session.agent || "build"

  await requestData(
    client.session.shell({
      sessionID: sessionId,
      ...(await getSessionWorkspacePayload(instanceId, sessionId)),
      agent,
      command,
    }),
    "session.shell",
  )
}

type AbortSessionOutcome = "aborted" | "idle" | "failed"

function getOpencodeErrorTag(error: unknown): string | undefined {
  if (!error || typeof error !== "object") return undefined
  const record = error as Record<string, unknown>
  if (typeof record._tag === "string") return record._tag
  if (typeof record.name === "string") return record.name
  return undefined
}

function isAbortNothingToCancel(error: unknown): boolean {
  const tag = getOpencodeErrorTag(error)
  return tag === "BadRequest" || tag === "InvalidRequestError"
}

function isLocallyActiveSessionStatus(status: SessionStatus | undefined): boolean {
  return status === "working" || status === "compacting"
}

function collectSessionFamilyIds(instanceId: string, sessionId: string): string[] {
  const root = getSessionRoot(instanceId, sessionId)
  const rootId = root?.id ?? sessionId
  const ids = new Set<string>([sessionId, rootId])

  for (const member of getSessionFamily(instanceId, rootId)) {
    ids.add(member.id)
  }

  return [...ids]
}

async function fetchOpenCodeSessionStatuses(
  instanceId: string,
): Promise<Record<string, unknown>> {
  const instance = instances().get(instanceId)
  if (!instance?.client) return {}

  const client = getRootClient(instanceId)
  const result = await client.session.status()
  if (result.data && typeof result.data === "object") {
    return result.data as Record<string, unknown>
  }
  return {}
}

function isServerActiveSessionStatus(rawStatus: unknown): boolean {
  if (!rawStatus || typeof rawStatus !== "object") return false
  return mapSdkSessionStatus(rawStatus as Parameters<typeof mapSdkSessionStatus>[0]) === "working"
}

async function resolveSessionAbortTargets(instanceId: string, sessionId: string): Promise<string[]> {
  const familyIds = collectSessionFamilyIds(instanceId, sessionId)
  const familyIdSet = new Set(familyIds)
  const root = getSessionRoot(instanceId, sessionId)
  const rootId = root?.id ?? sessionId
  const instanceSessions = sessions().get(instanceId)

  const locallyActive = new Set<string>()
  for (const id of familyIds) {
    const status = instanceSessions?.get(id)?.status
    if (isLocallyActiveSessionStatus(status)) {
      locallyActive.add(id)
    }
  }

  let serverActive = new Set<string>()
  try {
    const statusById = await fetchOpenCodeSessionStatuses(instanceId)
    for (const id of familyIds) {
      if (isServerActiveSessionStatus(statusById[id])) {
        serverActive.add(id)
      }
    }
  } catch (error) {
    log.warn("resolveSessionAbortTargets: session.status unavailable, using local state only", {
      instanceId,
      sessionId,
      error,
    })
  }

  const targets = new Set<string>()
  for (const id of locallyActive) targets.add(id)
  for (const id of serverActive) targets.add(id)

  const currentStatus = instanceSessions?.get(sessionId)?.status
  if (isLocallyActiveSessionStatus(currentStatus)) {
    targets.add(sessionId)
    targets.add(rootId)
  }

  if (targets.size === 0) {
    targets.add(sessionId)
    targets.add(rootId)
  }

  const ordered: string[] = []
  const pushTarget = (id: string) => {
    if (!familyIdSet.has(id)) return
    if (!ordered.includes(id)) ordered.push(id)
  }

  pushTarget(sessionId)
  pushTarget(rootId)
  for (const id of targets) {
    if (id !== sessionId && id !== rootId) pushTarget(id)
  }

  return ordered
}

async function refreshSessionFamilyStatus(instanceId: string, sessionIds: string[]): Promise<void> {
  if (sessionIds.length === 0) return

  try {
    const statusById = await fetchOpenCodeSessionStatuses(instanceId)
    for (const id of sessionIds) {
      const rawStatus = statusById[id]
      if (rawStatus && typeof rawStatus === "object") {
        setSessionStatus(instanceId, id, mapSdkSessionStatus(rawStatus as Parameters<typeof mapSdkSessionStatus>[0]))
      }
    }
  } catch (error) {
    log.warn("refreshSessionFamilyStatus failed", { instanceId, sessionIds, error })
  }
}

async function abortSessionOnce(instanceId: string, sessionId: string): Promise<AbortSessionOutcome> {
  const instance = instances().get(instanceId)
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  const client = getRootClient(instanceId)

  log.info("session.abort", { instanceId, sessionId })
  const result = await client.session.abort({
    sessionID: sessionId,
    ...(await getSessionWorkspacePayload(instanceId, sessionId)),
  })

  if ((result as { error?: unknown } | undefined)?.error) {
    const error = (result as { error: unknown }).error
    if (isAbortNothingToCancel(error)) {
      log.info("abortSessionOnce: nothing to abort, session already idle", { instanceId, sessionId })
      return "idle"
    }

    await requestData(Promise.resolve(result), "session.abort")
    return "failed"
  }

  await requestData(Promise.resolve(result), "session.abort")
  log.info("abortSessionOnce complete", { instanceId, sessionId })
  return "aborted"
}

async function abortSession(instanceId: string, sessionId: string): Promise<void> {
  log.info("abortSession", { instanceId, sessionId })

  // A local session is stopped on the server: its own run (this tab's, or one a reloaded page is only watching), or,
  // for a delegated task's session, that task alone; the run it belongs to goes on.
  if (hasLocalEngineRun(instanceId, sessionId) || isLocalSessionId(sessionId)) {
    await abortLocalEngineRun(instanceId, sessionId)
    return
  }

  const targets = await resolveSessionAbortTargets(instanceId, sessionId)
  log.info("abortSession targets", { instanceId, sessionId, targets })

  let anyAborted = false
  let firstFailure: unknown = null

  for (const targetId of targets) {
    try {
      const outcome = await abortSessionOnce(instanceId, targetId)
      if (outcome === "aborted") anyAborted = true
    } catch (error) {
      firstFailure ??= error
      log.error("Failed to abort session target", { instanceId, sessionId, targetId, error })
    }
  }

  await refreshSessionFamilyStatus(instanceId, targets)

  if (firstFailure) {
    throw firstFailure
  }

  if (!anyAborted) {
    log.info("abortSession: all targets already idle", { instanceId, sessionId, targets })
  }
}

/** Stop the current session and any busy members of its NomadWorks/subagent family. */
async function pauseSession(instanceId: string, sessionId: string): Promise<void> {
  await abortSession(instanceId, sessionId)
}

async function updateSessionAgent(instanceId: string, sessionId: string, agent: string): Promise<void> {
  const instanceSessions = sessions().get(instanceId)
  const session = instanceSessions?.get(sessionId)
  if (!session) {
    throw new Error("Session not found")
  }

  const nextModel = await getDefaultModel(instanceId, agent)
  const shouldApplyModel = isModelValid(instanceId, nextModel)

  withSession(instanceId, sessionId, (current) => {
    current.agent = agent
    if (shouldApplyModel) {
      current.model = nextModel
    }
  })

  if (agent && shouldApplyModel) {
    await setAgentModelPreference(instanceId, agent, nextModel)
  }

  if (isLocalSessionId(sessionId)) {
    await serverApi
      .updateLocalSession(sessionId, { agent, ...(shouldApplyModel ? { model: nextModel } : {}) })
      .catch((error) => log.warn("Failed to save local session agent", error))
  }

  if (shouldApplyModel) {
    updateSessionInfo(instanceId, sessionId)
  }
}

async function updateSessionModel(
  instanceId: string,
  sessionId: string,
  model: { providerId: string; modelId: string },
): Promise<void> {
  const instanceSessions = sessions().get(instanceId)
  const session = instanceSessions?.get(sessionId)
  if (!session) {
    throw new Error("Session not found")
  }

  if (!isModelValid(instanceId, model)) {
    log.warn("Invalid model selection", model)
    return
  }

  withSession(instanceId, sessionId, (current) => {
    current.model = model
  })

  if (session.agent) {
    await setAgentModelPreference(instanceId, session.agent, model)
  }
  addRecentModelPreference(model)

  if (isLocalSessionId(sessionId)) {
    await serverApi.updateLocalSession(sessionId, { model }).catch((error) => log.warn("Failed to save local session model", error))
  }

  updateSessionInfo(instanceId, sessionId)
}

async function renameSession(instanceId: string, sessionId: string, nextTitle: string): Promise<void> {
  const instance = instances().get(instanceId)
  const isLocal = isLocalSessionId(sessionId)
  if (!instance || (!instance.client && !isLocal)) {
    throw new Error("Instance not ready")
  }

  const session = sessions().get(instanceId)?.get(sessionId)
  if (!session) {
    throw new Error("Session not found")
  }

  const trimmedTitle = nextTitle.trim()
  if (!trimmedTitle) {
    throw new Error("Session title is required")
  }

  if (isLocal) {
    await serverApi.updateLocalSession(sessionId, { title: trimmedTitle })
  } else {
    const client = getRootClient(instanceId)
    await requestData(
      client.session.update({
        sessionID: sessionId,
        ...(await getSessionWorkspacePayload(instanceId, sessionId)),
        title: trimmedTitle,
      }),
      "session.update",
    )
  }

  withSession(instanceId, sessionId, (current) => {
    current.title = trimmedTitle
    const time = { ...(current.time ?? {}) }
    time.updated = Date.now()
    current.time = time
  })
}

async function deleteMessagePart(instanceId: string, sessionId: string, messageId: string, partId: string): Promise<void> {
  if (!instanceId || !sessionId || !messageId || !partId) return
  const instance = instances().get(instanceId)
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  const client = getRootClient(instanceId)

  await requestData(
    client.part.delete({
      sessionID: sessionId,
      ...(await getSessionWorkspacePayload(instanceId, sessionId)),
      messageID: messageId,
      partID: partId,
    }),
    "part.delete",
  )

  // Optimistic removal; SSE will also broadcast a part-removed event.
  removeMessagePartV2(instanceId, messageId, partId)
  updateSessionInfo(instanceId, sessionId)
}

async function deleteMessage(instanceId: string, sessionId: string, messageId: string): Promise<void> {
  if (!instanceId || !sessionId || !messageId) return
  const instance = instances().get(instanceId)
  if (isLocalSessionId(sessionId) || (instance && !instance.client)) {
    if (hasLocalEngineRun(instanceId, sessionId)) {
      throw new Error("Can't delete this message while Claude Code (Rust) is running. Stop it first, then try again.")
    }
    await serverApi.deleteLocalHistoryMessage(sessionId, messageId)
    removeMessageV2(instanceId, messageId)
    updateSessionInfo(instanceId, sessionId)
    return
  }
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  // An OpenCode session can hold Claude Code (Rust) turns, which CodeNomad keeps.
  const local = await serverApi.deleteLocalHistoryMessage(sessionId, messageId).catch(() => null)
  if (local?.deleted) {
    removeMessageV2(instanceId, messageId)
    updateSessionInfo(instanceId, sessionId)
    return
  }

  const client = getRootClient(instanceId)

  const result = await client.session.deleteMessage({
    sessionID: sessionId,
    messageID: messageId,
    ...(await getSessionWorkspacePayload(instanceId, sessionId)),
  })

  // Unlike abortSession's 400 (nothing to cancel, desired end state already
  // holds), a 409 here is SessionBusyError: the message is still actively
  // being streamed into. Deletion did NOT happen, so this must surface as a
  // real failure — not be swallowed — or the UI would show the message gone
  // while the server keeps writing to it.
  const errorTag = getOpencodeErrorTag((result as { error?: unknown } | undefined)?.error)
  if (errorTag === "SessionBusyError") {
    log.info("deleteMessage: session busy, message still streaming", { instanceId, sessionId, messageId })
    throw new OpencodeApiError("Can't delete this message — it's still being generated. Stop the session first, then try again.")
  }

  await requestData(Promise.resolve(result), "session.message.delete")

  // Optimistic removal; SSE will also broadcast a message-removed event.
  removeMessageV2(instanceId, messageId)
  updateSessionInfo(instanceId, sessionId)
}

export {
  abortSession,
  revertLocalEngineSession,
  deleteMessage,
  deleteMessagePart,
  executeCustomCommand,
  getOpencodeErrorTag,
  getSessionWorkspacePayload,
  pauseSession,
  renameSession,
  runShellCommand,
  sendMessage,
  updateSessionAgent,
  updateSessionModel,
}
