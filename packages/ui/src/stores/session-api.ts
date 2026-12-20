import {
  getIdleSinceForStatusTransition,
  isSelectablePrimaryAgent,
  mapSdkSessionRetry,
  mapSdkSessionStatus,
  type ModelAvailability,
  type Session,
  type SessionStatus,
} from "../types/session"
import type { Message } from "../types/message"
import { availabilityFromCachedModel } from "../lib/model-sync/availability"
import {
  cacheCapabilitiesFromRecord,
  engineCapabilitiesFromSdk,
  mergeCapabilities,
} from "../lib/model-sync/capabilities"
import type { Session as SDKSession, SessionListResponse } from "@opencode-ai/sdk/v2/client"

import { instances } from "./instances"
import { preferences, setAgentModelPreference } from "./preferences"
import {
  activeSessionId,
  agents,
  clearSessionDraftPrompt,
  getDescendantSessions,
  isBlankSession,
  messagesLoaded,
  getSessionMessagesLoadError,
  pruneDraftPrompts,
  providers,
  setActiveSessionId,
  setAgents,
  setMessagesLoaded,
  setSessionMessagesLoadError,
  setProviders,
  setSessionInfoByInstance,
  setSessions,
  sessions,
  getSessionRoot,
  withSession,
  loading,
  setLoading,
  cleanupBlankSessions,
  syncInstanceSessionIndicator,
  updateThreadTotalsForParent,
  setSessionPage,
  prependSessionListId,
  removeSessionListId,
  beginSessionSearch,
  clearSessionSearch,
  isLatestSessionSearch,
  setSessionSearchResults,
  setSessionStatus,
} from "./session-state"
import { DEFAULT_MODEL_OUTPUT_LIMIT, getDefaultModel, isModelValid } from "./session-models"
import { fetchLocalLlmProvider, mergeLocalLlmProviders } from "../lib/local-llm-providers"
import { normalizeMessagePart } from "./message-v2/normalizers"
import { updateSessionInfo, updateSessionInfoForInstance } from "./message-v2/session-info"
import { seedSessionMessagesV2, reconcilePendingPermissionsV2, reconcilePendingQuestionsV2 } from "./message-v2/bridge"
import { attachedLocalSessions, getLocalRunAttacher } from "./local-run-attacher"
import { messageStoreBus } from "./message-v2/bus"
import { clearCacheForSession } from "../lib/global-cache"
import {
  beginInstanceResourceFetch,
  completeInstanceResourceFetch,
} from "../lib/connection-recovery"
import { getLogger } from "../lib/logger"
import { requestData } from "../lib/opencode-api"
import { getRootClient } from "./opencode-client"
import {
  ensureWorktreeMapLoaded,
  ensureWorktreesLoaded,
  getWorktreeSlugForSession,
  migrateLegacyWorktreeMapToSessionMetadata,
  pruneStaleLegacyWorktreeMapEntries,
  removeLegacyParentSessionMapping,
  setWorktreeSlugForParentSession,
} from "./worktrees"
import { getOpenCodeWorkspaceIdForSession } from "./opencode-workspaces"
import { hydrateSessionMetadataWithClient } from "./session-metadata"
import { PROJECT_SESSION_LIST_LIMIT, buildProjectSessionListOptions } from "./session-list-options"
import { serverApi } from "../lib/api-client"
import {
  catalogAgents,
  catalogCommands,
  catalogProvider,
  historyToApiMessages,
  isLocalSessionId,
  liveTaskSessions,
  localEngineRuns,
  localRunKey,
  RUST_DEFAULT_AGENT,
  RUST_PROVIDER_ID,
  type LocalSessionRecord,
  type LocalWorkflowView,
  workflowSessionRecord,
  openCodeModelForSession,
  type RustCatalog,
  type RustCatalogModel,
} from "../lib/local-engine"
import { setCommands } from "./commands"

const log = getLogger("api")

function getErrorMessage(error: unknown): string {
  if (!error) return "Failed to load messages"

  const cause = (error as any)?.cause
  if (cause && cause !== error) {
    const causeMessage = getErrorMessage(cause)
    if (causeMessage) return causeMessage
  }

  const dataMessage = (error as any)?.data?.message
  if (typeof dataMessage === "string" && dataMessage.trim()) return dataMessage

  const errorMessage = (error as any)?.message
  if (typeof errorMessage === "string" && errorMessage.trim()) return errorMessage

  const errorText = (error as any)?.error
  if (typeof errorText === "string" && errorText.trim()) return errorText

  return "Failed to load messages"
}

async function getSessionWorkspacePayload(instanceId: string, sessionId: string): Promise<{ workspace?: string }> {
  const workspace = await getOpenCodeWorkspaceIdForSession(instanceId, sessionId)
  if (workspace && workspace.startsWith("wrk")) {
    return { workspace }
  }
  return {}
}

interface SessionForkResponse {
  id: string
  title?: string
  parentID?: string | null
  agent?: string
  model?: {
    providerID?: string
    modelID?: string
  }
  metadata?: Record<string, unknown>
  time?: {
    created?: number
    updated?: number
  }
  revert?: {
    messageID?: string
    partID?: string
    snapshot?: string
    diff?: string
  }
}

type V2SessionListOptions = {
  directory?: string
  search?: string
}

type ProjectSessionListResponse = {
  data: SDKSession[]
}

function getKnownParentId(session: SDKSession | Session): string | null | undefined {
  return (session as any).parentID ?? (session as Session).parentId
}

function hasMissingParentChain(session: SDKSession, loaded: Map<string, SDKSession | Session>): boolean {
  let current: SDKSession | Session = session
  const seen = new Set<string>()

  while (getKnownParentId(current)) {
    const parentId = getKnownParentId(current)
    if (!parentId) return false
    if (seen.has(parentId)) return false
    seen.add(parentId)
    const parent = loaded.get(parentId)
    if (!parent) return true
    current = parent
  }

  return false
}

async function fetchV2Sessions(instanceId: string, options: V2SessionListOptions): Promise<ProjectSessionListResponse> {
  const client = getRootClient(instanceId)
  const listOptions = buildProjectSessionListOptions(options)
  const data = await requestData<SessionListResponse>(client.session.list(listOptions), "session.list")
  return { data }
}

function getV2SessionItems(response: ProjectSessionListResponse): SDKSession[] {
  return response.data
}

async function hydrateMissingSessionMetadata(instanceId: string, sessionIds: string[]): Promise<void> {
  const uniqueIds = Array.from(new Set(sessionIds)).filter(Boolean)
  if (uniqueIds.length === 0) return

  const client = getRootClient(instanceId)
  for (const sessionId of uniqueIds) {
    const session = sessions().get(instanceId)?.get(sessionId)
    if (!session || session.metadata !== undefined) continue
    try {
      await hydrateSessionMetadataWithClient(client, instanceId, sessionId)
    } catch (error) {
      log.warn("Failed to hydrate session metadata", { instanceId, sessionId, error })
    }
  }
}

async function ensureV2ParentChainsLoaded(instanceId: string, apiSessions: SDKSession[], directory?: string): Promise<void> {
  const currentSessions = sessions().get(instanceId) ?? new Map<string, Session>()
  const loaded = new Map<string, SDKSession | Session>(currentSessions)
  for (const session of apiSessions) loaded.set(session.id, session)

  if (!apiSessions.some((session) => hasMissingParentChain(session, loaded))) return

  const page = await fetchV2Sessions(instanceId, { directory })
  const items = getV2SessionItems(page)
  if (items.length === 0) return

  setSessions((prev) => {
    const next = new Map(prev)
    const instanceSessions = new Map(next.get(instanceId) ?? new Map())

    for (const apiSession of items) {
      const existingSession = instanceSessions.get(apiSession.id)
      instanceSessions.set(apiSession.id, toClientSessionV2(instanceId, apiSession, existingSession))
      loaded.set(apiSession.id, apiSession)
    }

    next.set(instanceId, instanceSessions)
    return next
  })
}

/** Sessions we marked "working" because a local-engine run was still going on the server. */
const pendingLocalRefresh = new Set<string>()

// ---------------------------------------------------------------- local engine sessions
// Sessions made while the local engine (Claude Code CLI / Rust) is on live in
// CodeNomad's server, not OpenCode, so they work without an OpenCode instance.

/** True when the server says work is going on in the session: a turn, a delegated task, or a workflow runner. */
export function localRecordIsBusy(record: LocalSessionRecord): boolean {
  return record.running === true || record.taskStatus === "running" || record.workflow?.status === "running"
}

function localRecordToSession(instanceId: string, record: LocalSessionRecord, existing?: Session): Session {
  return {
    id: record.id,
    instanceId,
    title: record.title || "New Session",
    // Delegated tasks hang under the session (or task) that dispatched them, like OpenCode's subagent sessions.
    parentId: record.parentId ?? null,
    agent: existing?.agent || record.agent || "",
    model: existing?.model?.modelId ? existing.model : record.model ?? { providerId: "", modelId: "" },
    status: existing?.status ?? (localRecordIsBusy(record) ? "working" : "idle"),
    retry: existing?.retry ?? null,
    idleSince: existing?.idleSince ?? null,
    version: existing?.version || "0",
    time: { created: record.createdAt, updated: record.updatedAt },
    metadata: existing?.metadata,
  } as Session
}

export function upsertLocalSessions(instanceId: string, records: LocalSessionRecord[]) {
  setSessions((prev) => {
    const next = new Map(prev)
    const instanceSessions = new Map(next.get(instanceId) ?? new Map())
    for (const record of records) {
      instanceSessions.set(record.id, localRecordToSession(instanceId, record, instanceSessions.get(record.id)))
    }
    next.set(instanceId, instanceSessions)
    return next
  })
  // Oldest first, so the newest ends up at the top of the list.
  for (const record of [...records].sort((a, b) => a.updatedAt - b.updatedAt)) {
    prependSessionListId(instanceId, record.id)
  }
  syncInstanceSessionIndicator(instanceId)
  // After a reload the page is not streaming anything: follow each session the server says is busy, so its
  // output appears and its badge clears when it ends. (Declared below; called only after the module has loaded.)
  for (const record of records) {
    if (record.running || record.watching) followLocalRuns(instanceId, record.id)
  }
}

// ---------------------------------------------------------------- background workflows
// The Product Manager starts a workflow and its turn ends; the Workflow Runner works in a session of its
// own, and when it is done a notification message appears in the manager's session and gets a turn. That
// happens on the server with nobody streaming it, so a page that knows a runner is at work looks at the
// manager's history every few seconds until nothing is pending.

/** Follows the session's runs live when the attach is there, else looks at its history every few seconds. */
function followLocalRuns(instanceId: string, sessionId: string) {
  const attacher = getLocalRunAttacher()
  if (attacher) attacher(instanceId, sessionId)
  else watchLocalWorkflows(instanceId, sessionId)
}

const WORKFLOW_WATCH_MS = 3000
const workflowWatchers = new Map<string, ReturnType<typeof setTimeout>>()

/** Lists the runner sessions a run just started, and watches the manager for their notifications. */
export function registerLocalWorkflows(instanceId: string, folder: string, managerSessionId: string, workflows: LocalWorkflowView[]) {
  if (workflows.length === 0) return
  const records = workflows.map((w) => workflowSessionRecord({ ...w, managerSessionId }, folder))
  upsertLocalSessions(instanceId, records)
  for (const w of workflows) setSessionStatus(instanceId, w.sessionId, "working")
  followLocalRuns(instanceId, managerSessionId)
}

/**
 * Re-reads the manager's history while a background workflow of it is pending, and shows what arrives
 * (the notification and the manager's turn on it). `runners`: sessions to mark idle when they stop.
 */
export function watchLocalWorkflows(instanceId: string, managerSessionId: string, runners: string[] = []) {
  const key = `${instanceId}\u0000${managerSessionId}`
  if (workflowWatchers.has(key)) return
  const known = new Set(runners)
  const poll = async () => {
    workflowWatchers.delete(key)
    // This tab's own run is streaming into the session: the stream shows it, and the next look comes after.
    if (localEngineRuns.has(localRunKey(instanceId, managerSessionId))) {
      scheduleNext()
      return
    }
    try {
      const state = await serverApi.fetchLocalEngineHistory(managerSessionId)
      const shown = messageStoreBus.getOrCreate(instanceId).getSessionMessageIds(managerSessionId).length
      // More saved messages than shown: the notification (and the turn on it) arrived.
      if (state.messages.length > shown || state.running) {
        await loadMessages(instanceId, managerSessionId, { force: true, skipChildren: true })
      }
      // Runners that are no longer working are idle in the list.
      for (const runnerId of known) {
        const runner = await serverApi.fetchLocalEngineHistory(runnerId).catch(() => null)
        if (runner && !runner.running) {
          setSessionStatus(instanceId, runnerId, "idle")
          known.delete(runnerId)
        }
      }
      if (state.watching || state.running) scheduleNext()
    } catch {
      // The server is unreachable for a moment: try again.
      scheduleNext()
    }
  }
  // loadMessages may have started a watcher of its own meanwhile; one is enough.
  const scheduleNext = () => {
    if (!workflowWatchers.has(key)) workflowWatchers.set(key, setTimeout(poll, WORKFLOW_WATCH_MS))
  }
  scheduleNext()
}

// ---------------------------------------------------------------- Claude Code (Rust) catalog
// With the engine on, the agent picker, model picker and slash commands come
// from the Rust agent itself (`--catalog`), the way OpenCode fills them.

const rustCatalogs = new Map<string, RustCatalog>()
/** One catalog request per workspace at a time; a failure is reused for a while. */
const rustCatalogInFlight = new Map<string, Promise<RustCatalog | undefined>>()
const rustCatalogFailures = new Map<string, { at: number; error: unknown }>()
const RUST_CATALOG_RETRY_MS = 30_000

function localEngineEnabled(): boolean {
  return preferences().useRustPlaygroundEngine
}

/** The last catalog loaded for this workspace, if any. */
function getRustCatalog(instanceId: string): RustCatalog | undefined {
  return rustCatalogs.get(instanceId)
}

/** Raw Rust catalog models (with `detailsFrom`) for the engine-boundary helper. */
function getRustCatalogModels(instanceId: string): RustCatalogModel[] {
  return rustCatalogs.get(instanceId)?.models ?? []
}

/** Fills agents, models and slash commands from Claude Code (Rust). */
async function loadRustCatalog(instanceId: string, options?: { fresh?: boolean }): Promise<RustCatalog | undefined> {
  const inFlight = rustCatalogInFlight.get(instanceId)
  if (inFlight && !options?.fresh) return inFlight
  const failure = rustCatalogFailures.get(instanceId)
  if (failure && !options?.fresh && Date.now() - failure.at < RUST_CATALOG_RETRY_MS) throw failure.error
  const promise = fetchRustCatalogFor(instanceId, options).finally(() => rustCatalogInFlight.delete(instanceId))
  rustCatalogInFlight.set(instanceId, promise)
  return promise
}

async function fetchRustCatalogFor(instanceId: string, options?: { fresh?: boolean }): Promise<RustCatalog | undefined> {
  const instance = instances().get(instanceId)
  if (!instance?.folder) return undefined
  try {
    const catalog = await serverApi.fetchLocalEngineCatalog(instance.folder, options)
    rustCatalogs.set(instanceId, catalog)
    setAgents((prev) => {
      const next = new Map(prev)
      next.set(instanceId, catalogAgents(catalog))
      return next
    })
    setProviders((prev) => {
      const next = new Map(prev)
      next.set(instanceId, [catalogProvider(catalog)] as any)
      return next
    })
    // Context sizes just arrived: sessions computed before this showed "Avail --".
    updateSessionInfoForInstance(instanceId)
    setCommands(instanceId, catalogCommands(catalog) as any)
    rustCatalogFailures.delete(instanceId)
    return catalog
  } catch (error) {
    rustCatalogFailures.set(instanceId, { at: Date.now(), error })
    log.warn("Failed to load the Claude Code (Rust) catalog", { instanceId, error })
    // Still mark agents as fetched so pickers show "none" rather than spinning.
    setAgents((prev) => (prev.has(instanceId) ? prev : new Map(prev).set(instanceId, [])))
    throw error
  }
}

/** Sessions plus catalog, for a workspace whose OpenCode isn't running. */
async function hydrateLocalEngine(instanceId: string): Promise<void> {
  const results = await Promise.allSettled([
    ensureWorktreesLoaded(instanceId),
    ensureWorktreeMapLoaded(instanceId),
    fetchLocalSessions(instanceId),
    localEngineEnabled() ? loadRustCatalog(instanceId) : Promise.resolve(undefined),
  ])
  for (const result of results) {
    if (result.status === "rejected") log.warn("Local engine hydrate step failed", { instanceId, error: result.reason })
  }
}

/** Default model for a new local session: the agent's own, else the endpoint's default. */
function defaultRustModel(instanceId: string, agent?: string): { providerId: string; modelId: string } {
  const catalog = rustCatalogs.get(instanceId)
  const agentModel = agent ? catalog?.agents.find((a) => a.name === agent)?.model : undefined
  const modelId = agentModel || catalog?.model || ""
  return modelId ? { providerId: RUST_PROVIDER_ID, modelId } : { providerId: "", modelId: "" }
}

/** Loads this workspace's local-engine sessions into the session list. */
async function fetchLocalSessions(instanceId: string): Promise<void> {
  const instance = instances().get(instanceId)
  if (!instance?.folder) return
  const { sessions: records } = await serverApi.listLocalSessions(instance.folder, { tasks: true })
  if (records.length > 0) upsertLocalSessions(instanceId, records)
}

async function createLocalSessionForInstance(instanceId: string, agent?: string): Promise<Session> {
  const instance = instances().get(instanceId)
  if (!instance?.folder) {
    throw new Error("Instance not ready")
  }
  if (!rustCatalogs.has(instanceId)) await loadRustCatalog(instanceId).catch(() => undefined)
  const chosenAgent = agent || preferences().rustPlaygroundDefaultAgent || RUST_DEFAULT_AGENT
  const model = defaultRustModel(instanceId, chosenAgent)
  const record = await serverApi.createLocalSession({
    folder: instance.folder,
    agent: chosenAgent,
    ...(model.modelId ? { model } : {}),
  })
  upsertLocalSessions(instanceId, [record])
  return sessions().get(instanceId)?.get(record.id) ?? localRecordToSession(instanceId, record)
}

async function fetchSessions(instanceId: string, options?: { reset?: boolean }): Promise<void> {
  const instance = instances().get(instanceId)
  if (instance && !instance.client) {
    // OpenCode isn't running: local-engine sessions still load.
    await fetchLocalSessions(instanceId)
    return
  }
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  const rootClient = getRootClient(instanceId)

  setLoading((prev) => {
    const next = { ...prev }
    next.fetchingSessions.set(instanceId, true)
    return next
  })

  try {
    const sessionListOptions = instance.folder ? { directory: instance.folder } : {}

    log.info("session.list", { instanceId, limit: PROJECT_SESSION_LIST_LIMIT, directory: sessionListOptions.directory, scope: "project" })
    const response = await fetchV2Sessions(instanceId, sessionListOptions)

    let statusById: Record<string, any> = {}
    try {
        const statusResponse = await rootClient.session.status()
      if (statusResponse.data && typeof statusResponse.data === "object") {
        statusById = statusResponse.data as Record<string, any>
      }
    } catch (error) {
      log.error("Failed to fetch session status:", error)
    }

    const existingSessions = sessions().get(instanceId)
    const sessionMap = new Map<string, Session>()

    for (const apiSession of getV2SessionItems(response)) {
      const existingSession = existingSessions?.get(apiSession.id)
      const existingStatus = existingSession?.status

      let status: SessionStatus
      let retry = existingSession?.retry ?? null
      if (existingStatus === "compacting") {
        status = "compacting"
        retry = null
      } else {
        const rawStatus = (apiSession as any)?.status ?? statusById[apiSession.id]
        const hasType = rawStatus && typeof rawStatus === "object" && typeof rawStatus.type === "string"
        status = hasType ? mapSdkSessionStatus(rawStatus) : existingStatus ?? "idle"
        retry = hasType ? mapSdkSessionRetry(rawStatus) : retry
      }

      const session = toClientSessionV2(instanceId, apiSession, existingSession)
      sessionMap.set(apiSession.id, {
        ...session,
        agent: session.agent,
        model: session.model,
        status,
        retry,
        idleSince: getIdleSinceForStatusTransition(existingStatus, status, existingSession?.idleSince),
      })
    }

    setSessions((prev) => {
      const next = new Map(prev)
      const instanceSessions = new Map(next.get(instanceId) ?? new Map())
      for (const session of sessionMap.values()) {
        instanceSessions.set(session.id, session)
      }
      next.set(instanceId, instanceSessions)
      return next
    })

    const rootIds: string[] = []
    const missingRootSessionIds: string[] = []
    for (const apiSession of getV2SessionItems(response)) {
      const root = getSessionRoot(instanceId, apiSession.id)
      if (root) {
        if (!rootIds.includes(root.id)) rootIds.push(root.id)
      } else if (apiSession.parentID) {
        missingRootSessionIds.push(apiSession.id)
      }
    }

    if (missingRootSessionIds.length > 0) {
      log.warn("Some V2 session list items could not be attached to a loaded root", {
        instanceId,
        sessionIds: missingRootSessionIds,
      })
    }

    setSessionPage(instanceId, rootIds, false, options?.reset ?? true)

    await fetchLocalSessions(instanceId).catch((error) => log.warn("Failed to load local engine sessions", { instanceId, error }))

    syncInstanceSessionIndicator(instanceId)

    setMessagesLoaded((prev) => {
      const next = new Map(prev)
      const loadedSet = next.get(instanceId)
      if (loadedSet) {
        const filtered = new Set<string>()
        for (const id of loadedSet) {
          if (sessions().get(instanceId)?.has(id)) {
            filtered.add(id)
          }
        }
        next.set(instanceId, filtered)
      }
      return next
    })


    pruneDraftPrompts(instanceId, new Set(sessions().get(instanceId)?.keys() ?? []))
    void (async () => {
      await hydrateMissingSessionMetadata(instanceId, rootIds)
      await migrateLegacyWorktreeMapToSessionMetadata(instanceId)
      await pruneStaleLegacyWorktreeMapEntries(instanceId)
    })().catch((error) => {
      log.warn("Failed to finish legacy worktree map migration", { instanceId, error })
    })
  } catch (error) {
    log.error("Failed to fetch sessions:", error)
    throw error
  } finally {
    setLoading((prev) => {
      const next = { ...prev }
      next.fetchingSessions.set(instanceId, false)
      return next
    })
  }
}

async function loadMoreSessions(instanceId: string): Promise<void> {
  return
}

async function searchSessions(instanceId: string, query: string): Promise<void> {
  const trimmedQuery = query.trim()
  if (!trimmedQuery) return

  const instance = instances().get(instanceId)
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  const requestId = beginSessionSearch(instanceId, trimmedQuery)

  try {
    log.info("v2.session.search", { instanceId, query: trimmedQuery, directory: instance.folder })
    const response = await fetchV2Sessions(instanceId, {
      search: trimmedQuery,
      directory: instance.folder,
    })
    if (!isLatestSessionSearch(instanceId, trimmedQuery, requestId)) return

    const searchResults = getV2SessionItems(response)

    if (searchResults.length === 0) {
      setSessionSearchResults(instanceId, trimmedQuery, [], requestId)
      return
    }

    setSessions((prev) => {
      const next = new Map(prev)
      const instanceSessions = new Map(next.get(instanceId) ?? new Map())

      for (const apiSession of searchResults) {
        const existingSession = instanceSessions.get(apiSession.id)
        instanceSessions.set(apiSession.id, toClientSessionV2(instanceId, apiSession, existingSession))
      }

      next.set(instanceId, instanceSessions)
      return next
    })

    await ensureV2ParentChainsLoaded(instanceId, searchResults, instance.folder)

    if (!isLatestSessionSearch(instanceId, trimmedQuery, requestId)) return

    const hydratedSessions = sessions().get(instanceId)
    const hasUnrenderableChildResult = searchResults.some((session) => {
      const parentId = session.parentID
      return Boolean(parentId && !hydratedSessions?.has(parentId))
    })

    if (hasUnrenderableChildResult) {
      clearSessionSearch(instanceId)
      return
    }

    syncInstanceSessionIndicator(instanceId)
    setSessionSearchResults(instanceId, trimmedQuery, searchResults.map((session) => session.id), requestId)
  } catch (error) {
    log.error("Failed to search sessions:", error)
    if (isLatestSessionSearch(instanceId, trimmedQuery, requestId)) {
      clearSessionSearch(instanceId)
    }
    throw error
  }
}

function toClientSessionV2(instanceId: string, apiSession: SDKSession, existingSession?: Session): Session {
  return {
    id: apiSession.id,
    instanceId,
    title: apiSession.title || existingSession?.title || "Untitled",
    parentId: apiSession.parentID || null,
    agent: apiSession.agent ?? existingSession?.agent ?? "",
    model: apiSession.model
      ? {
          providerId: apiSession.model.providerID,
          modelId: apiSession.model.id,
        }
      : existingSession?.model ?? { providerId: "", modelId: "" },
    status: existingSession?.status ?? "idle",
    retry: existingSession?.retry ?? null,
    idleSince: existingSession?.idleSince ?? null,
    version: existingSession?.version || "0",
    time: {
      ...apiSession.time,
    },
    metadata: existingSession?.metadata,
    revert: existingSession?.revert,
    pendingPermission: existingSession?.pendingPermission,
    pendingQuestion: existingSession?.pendingQuestion,
  }
}

async function createSession(instanceId: string, agent?: string): Promise<Session> {
  if (preferences().useRustPlaygroundEngine) {
    return createLocalSessionForInstance(instanceId, agent)
  }
  const instance = instances().get(instanceId)
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  // New parent sessions inherit the currently active session's worktree.
  // If no session is active (fresh instance), fall back to root.
  const activeId = activeSessionId().get(instanceId)
  const worktreeSlug = activeId && activeId !== "info" ? getWorktreeSlugForSession(instanceId, activeId) : "root"
  const client = getRootClient(instanceId)

  const instanceAgents = agents().get(instanceId) || []
  const primaryAgents = instanceAgents.filter(isSelectablePrimaryAgent)
  const selectedAgent = agent || (primaryAgents.length > 0 ? primaryAgents[0].name : "")

  const defaultModel = await getDefaultModel(instanceId, selectedAgent)

  if (selectedAgent && isModelValid(instanceId, defaultModel)) {
    await setAgentModelPreference(instanceId, selectedAgent, defaultModel)
  }

  setLoading((prev) => {
    const next = { ...prev }
    next.creatingSession.set(instanceId, true)
    return next
  })

  try {
    // OpenCode POST /session model shape is { providerID, id } (NOT modelID — that is prompt_async only).
    const createBody: {
      title: string
      agent?: string
      model?: { providerID: string; id: string }
    } = { title: "New Session" }
    if (selectedAgent) {
      createBody.agent = selectedAgent
    }
    if (isModelValid(instanceId, defaultModel)) {
      // Resolve through the engine-boundary helper so a stale rust model never
      // reaches the OpenCode session.create payload. Keep {providerID, id} shape.
      const resolved = openCodeModelForSession(defaultModel, providers().get(instanceId) || [], getRustCatalogModels(instanceId))
      if (resolved) {
        createBody.model = {
          providerID: resolved.providerId,
          id: resolved.modelId,
        }
      }
    }

    log.info(`[HTTP] POST /session.create for instance ${instanceId}`, {
      agent: createBody.agent,
      model: createBody.model,
    })
    const created = await requestData(client.session.create(createBody), "session.create")

    const session: Session = {
      id: created?.id ?? "",
      instanceId,
      title: created?.title ?? "New Session",
      parentId: null,
      agent: selectedAgent,
      model: defaultModel,
      status: "idle",
      idleSince: null,
      version: created?.version ?? "0",
      time: {
        ...created?.time ?? { created: Date.now(), updated: Date.now() },
      },
      metadata: (created as any).metadata,
      revert: created?.revert
        ? {
            messageID: created.revert.messageID,
            partID: created.revert.partID,
            snapshot: created.revert.snapshot,
            diff: created.revert.diff,
          }
        : undefined,
    }

    setSessions((prev) => {
      const next = new Map(prev)
      const instanceSessions = next.get(instanceId) || new Map()
      instanceSessions.set(session.id, session)
      next.set(instanceId, instanceSessions)
      return next
    })

    syncInstanceSessionIndicator(instanceId)
    prependSessionListId(instanceId, session.id)

    const instanceProviders = providers().get(instanceId) || []
    const initialProvider = instanceProviders.find((p) => p.id === session.model.providerId)
    const initialModel = initialProvider?.models.find((m) => m.id === session.model.modelId)
    const initialContextWindow = initialModel?.limit?.context ?? 0
    const initialInputLimit = initialModel?.limit?.input ?? 0
    const initialSubscriptionModel = initialModel?.cost?.input === 0 && initialModel?.cost?.output === 0
    const initialOutputLimit =
      initialModel?.limit?.output && initialModel.limit.output > 0
        ? initialModel.limit.output
        : DEFAULT_MODEL_OUTPUT_LIMIT
    const initialContextAvailable = initialInputLimit > 0 ? initialInputLimit : initialContextWindow > 0 ? initialContextWindow : null

    setSessionInfoByInstance((prev) => {
      const next = new Map(prev)
      const instanceInfo = new Map(prev.get(instanceId))
      instanceInfo.set(session.id, {
        cost: 0,
        contextWindow: initialContextWindow,
        isSubscriptionModel: Boolean(initialSubscriptionModel),
        inputTokens: 0,
        outputTokens: 0,
        reasoningTokens: 0,
        actualUsageTokens: 0,
        modelOutputLimit: initialOutputLimit,
        contextAvailableTokens: initialContextAvailable,
      })
      next.set(instanceId, instanceInfo)
      return next
    })

    if (preferences().autoCleanupBlankSessions) {
      await cleanupBlankSessions(instanceId, session.id)
    }

    // Persist mapping for this *parent* session (best-effort).
    await setWorktreeSlugForParentSession(instanceId, session.id, worktreeSlug, { currentSlug: worktreeSlug }).catch((error) => {
      log.warn("Failed to persist session worktree mapping", { instanceId, sessionId: session.id, worktreeSlug, error })
    })

    return session
  } catch (error) {
    log.error("Failed to create session:", error)
    throw error
  } finally {
    setLoading((prev) => {
      const next = { ...prev }
      next.creatingSession.set(instanceId, false)
      return next
    })
  }
}

async function forkSession(
  instanceId: string,
  sourceSessionId: string,
  options?: { messageId?: string },
): Promise<Session> {
  const instance = instances().get(instanceId)
  // Local sessions fork in CodeNomad; so does any session when OpenCode isn't running.
  if (isLocalSessionId(sourceSessionId) || (instance && !instance.client)) {
    const record = await serverApi.forkLocalSession(sourceSessionId, {
      messageId: options?.messageId,
      folder: instance?.folder,
    })
    upsertLocalSessions(instanceId, [record])
    return sessions().get(instanceId)?.get(record.id) ?? localRecordToSession(instanceId, record)
  }
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  const client = getRootClient(instanceId)

  const request: { sessionID: string; messageID?: string } = {
    sessionID: sourceSessionId,
    ...(await getSessionWorkspacePayload(instanceId, sourceSessionId)),
    messageID: options?.messageId,
  }

  log.info(`[HTTP] POST /session.fork for instance ${instanceId}`, request)
  const info = await requestData<SessionForkResponse>(
    client.session.fork(request),
    "session.fork",
  )
  // Turns sent through Claude Code (Rust) live in CodeNomad; bring them along.
  await serverApi.copyLocalHistory(sourceSessionId, info.id, options?.messageId).catch(() => undefined)
  const forkedSession = {
    id: info.id,
    instanceId,
    title: info.title || "Forked Session",
    parentId: info.parentID || null,
    agent: info.agent || "",
    model: {
      providerId: info.model?.providerID || "",
      modelId: info.model?.modelID || "",
    },
    status: "idle",
    idleSince: null,
    version: "0",
    metadata: info.metadata,
    time: info.time ? { ...info.time } : { created: Date.now(), updated: Date.now() },
    revert: info.revert
      ? {
          messageID: info.revert.messageID,
          partID: info.revert.partID,
          snapshot: info.revert.snapshot,
          diff: info.revert.diff,
        }
      : undefined,
  } as unknown as Session

  setSessions((prev) => {
    const next = new Map(prev)
    const instanceSessions = next.get(instanceId) || new Map()
    instanceSessions.set(forkedSession.id, forkedSession)
    next.set(instanceId, instanceSessions)
    return next
  })

  syncInstanceSessionIndicator(instanceId)

  const instanceProviders = providers().get(instanceId) || []
  const forkProvider = instanceProviders.find((p) => p.id === forkedSession.model.providerId)
  const forkModel = forkProvider?.models.find((m) => m.id === forkedSession.model.modelId)
  const forkContextWindow = forkModel?.limit?.context ?? 0
  const forkInputLimit = forkModel?.limit?.input ?? 0
  const forkSubscriptionModel = forkModel?.cost?.input === 0 && forkModel?.cost?.output === 0
  const forkOutputLimit =
    forkModel?.limit?.output && forkModel.limit.output > 0 ? forkModel.limit.output : DEFAULT_MODEL_OUTPUT_LIMIT
  const forkContextAvailable = forkInputLimit > 0 ? forkInputLimit : forkContextWindow > 0 ? forkContextWindow : null

  setSessionInfoByInstance((prev) => {
    const next = new Map(prev)
    const instanceInfo = new Map(prev.get(instanceId))
    instanceInfo.set(forkedSession.id, {
      cost: 0,
      contextWindow: forkContextWindow,
      isSubscriptionModel: Boolean(forkSubscriptionModel),
      inputTokens: 0,
      outputTokens: 0,
      reasoningTokens: 0,
      actualUsageTokens: 0,
      modelOutputLimit: forkOutputLimit,
      contextAvailableTokens: forkContextAvailable,
    })
    next.set(instanceId, instanceInfo)
    return next
  })

  return forkedSession
}

async function deleteSession(instanceId: string, sessionId: string): Promise<void> {
  const instance = instances().get(instanceId)
  const isLocal = isLocalSessionId(sessionId)
  if (!instance || (!instance.client && !isLocal)) {
    throw new Error("Instance not ready")
  }

  const deletingSession = sessions().get(instanceId)?.get(sessionId)

  setLoading((prev) => {
    const next = { ...prev }
    const deleting = next.deletingSession.get(instanceId) || new Set()
    deleting.add(sessionId)
    next.deletingSession.set(instanceId, deleting)
    return next
  })

  try {
    if (isLocal) {
      await serverApi.deleteLocalSession(sessionId)
    } else {
      const client = getRootClient(instanceId)
      log.info(`[HTTP] DELETE /session.delete for instance ${instanceId}`, { sessionId })
      await requestData(client.session.delete({ sessionID: sessionId, ...(await getSessionWorkspacePayload(instanceId, sessionId)) }), "session.delete")
    }

    setSessions((prev) => {
      const next = new Map(prev)
      const instanceSessions = next.get(instanceId)
      if (instanceSessions) {
        instanceSessions.delete(sessionId)
        if (instanceSessions.size === 0) {
          next.delete(instanceId)
        }
      }
      return next
    })

    syncInstanceSessionIndicator(instanceId)
    removeSessionListId(instanceId, sessionId)

    clearSessionDraftPrompt(instanceId, sessionId)

    // Drop normalized message state and caches for this session
    messageStoreBus.getOrCreate(instanceId).clearSession(sessionId)
    clearCacheForSession(instanceId, sessionId)

    setSessionInfoByInstance((prev) => {
      const next = new Map(prev)
      const instanceInfo = next.get(instanceId)
      if (instanceInfo) {
        const updatedInstanceInfo = new Map(instanceInfo)
        updatedInstanceInfo.delete(sessionId)
        if (updatedInstanceInfo.size === 0) {
          next.delete(instanceId)
        } else {
          next.set(instanceId, updatedInstanceInfo)
        }
      }
      return next
    })

    if (activeSessionId().get(instanceId) === sessionId) {
      setActiveSessionId((prev) => {
        const next = new Map(prev)
        next.delete(instanceId)
        return next
      })
    }

    // Clean up mapping for deleted parent sessions.
    if (deletingSession?.parentId === null) {
      await removeLegacyParentSessionMapping(instanceId, sessionId).catch(() => undefined)
    }
  } catch (error) {
    log.error("Failed to delete session:", error)
    throw error
  } finally {
    setLoading((prev) => {
      const next = { ...prev }
      const deleting = next.deletingSession.get(instanceId)
      if (deleting) {
        deleting.delete(sessionId)
      }
      return next
    })
  }
}

async function fetchAgents(instanceId: string): Promise<void> {
  if (localEngineEnabled()) {
    await loadRustCatalog(instanceId)
    return
  }
  const instance = instances().get(instanceId)
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  if (!beginInstanceResourceFetch(instanceId, "agents")) {
    return
  }

  const rootClient = getRootClient(instanceId)

  try {
    log.info(`[HTTP] GET /app.agents for instance ${instanceId}`)
    const response = await rootClient.app.agents()
    const agentList = (response.data ?? []).map((agent) => ({
      name: agent.name,
      description: agent.description || "",
      mode: agent.mode,
      hidden: agent.hidden,
      model: agent.model?.modelID
        ? {
            providerId: agent.model.providerID || "",
            modelId: agent.model.modelID,
          }
        : undefined,
    }))

    setAgents((prev) => {
      const next = new Map(prev)
      next.set(instanceId, agentList)
      return next
    })
    completeInstanceResourceFetch(instanceId, "agents")
  } catch (error) {
    log.error("Failed to fetch agents:", error)
    // Mark as fetched so AgentSelector does not treat "error" as "never tried".
    setAgents((prev) => {
      if (prev.has(instanceId)) return prev
      const next = new Map(prev)
      next.set(instanceId, [])
      return next
    })
    completeInstanceResourceFetch(instanceId, "agents", error)
  }
}

async function fetchProviders(instanceId: string): Promise<void> {
  if (localEngineEnabled()) {
    // fetchAgents loads the same catalog. A second call (e.g. after a model
    // sync) reloads it so new context / capability data reaches the picker;
    // the server keeps the agent's own catalog cached, so this is cheap.
    await loadRustCatalog(instanceId)
    return
  }
  const instance = instances().get(instanceId)
  if (!instance || !instance.client) {
    throw new Error("Instance not ready")
  }

  if (!beginInstanceResourceFetch(instanceId, "providers")) {
    return
  }

  try {
    // SCR-2026-12-05-001 (T5): fetch providers through the CodeNomad redacting
    // wrapper (`GET /api/local-engine/providers`) instead of the raw engine SDK
    // route, so the live `opencode` API key never reaches the browser for
    // non-owner callers. Owners receive raw values; the wrapper preserves key
    // presence (`hasKey`) so the UI can still show "configured".
    log.info(`[HTTP] GET /api/local-engine/providers for instance ${instanceId}`)
    const response = await serverApi.fetchEngineProviders(instanceId)
    if (!response.providers) return

    // Fetch cached model sync results (capabilities, status) in parallel
    let syncModelMap: Record<string, {
      capabilities: Record<string, boolean>
      status: string
      errorDetails?: string
      lastTested: number
      verifiedAt?: number
      availability?: ModelAvailability
    }> = {}
    // "providerId/modelId" keys the user removed in the Model Sync dialog.
    let removedModelKeys = new Set<string>()
    // SCR-2026-12-08-002: the soft-disabled set — same gate, reversible.
    let deactivatedModelKeys = new Set<string>()
    try {
      const syncResp = await fetch("/api/model-sync/cached")
      if (syncResp.ok) {
        const syncData = await syncResp.json()
        syncModelMap = syncData.modelMap ?? {}
        removedModelKeys = new Set<string>(Array.isArray(syncData.removed) ? syncData.removed : [])
        deactivatedModelKeys = new Set<string>(Array.isArray(syncData.deactivatedKeys) ? syncData.deactivatedKeys : [])
      }
    } catch {
      // Non-fatal — sync data is optional enhancement
    }

    const providerList = response.providers.map((provider) => ({
      id: provider.id,
      name: provider.name,
      defaultModelId: response.default?.[provider.id],
      models: Object.entries(provider.models)
        .filter(([id]) => !removedModelKeys.has(`${provider.id}/${id}`) && !deactivatedModelKeys.has(`${provider.id}/${id}`))
        .map(([id, model]) => {
        const syncKey = `${provider.id}/${id}`
        const syncEntry = syncModelMap[syncKey]
        return {
          id,
          name: model.name,
          providerId: provider.id,
          limit: model.limit,
          cost: model.cost,
          variantKeys: Object.keys(model.variants ?? {}),
          // SCR-2026-12-05-001: engine `/config/providers` `model.capabilities`
          // is the PRIMARY capability source; the model-sync cache is ADDITIVE
          // (refines flags the engine left unset, never downgrades engine true).
          // A missing cache entry MUST NOT erase engine capabilities (I-1).
          capabilities: mergeCapabilities(
            engineCapabilitiesFromSdk(model.capabilities),
            cacheCapabilitiesFromRecord(syncEntry?.capabilities),
          ),
          status: syncEntry?.status as any,
          lastTested: syncEntry?.lastTested,
          verifiedAt: syncEntry?.verifiedAt,
          errorDetails: syncEntry?.errorDetails,
          // T6: carry the cache's availability record unchanged into Model.
          availability: availabilityFromCachedModel(syncEntry),
        }
      }),
    }))

    const localProvider = await fetchLocalLlmProvider()
    const mergedProviders = mergeLocalLlmProviders(providerList, localProvider)

    setProviders((prev) => {
      const next = new Map(prev)
      next.set(instanceId, mergedProviders)
      return next
    })
    updateSessionInfoForInstance(instanceId)
    completeInstanceResourceFetch(instanceId, "providers")
  } catch (error) {
    log.error("Failed to fetch providers:", error)
    completeInstanceResourceFetch(instanceId, "providers", error)
  }
}

async function loadMessages(
  instanceId: string,
  sessionId: string,
  options?: { force?: boolean; skipChildren?: boolean },
): Promise<void> {
  const force = options?.force ?? false
  const skipChildren = options?.skipChildren ?? false

  if (force) {
    setMessagesLoaded((prev) => {
      const next = new Map(prev)
      const loadedSet = next.get(instanceId)
      if (loadedSet) {
        loadedSet.delete(sessionId)
      }
      return next
    })
  }

  const alreadyLoaded = messagesLoaded().get(instanceId)?.has(sessionId)
  if (alreadyLoaded && !force) {
    return
  }

  const previousError = getSessionMessagesLoadError(instanceId, sessionId)
  if (previousError && !force) {
    return
  }

  const isLoading = loading().loadingMessages.get(instanceId)?.has(sessionId)
  if (isLoading) {
    return
  }

  const instance = instances().get(instanceId)
  const isLocal = isLocalSessionId(sessionId)
  if (!instance || (!instance.client && !isLocal)) {
    throw new Error("Instance not ready")
  }

  const instanceSessions = sessions().get(instanceId)
  const session = instanceSessions?.get(sessionId)
  if (!session) {
    throw new Error("Session not found")
  }

  setLoading((prev) => {
    const next = { ...prev }
    const loadingSet = next.loadingMessages.get(instanceId) || new Set()
    loadingSet.add(sessionId)
    next.loadingMessages.set(instanceId, loadingSet)
    return next
  })
  setSessionMessagesLoadError(instanceId, sessionId, null)

  try {
    let apiMessages: any[]
    let runningElsewhere = false
    let watchingWorkflows = false
    if (isLocal) {
      const { messages, running, watching } = await serverApi.fetchLocalEngineHistory(sessionId)
      apiMessages = historyToApiMessages(sessionId, messages)
      runningElsewhere = Boolean(running)
      watchingWorkflows = Boolean(watching)
    } else {
      const client = getRootClient(instanceId)
      log.info(`[HTTP] GET /session.${"messages"} for instance ${instanceId}`, { sessionId })
      apiMessages = await requestData<any[]>(
        client.session.messages({ sessionID: sessionId, ...(await getSessionWorkspacePayload(instanceId, sessionId)) }),
        "session.messages",
      )
      // Turns sent through the local engine are saved by CodeNomad, not OpenCode.
      const local = await serverApi.fetchLocalEngineHistory(sessionId).catch(() => null)
      runningElsewhere = Boolean(local?.running)
      watchingWorkflows = Boolean(local?.watching)
      if (Array.isArray(apiMessages) && local?.messages.length) {
        const known = new Set(apiMessages.map((m: any) => (m.info || m)?.id))
        const extra = historyToApiMessages(sessionId, local.messages).filter((m) => !known.has(m.info.id))
        apiMessages = [...apiMessages, ...extra].sort(
          (a: any, b: any) => ((a.info || a)?.time?.created ?? 0) - ((b.info || b)?.time?.created ?? 0),
        )
      }
    }

    if (!Array.isArray(apiMessages)) {
      return
    }

    // A local-engine run started before a reload is still going on the server:
    // show it as working and pick up the reply once it's saved.
    // (A task session being fed live by this tab's own run is not "elsewhere" and must not be reset to idle.)
    if (!localEngineRuns.has(localRunKey(instanceId, sessionId)) && !liveTaskSessions.has(sessionId) && !attachedLocalSessions.has(sessionId)) {
      if (runningElsewhere) {
        setSessionStatus(instanceId, sessionId, "working")
        const attacher = getLocalRunAttacher()
        if (attacher) {
          // Follow the run live (it is replayed from its start); the history is reloaded when it ends.
          attacher(instanceId, sessionId)
        } else {
          setTimeout(() => {
            void loadMessages(instanceId, sessionId, { force: true, skipChildren: true }).catch(() => undefined)
          }, 3000)
        }
      } else if (sessions().get(instanceId)?.get(sessionId)?.status === "working" && (isLocal || pendingLocalRefresh.has(sessionId))) {
        setSessionStatus(instanceId, sessionId, "idle")
      }
      if (runningElsewhere) pendingLocalRefresh.add(sessionId)
      else pendingLocalRefresh.delete(sessionId)
    }

    // A background workflow of this session is still working (the page was reloaded meanwhile): keep looking for its notification.
    if (watchingWorkflows) followLocalRuns(instanceId, sessionId)

    setSessionMessagesLoadError(instanceId, sessionId, null)

    // Treat empty sessions as loaded to avoid re-fetch loops.
    setMessagesLoaded((prev) => {
      const next = new Map(prev)
      const loadedSet = next.get(instanceId) || new Set()
      loadedSet.add(sessionId)
      next.set(instanceId, loadedSet)
      return next
    })

    if (apiMessages.length === 0) {
      return
    }

    const messagesInfo = new Map<string, any>()
    const messages: Message[] = apiMessages.map((apiMessage: any) => {
      const info = apiMessage.info || apiMessage
      const role = info.role || "assistant"
      const messageId = info.id || String(Date.now())

      messagesInfo.set(messageId, info)

      const parts: any[] = (apiMessage.parts || []).map((part: any) => normalizeMessagePart(part))

      const message: Message = {
        id: messageId,
        sessionId,
        type: role === "user" ? "user" : "assistant",
        parts,
        timestamp: info.time?.created || Date.now(),
        status: "complete" as const,
        version: 0,
      }

      return message
    })

    let agentName = ""
    let providerID = ""
    let modelID = ""

    for (let i = apiMessages.length - 1; i >= 0; i--) {
      const apiMessage = apiMessages[i]
      const info = apiMessage.info || apiMessage

      if (info.role === "assistant") {
        agentName = (info as any).mode || (info as any).agent || ""
        providerID = (info as any).providerID || ""
        modelID = (info as any).modelID || ""
        if (agentName && providerID && modelID) break
      }
    }

    if (!agentName && !providerID && !modelID) {
      const defaultModel = await getDefaultModel(instanceId, session.agent)
      agentName = session.agent
      providerID = defaultModel.providerId
      modelID = defaultModel.modelId
    }

    // Resolve the re-seeded model through the engine-boundary helper so a stale
    // claude-code-rust/* selection from history cannot re-seed after an engine
    // toggle. Fall back to the existing session model when the helper drops it.
    const historyModel = providerID && modelID ? { providerId: providerID, modelId: modelID } : undefined
    const resolvedHistoryModel = openCodeModelForSession(
      historyModel,
      providers().get(instanceId) || [],
      getRustCatalogModels(instanceId),
    )

    setSessions((prev) => {
      const next = new Map(prev)
      const nextInstanceSessions = next.get(instanceId)
      if (!nextInstanceSessions) {
        return next
      }

      const existingSession = nextInstanceSessions.get(sessionId)
      if (!existingSession) {
        return next
      }

      const updatedSession = {
        ...existingSession,
        agent: agentName || existingSession.agent,
        model: resolvedHistoryModel ?? existingSession.model,
      }

      nextInstanceSessions.set(sessionId, updatedSession)
      next.set(instanceId, nextInstanceSessions)
      return next
    })

    setMessagesLoaded((prev) => {
      const next = new Map(prev)
      const loadedSet = next.get(instanceId) || new Set()
      loadedSet.add(sessionId)
      next.set(instanceId, loadedSet)
      return next
    })

    const sessionForV2 = sessions().get(instanceId)?.get(sessionId) ?? {
      id: sessionId,
      title: session?.title,
      parentId: session?.parentId ?? null,
      revert: session?.revert,
    }
    seedSessionMessagesV2(instanceId, sessionForV2, messages, messagesInfo)

    // Permissions can be hydrated before messages/tool parts exist in the store.
    // After message hydration, try to attach any pending permissions to tool-call part ids.
    reconcilePendingPermissionsV2(instanceId, sessionId)
    reconcilePendingQuestionsV2(instanceId, sessionId)
  


  } catch (error) {
    log.error("Failed to load messages:", error)
    setSessionMessagesLoadError(instanceId, sessionId, getErrorMessage(error))
    throw error
  } finally {
    setLoading((prev) => {
      const next = { ...prev }
      const loadingSet = next.loadingMessages.get(instanceId)
      if (loadingSet) {
        loadingSet.delete(sessionId)
      }
      return next
    })
  }

  updateSessionInfo(instanceId, sessionId)

  if (!skipChildren && session.parentId === null) {
    for (const child of getDescendantSessions(instanceId, sessionId)) {
      void loadMessages(instanceId, child.id, { skipChildren: true }).catch((error) =>
        log.error("Failed to load child session messages", {
          instanceId,
          sessionId: child.id,
          parentSessionId: sessionId,
          error,
        }),
      )
    }
  }
}

export {
  createSession,
  deleteSession,
  fetchAgents,
  fetchProviders,

  fetchSessions,
  fetchLocalSessions,
  getRustCatalog,
  getRustCatalogModels,
  hydrateLocalEngine,
  loadRustCatalog,
  loadMoreSessions,
  searchSessions,
  forkSession,
  loadMessages,
}
