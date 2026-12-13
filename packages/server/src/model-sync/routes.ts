import type { ModelAvailability } from "../../../ui/src/types/session"
import { createLogger } from "../logger"
import { syncAllProviders, syncProviderModels, clearSyncCache, getProviderConfigs, getCachedSyncResults, getCachedModelMap, persistSyncedModelsToConfig, applyModelTestResults, getRemovedModels, getRemovedModelKeys, removeSyncedModels, getDeactivatedModelKeys, getDeactivatedModels, deactivateSyncedModels, activateSyncedModels, getModelSyncPaths } from "./service"
import { testModel, testModelsBatch, type TestModelOptions, type ModelTestResult } from "./tester"
import type { ModelSyncResult } from "./service"
import { buildAvailableModelsMapping, writeAvailableModelsFile } from "./available-models"
import { keyRejections } from "./key-rejections"

const log = createLogger({ component: "model-sync-routes" })

export interface SyncModelsRequest {
  providers: Array<{
    id: string
    name: string
    models: Array<{
      id: string
      name: string
      limit?: { context?: number; input?: number; output?: number }
      cost?: { input?: number; output?: number }
      capabilities?: { tools: boolean; image: boolean; video: boolean; reasoning: boolean; audio: boolean; cloud: boolean }
      status?: "available" | "insufficient_funds" | "error" | "testing" | "unknown"
      lastTested?: number
      errorDetails?: string
    }>
  }>
}

export interface SyncModelsResponse {
  results: ModelSyncResult[]
  syncedAt: number
}

export interface TestModelRequest {
  providerId: string
  modelId: string
  apiKey?: string
  baseUrl?: string
  timeoutMs?: number
}

export interface TestModelBatchRequest {
  tests: TestModelRequest[]
  concurrency?: number
}

export interface TestModelResponse {
  result: ModelTestResult
}

export interface TestModelBatchResponse {
  results: ModelTestResult[]
}

export interface RemoveModelsRequest {
  models: Array<{ providerId: string; modelId: string }>
}

export interface RemoveModelsResponse {
  removed: number
  alreadyRemoved: number
  configRemoved: number
}

/** Soft-disable (SCR-2026-12-08-002): same body shape as remove, reversible. */
export interface DeactivateModelsRequest {
  models: Array<{ providerId: string; modelId: string }>
}

export interface DeactivateModelsResponse {
  deactivated: number
  alreadyDeactivated: number
}

export interface ActivateModelsResponse {
  activated: number
  alreadyActive: number
}

export interface ProviderConfigsResponse {
  providers: Array<{ id: string; name: string; enabled: boolean }>
}

// Sync all providers
export async function handleSyncModels(request: Request): Promise<Response> {
  try {
    const body = (await request.json()) as SyncModelsRequest
    const results = await syncAllProviders(body.providers)
    return Response.json({ results, syncedAt: Date.now() })
  } catch (error) {
    const err = error as Error | unknown
    const message = err instanceof Error ? err.message : "Sync failed"
    log.error("Sync models failed: " + message)
    return Response.json({ error: message }, { status: 500 })
  }
}

// Sync single provider
export async function handleSyncProvider(request: Request, providerId: string): Promise<Response> {
  try {
    const body = (await request.json()) as { models: SyncModelsRequest["providers"][0]["models"] }
    const result = await syncProviderModels(providerId, body.models)
    return Response.json(result)
  } catch (error) {
    const err = error as Error | unknown
    const message = err instanceof Error ? err.message : "Sync failed"
    log.error(`Sync provider ${providerId} failed: ${message}`)
    return Response.json({ error: message }, { status: 500 })
  }
}

// Test single model
export async function handleTestModel(request: Request): Promise<Response> {
  try {
    const body = (await request.json()) as TestModelRequest
    const result = await testModel(body)
    applyModelTestResults([result])
    return Response.json({ result })
  } catch (error) {
    const err = error as Error | unknown
    const message = err instanceof Error ? err.message : "Test failed"
    log.error("Test model failed: " + message)
    return Response.json({ error: message }, { status: 500 })
  }
}

/** Available-only mapping built from the current cache; also written to model-sync-available.json. */
export function currentAvailableModels(options: { write?: boolean } = {}) {
  const mapping = buildAvailableModelsMapping({
    results: getCachedSyncResults(),
    removed: getRemovedModels(),
    keyRejections: keyRejections.list(),
  })
  const file = options.write ? writeAvailableModelsFile(mapping) : null
  return { ...mapping, file }
}

// Test multiple models, one provider at a time
export async function handleTestModelsBatch(request: Request): Promise<Response> {
  try {
    const body = (await request.json()) as TestModelBatchRequest
    const options: TestModelOptions[] = body.tests.map((t) => ({
      providerId: t.providerId,
      modelId: t.modelId,
      apiKey: t.apiKey,
      baseUrl: t.baseUrl,
      timeoutMs: t.timeoutMs,
    }))
    const results = await testModelsBatch(options, body.concurrency)
    const { applied, removed, configRemoved } = applyModelTestResults(results)
    const unsupported = results.filter((r) => r.unsupported).length
    const skipped = results.filter((r) => r.skipped).length
    log.info(
      `Batch test: ${results.length} results, ${applied} written to sync cache, ` +
        `${removed} removed (404/410/unsupported: ${unsupported}), ${configRemoved} config entries purged, ${skipped} skipped (API key rejected)`,
    )
    return Response.json({ results, available: currentAvailableModels({ write: true }) })
  } catch (error) {
    const err = error as Error | unknown
    const message = err instanceof Error ? err.message : "Batch test failed"
    log.error("Batch test models failed: " + message)
    return Response.json({ error: message }, { status: 500 })
  }
}

// Remove models from the model list (persisted; survives re-sync and restart)
export async function handleRemoveModels(request: Request): Promise<Response> {
  try {
    const body = (await request.json()) as Partial<RemoveModelsRequest> | null
    const models = body?.models
    if (!Array.isArray(models) || models.length === 0) {
      return Response.json({ error: "models must be a non-empty array of { providerId, modelId }" }, { status: 400 })
    }
    if (models.some((m) => typeof m?.providerId !== "string" || typeof m?.modelId !== "string" || !m.providerId || !m.modelId)) {
      return Response.json({ error: "every model needs a providerId and a modelId" }, { status: 400 })
    }
    const result: RemoveModelsResponse = removeSyncedModels(models)
    log.info(
      `Remove models: ${result.removed} removed, ${result.alreadyRemoved} already removed, ` +
        `${result.configRemoved} deleted from opencode.json`,
    )
    return Response.json(result)
  } catch (error) {
    const message = error instanceof Error ? error.message : "Remove failed"
    log.error("Remove models failed: " + message)
    return Response.json({ error: message }, { status: 500 })
  }
}

/** Shared body validation for the activate/deactivate toggles (C-1 idempotent). */
function parseToggleModels(body: unknown): { providerId: string; modelId: string }[] | null {
  const models = (body as Partial<DeactivateModelsRequest> | null)?.models
  if (!Array.isArray(models) || models.length === 0) return null
  if (models.some((m) => typeof m?.providerId !== "string" || typeof m?.modelId !== "string" || !m.providerId || !m.modelId)) return null
  return models
}

// Soft-disable models (persisted; reversible — distinct from `remove`)
export async function handleDeactivateModels(request: Request): Promise<Response> {
  try {
    const body = (await request.json().catch(() => null)) as Partial<DeactivateModelsRequest> | null
    const models = parseToggleModels(body)
    if (!models) {
      return Response.json({ error: "models must be a non-empty array of { providerId, modelId }" }, { status: 400 })
    }
    const result: DeactivateModelsResponse = deactivateSyncedModels(models)
    log.info(`Deactivate models: ${result.deactivated} deactivated, ${result.alreadyDeactivated} already deactivated`)
    return Response.json(result)
  } catch (error) {
    const message = error instanceof Error ? error.message : "Deactivate failed"
    log.error("Deactivate models failed: " + message)
    return Response.json({ error: message }, { status: 500 })
  }
}

// Re-enable soft-disabled models (persisted; idempotent)
export async function handleActivateModels(request: Request): Promise<Response> {
  try {
    const body = (await request.json().catch(() => null)) as Partial<DeactivateModelsRequest> | null
    const models = parseToggleModels(body)
    if (!models) {
      return Response.json({ error: "models must be a non-empty array of { providerId, modelId }" }, { status: 400 })
    }
    const result: ActivateModelsResponse = activateSyncedModels(models)
    log.info(`Activate models: ${result.activated} activated, ${result.alreadyActive} already active`)
    return Response.json(result)
  } catch (error) {
    const message = error instanceof Error ? error.message : "Activate failed"
    log.error("Activate models failed: " + message)
    return Response.json({ error: message }, { status: 500 })
  }
}

// Get provider configs
export async function handleGetProviderConfigs(): Promise<Response> {
  const providers = getProviderConfigs()
  return Response.json({ providers })
}

// Clear sync cache
export async function handleClearCache(): Promise<Response> {
  clearSyncCache()
  return Response.json({ success: true })
}

// Get cached sync results (for merging into model selector)
export async function handleGetCachedSync(): Promise<Response> {
  const results = getCachedSyncResults()
  const modelMap = getCachedModelMap()
  // Return both the per-provider results and a flat model lookup map
  const flatMap: Record<string, {
    capabilities: Record<string, boolean>
    status: string
    errorDetails?: string
    lastTested: number
    verifiedAt?: number
    availability?: ModelAvailability
  }> = {}
  for (const [key, model] of modelMap.entries()) {
    flatMap[key] = {
      capabilities: model.capabilities as unknown as Record<string, boolean>,
      status: model.status,
      errorDetails: model.errorDetails,
      lastTested: model.lastTested,
      verifiedAt: model.verifiedAt,
      // T6: additive field — cache -> GET /api/model-sync/cached -> picker.
      availability: model.availability,
    }
  }
  // `removed` lets the model picker hide models the engine's own catalog still lists.
  // `deactivatedKeys` is its soft counterpart (SCR-2026-12-08-002): the picker hides
  // these too, until the user re-activates them in place.
  return Response.json({ results, modelMap: flatMap, removed: getRemovedModelKeys(), deactivatedKeys: getDeactivatedModelKeys() })
}

// Persist synced models to opencode.json config
export async function handlePersistToConfig(): Promise<Response> {
  try {
    const result = persistSyncedModelsToConfig()
    return Response.json({ success: true, ...result })
  } catch (error) {
    const message = error instanceof Error ? error.message : "Unknown error"
    return Response.json({ success: false, error: message }, { status: 500 })
  }
}

// Route handler for the model sync API
export async function handleModelSyncRoutes(request: Request, path: string): Promise<Response | null> {
  const method = request.method
  
  // POST /api/model-sync/sync - sync all providers
  if (method === "POST" && path === "/api/model-sync/sync") {
    return handleSyncModels(request)
  }
  
  // POST /api/model-sync/sync/:providerId - sync single provider
  if (method === "POST" && path.startsWith("/api/model-sync/sync/")) {
    const providerId = path.split("/api/model-sync/sync/")[1]
    return handleSyncProvider(request, providerId)
  }
  
  // GET /api/model-sync/cached - get cached sync results (no re-sync)
  if (method === "GET" && path === "/api/model-sync/cached") {
    return handleGetCachedSync()
  }

  // POST /api/model-sync/persist - write synced models to opencode.json
  if (method === "POST" && path === "/api/model-sync/persist") {
    return handlePersistToConfig()
  }
  
  // POST /api/model-sync/test - test single model
  if (method === "POST" && path === "/api/model-sync/test") {
    return handleTestModel(request)
  }
  
  // POST /api/model-sync/test/batch - test multiple models
  if (method === "POST" && path === "/api/model-sync/test/batch") {
    return handleTestModelsBatch(request)
  }
  
  // POST /api/model-sync/remove - remove models from the list (persisted)
  if (method === "POST" && path === "/api/model-sync/remove") {
    return handleRemoveModels(request)
  }

  // POST /api/model-sync/deactivate - soft-disable models (persisted, reversible)
  if (method === "POST" && path === "/api/model-sync/deactivate") {
    return handleDeactivateModels(request)
  }

  // POST /api/model-sync/activate - re-enable soft-disabled models (persisted)
  if (method === "POST" && path === "/api/model-sync/activate") {
    return handleActivateModels(request)
  }

  // GET /api/model-sync/deactivated - soft-disabled models, plus where state is stored
  if (method === "GET" && path === "/api/model-sync/deactivated") {
    return Response.json({ ...getModelSyncPaths(), deactivated: getDeactivatedModels() })
  }

  // GET /api/model-sync/available - only the models whose latest test succeeded, per provider
  if (method === "GET" && path === "/api/model-sync/available") {
    return Response.json(currentAvailableModels({ write: true }))
  }

  // GET /api/model-sync/removed - models removed after a 404/410, plus where state is stored
  if (method === "GET" && path === "/api/model-sync/removed") {
    return Response.json({ ...getModelSyncPaths(), removed: getRemovedModels() })
  }

  // GET /api/model-sync/providers - get provider configs
  if (method === "GET" && path === "/api/model-sync/providers") {
    return handleGetProviderConfigs()
  }
  
  // POST /api/model-sync/cache/clear - clear sync cache
  if (method === "POST" && path === "/api/model-sync/cache/clear") {
    return handleClearCache()
  }
  
  return null
}