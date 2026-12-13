/**
 * Model-sync service facade. The implementation lives in focused modules;
 * this file keeps the public API (`./service`) stable and owns the sync flow.
 *
 *  - sync-types.ts / provider-configs.ts: shapes and the built-in provider list
 *  - sync-store.ts: the one in-memory cache + removed list (persisted to disk)
 *  - provider-fetch.ts: per-provider model list resolution
 *  - test-results.ts: applying model-test results to the cache
 *  - model-removal.ts: user-driven removal from the list and opencode.json
 *  - opencode-config.ts / availability-config.ts: opencode.json lookup and write-back
 */
import type { ModelAvailability, ModelCapabilities, ModelStatus } from "../../../ui/src/types/session"
import { availabilityFromLegacy, emptyAvailability, resolveAvailability } from "../../../ui/src/lib/model-sync/availability"
import { annotateFreeTier } from "./free-tier"
import { PROVIDER_CONFIGS } from "./provider-configs"
import { fetchProviderModels } from "./provider-fetch"
import { deactivatedModels, getCachedSync, persistDeactivatedModels, removedModels, setCachedSync, syncCache } from "./sync-store"
import type { ModelSyncResult, SyncedModel } from "./sync-types"

export type { ModelSyncResult, ProviderConfig, SyncedModel } from "./sync-types"
export {
  clearSyncCache,
  getCachedModelMap,
  getCachedSyncResults,
  getDeactivatedModelKeys,
  getDeactivatedModels,
  getModelSyncPaths,
  getRemovedModelKeys,
  getRemovedModels,
} from "./sync-store"
export { removeModelsFromAllConfigs, removeSyncedModels } from "./model-removal"
export { findAllOpencodeJsonPaths, findOpencodeJson } from "./opencode-config"
export {
  MODEL_AVAILABILITY_FILE,
  openCodeConfigParserGate,
  persistSyncedModelsToConfig,
  validateAvailabilityConfigFixture,
  type OpenCodeConfigParserGate,
} from "./availability-config"
export { applyModelTestResults } from "./test-results"
export { getProviderConfigs, resolveProviderApiKey } from "./provider-configs"

export async function syncProviderModels(
  providerId: string,
  configuredModels: Array<{
    id: string
    name: string
    limit?: { context?: number; input?: number; output?: number }
    cost?: { input?: number; output?: number }
    capabilities?: ModelCapabilities
    status?: ModelStatus
    lastTested?: number
    errorDetails?: string
    availability?: ModelAvailability
  }>
): Promise<ModelSyncResult> {
  const cached = getCachedSync(providerId)
  if (cached) return cached
  
  const config = PROVIDER_CONFIGS.find((c) => c.id === providerId)
  if (!config || !config.enabled) {
    return {
      providerId,
      providerName: config?.name || providerId,
      models: [],
      added: 0,
      removed: 0,
      updated: 0,
      errors: [`Provider ${providerId} not found or disabled`],
    }
  }
  
  const errors: string[] = []
  let added = 0
  let removed = 0
  let updated = 0
  
  try {
    const liveModels = await fetchProviderModels(config, errors)
    // A provider that yields nothing must say so; otherwise it silently vanishes from the UI.
    if (liveModels.length === 0 && errors.length === 0) {
      errors.push(`${config.name}: provider returned no models`)
    }
    
    // Create a map of configured models for comparison
    const configuredMap = new Map(configuredModels.map((m) => [`${providerId}/${m.id}`, m]))
    const liveMap = new Map(liveModels.map((m) => [`${providerId}/${m.id}`, m]))
    // Previous results (even if the TTL expired) so a re-sync keeps test status
    const previousMap = new Map(
      (syncCache.get(providerId)?.data.models ?? []).map((m) => [`${providerId}/${m.id}`, m])
    )
    
    // Merge: keep configured models, add new live models, mark removed
    const mergedModels: SyncedModel[] = []
    
    // Process live models
    for (const liveModel of liveModels) {
      const key = `${providerId}/${liveModel.id}`
      if (removedModels.has(key)) continue
      // Deactivated models are existing-but-ignored (SCR-2026-12-08-002):
      // keep exactly what the cache last held — no live merge, no counters —
      // so a re-sync never silently re-verifies a model the user quieted.
      // The row stays in the result so the table can badge it and offer
      // re-activation in place (D-1). The config loop below is untouched:
      // a deactivated model the provider drops still surfaces as an error.
      if (deactivatedModels.has(key)) {
        const previous = previousMap.get(key)
        if (previous) mergedModels.push(previous)
        continue
      }
      const configured = configuredMap.get(key)
      
      if (configured) {
        // Model exists in both - merge, preserving configured status/tested info
        mergedModels.push({
          ...liveModel,
          status: configured.status || "unknown",
          lastTested: configured.lastTested || 0,
          errorDetails: configured.errorDetails,
          // Only a server-side test verifies a model; client-supplied status never does.
          verifiedAt: previousMap.get(key)?.verifiedAt,
          source: "merged",
          // T3: never reset a blocked model to bare "unknown" on re-sync.
          availability: resolveAvailability(undefined, configured, Date.now()),
        })
        updated++
      } else {
        const previous = previousMap.get(key)
        if (previous) {
          // Known from an earlier sync - keep its last test result
          mergedModels.push({
            ...liveModel,
            status: previous.status || "unknown",
            lastTested: previous.lastTested || 0,
            errorDetails: previous.errorDetails,
            verifiedAt: previous.verifiedAt,
            // T3: previousMap is the other half of the re-sync preservation.
            availability: resolveAvailability(undefined, previous, Date.now()),
          })
          updated++
        } else {
          // New model from live
          mergedModels.push({
            ...liveModel,
            status: "unknown",
            lastTested: 0,
            source: "live",
            // No data is never unavailability (D-2 / AV-AC-8).
            availability: liveModel.availability ?? emptyAvailability(Date.now()),
          })
          added++
        }
      }
    }
    
    // Check for removed models (in config but not in live)
    for (const [key, configured] of configuredMap) {
      if (!liveMap.has(key) && !removedModels.has(key)) {
        // Model was removed from provider
        mergedModels.push({
          ...configured,
          providerId: providerId as string,
          limit: {
            context: configured.limit?.context ?? 0,
            input: configured.limit?.input ?? 0,
            output: configured.limit?.output ?? 0,
          },
          cost: {
            input: configured.cost?.input ?? 0,
            output: configured.cost?.output ?? 0,
          },
          status: "error" as ModelStatus,
          errorDetails: "Model no longer available from provider",
          availability: availabilityFromLegacy({ status: "error" }, Date.now()),
          source: "config",
          // NOTE (T8, SCR-2026-12-05-001): The `("unknown" as unknown as
          // ModelCapabilities)` cast is a pre-existing type escape retained
          // deliberately. `SyncedModel.capabilities` is non-optional, so simply
          // dropping the fallback would not typecheck without widening the
          // interface (ripple into `catalog-enrich.ts` Pick), and an empty
          // `{tools:false,...}` fallback would change runtime behavior
          // (`cap?.tools` would become `false` instead of `undefined`, altering
          // the `?? existing?.tool_call ?? false` fall-through in
          // `persistSyncedModelsToConfig`). The string "unknown" is not a valid
          // `ModelCapabilities`, but every downstream consumer reads it via
          // optional chaining (`cap?.tools` → undefined for a string) or casts
          // it to `Record<string, boolean>` (`routes.ts:148`) where the UI
          // `cacheCapabilitiesFromRecord` treats a non-object as "no known
          // flags" → undefined. So the runtime behavior is identical to
          // `undefined`, which is what the picker merge receives. This cast is
          // out of the picker capability path (it is on the server-side
          // removed-model branch, not the UI merge) and is tracked for a future
          // SCR that can widen `SyncedModel.capabilities` to optional safely.
          capabilities: configured.capabilities || ("unknown" as unknown as ModelCapabilities),
          lastTested: configured.lastTested ?? 0,
        })
        removed++
      }
    }
    
    const result: ModelSyncResult = {
      providerId,
      providerName: config.name,
      models: annotateFreeTier(mergedModels),
      added,
      removed,
      updated,
      errors,
    }
    
    setCachedSync(providerId, result)
    return result
  } catch (error) {
    errors.push(error instanceof Error ? error.message : String(error))
    return {
      providerId,
      providerName: config.name,
      models: annotateFreeTier(
        configuredModels.map(
          (m) =>
            ({
              ...m,
              providerId,
              status: "error" as ModelStatus,
              errorDetails: error instanceof Error ? error.message : String(error),
              availability: availabilityFromLegacy({ status: "error" }, Date.now()),
              lastTested: Date.now(),
              source: "config",
            }) as SyncedModel,
        ),
      ),
      added: 0,
      removed: 0,
      updated: 0,
      errors,
    }
  }
}

export async function syncAllProviders(
  configuredProviders: Array<{
    id: string
    name: string
    models: Array<{
      id: string
      name: string
      limit?: { context?: number; input?: number; output?: number }
      cost?: { input?: number; output?: number }
      capabilities?: ModelCapabilities
      status?: ModelStatus
      lastTested?: number
      errorDetails?: string
      availability?: ModelAvailability
    }>
  }>
): Promise<ModelSyncResult[]> {
  // If no providers passed, sync ALL built-in providers
  const providersToSync = configuredProviders.length > 0
    ? configuredProviders
    : PROVIDER_CONFIGS.map((c) => ({ id: c.id, name: c.name, models: [] }))

  const results = await Promise.all(
    providersToSync.map((provider) =>
      syncProviderModels(provider.id, provider.models).catch((error) => ({
        providerId: provider.id,
        providerName: provider.name,
        models: provider.models.map((m) => ({
          ...m,
          providerId: provider.id,
          limit: {
            context: m.limit?.context ?? 0,
            input: m.limit?.input ?? 0,
            output: m.limit?.output ?? 0,
          },
          cost: {
            input: m.cost?.input ?? 0,
            output: m.cost?.output ?? 0,
          },
          status: "error" as ModelStatus,
          errorDetails: error instanceof Error ? error.message : String(error),
          availability: availabilityFromLegacy({ status: "error" }, Date.now()),
          lastTested: Date.now(),
          source: "config" as const,
        })),
        added: 0,
        removed: 0,
        updated: 0,
        errors: [error instanceof Error ? error.message : String(error)],
      }))
    )
  )
  return results as ModelSyncResult[]
}

/**
 * Soft-disable a set of synced models (SCR-2026-12-08-002, D-1/D-3).
 *
 * Metadata-only: the models stay in the sync cache and in opencode.json —
 * only the persisted deactivated set (sync-store) gains their keys. The
 * `removed` set is never touched (MS-AC-12). Idempotent (C-1): models
 * already deactivated are reported, not re-counted or re-stamped.
 */
export function deactivateSyncedModels(
  models: Array<{ providerId: string; modelId: string }>,
): { deactivated: number; alreadyDeactivated: number } {
  let deactivated = 0
  let alreadyDeactivated = 0
  const seen = new Set<string>()
  for (const model of models) {
    const key = `${model.providerId}/${model.modelId}`
    if (seen.has(key)) continue
    seen.add(key)
    if (deactivatedModels.has(key)) {
      alreadyDeactivated++
      continue
    }
    deactivatedModels.set(key, { reason: "Deactivated by user", deactivatedAt: Date.now() })
    deactivated++
  }
  if (deactivated > 0) persistDeactivatedModels()
  return { deactivated, alreadyDeactivated }
}

/**
 * Re-enable previously soft-disabled models (SCR-2026-12-08-002, D-1).
 * Mirror of deactivateSyncedModels: metadata-only, idempotent (C-1),
 * never touches `removedModels` or any opencode.json config.
 */
export function activateSyncedModels(
  models: Array<{ providerId: string; modelId: string }>,
): { activated: number; alreadyActive: number } {
  let activated = 0
  let alreadyActive = 0
  const seen = new Set<string>()
  for (const model of models) {
    const key = `${model.providerId}/${model.modelId}`
    if (seen.has(key)) continue
    seen.add(key)
    if (!deactivatedModels.delete(key)) {
      alreadyActive++
      continue
    }
    activated++
  }
  if (activated > 0) persistDeactivatedModels()
  return { activated, alreadyActive }
}
