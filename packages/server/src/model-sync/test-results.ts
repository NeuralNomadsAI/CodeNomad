import type { ModelAvailability, ModelStatus } from "../../../ui/src/types/session"
import { availabilityFromLegacy } from "../../../ui/src/lib/model-sync/availability"
import { isInconclusiveProbeFailure } from "../../../ui/src/lib/model-sync/inconclusive-probe"
import { normalizeAvailability, type AvailabilityHeaders } from "./availability"
import { removeModelsFromAllConfigs } from "./model-removal"
import { persistRemovedModels, persistSyncCache, removedModels, syncCache } from "./sync-store"

/** Input shape shared by the model-test results and the configured-model merge. */
interface AvailabilityCarrier {
  status?: ModelStatus
  errorDetails?: string
  availability?: ModelAvailability
  statusCode?: number
  headers?: AvailabilityHeaders
  testedAt?: number
}

/**
 * Derive the availability record for one probe result. An explicit record
 * wins; raw 429/402 headers run through the T2 normalizer; otherwise the legacy
 * status/details bridge (T1) keeps pre-existing rows gating without a
 * migration. The legacy status literal is never rewritten here (SCR §3.2).
 */
function availabilityForResult(result: AvailabilityCarrier, checkedAt: number): ModelAvailability {
  if (result.availability) return result.availability
  if (result.statusCode != null || result.headers) {
    const normalized = normalizeAvailability({
      statusCode: result.statusCode,
      headers: result.headers,
      checkedAt,
    })
    if (normalized.reason !== null || normalized.status === "available") return normalized
  }
  return availabilityFromLegacy(
    { status: result.status, errorDetails: result.errorDetails },
    checkedAt,
  )
}

/**
 * Write model test results into the sync cache so the Model Status table
 * (which polls /api/model-sync/cached) shows the tested status and time.
 * Updates entries even if the provider's cache TTL has expired.
 *
 * Models the provider answered 404/410 for are removed and remembered, unless
 * every tested model from that provider failed that way: that points at a
 * wrong base URL or endpoint, not dead models, so they are kept and flagged.
 * Sets `removed: true` on results whose model was removed.
 */
export function applyModelTestResults(
  results: Array<{
    providerId: string
    modelId: string
    status: ModelStatus
    errorDetails?: string
    testedAt: number
    gone?: boolean
    removed?: boolean
    /**
     * Provider rejects this model outright (not found/retired/batch-only/
     * BYOK/privacy-blocked): delete it from the sync cache and record it in
     * the removed list so re-syncs never re-add or re-test it.
     */
    unsupported?: boolean
    /** The model's reply acknowledged the test prompt (see SyncedModel.verifiedAt). */
    acknowledged?: boolean
    /** Explicit availability record, or raw 429/402 headers to normalize. */
    availability?: ModelAvailability
    statusCode?: number
    headers?: AvailabilityHeaders
  }>
): { applied: number; removed: number; configRemoved: number } {
  const testedPerProvider = new Map<string, number>()
  const gonePerProvider = new Map<string, number>()
  for (const r of results) {
    if (r.unsupported) continue // endpoint-problem guard counts only probeable models
    testedPerProvider.set(r.providerId, (testedPerProvider.get(r.providerId) ?? 0) + 1)
    if (r.gone) gonePerProvider.set(r.providerId, (gonePerProvider.get(r.providerId) ?? 0) + 1)
  }
  const endpointProblem = (providerId: string) =>
    (gonePerProvider.get(providerId) ?? 0) === (testedPerProvider.get(providerId) ?? 0)

  let applied = 0
  let removed = 0
  const removedTargets: Array<{ providerId: string; modelId: string }> = []
  const touched = new Set<string>()
  for (const result of results) {
    if (result.status === "testing") continue
    const entry = syncCache.get(result.providerId)
    if (!entry) continue
    const index = entry.data.models.findIndex((m) => m.id === result.modelId)

    // Unsupported models are deleted outright: removed from the cache AND the
    // removed list, so syncAllProviders' `removedModels.has(key) continue`
    // guard keeps them out of every future sync/test run.
    if (result.unsupported) {
      if (index >= 0) entry.data.models.splice(index, 1)
      if (!removedModels.has(`${result.providerId}/${result.modelId}`)) {
        removedModels.set(`${result.providerId}/${result.modelId}`, {
          reason: result.errorDetails || "Unsupported model",
          removedAt: result.testedAt,
        })
      }
      result.removed = true
      removed++
      removedTargets.push({ providerId: result.providerId, modelId: result.modelId })
      touched.add(result.providerId)
      continue
    }

    if (index < 0) continue
    touched.add(result.providerId)

    if (result.gone && !endpointProblem(result.providerId)) {
      entry.data.models.splice(index, 1)
      removedModels.set(`${result.providerId}/${result.modelId}`, {
        reason: result.errorDetails || "Not found",
        removedAt: result.testedAt,
      })
      result.removed = true
      removed++
      removedTargets.push({ providerId: result.providerId, modelId: result.modelId })
      continue
    }

    const model = entry.data.models[index]
    model.lastTested = result.testedAt

    // Inconclusive probes (timeout / rate limit / network / server) say nothing
    // about the model. Never clear a prior acknowledgment or demote an available
    // row: a cold-load warm-up or transient delay must not hide a working model.
    const inconclusive =
      result.status === "unknown" && isInconclusiveProbeFailure(result.errorDetails)
    if (inconclusive && model.status === "available" && model.verifiedAt) {
      model.errorDetails = undefined
      model.availability = availabilityForResult(
        { status: "available", testedAt: result.testedAt },
        result.testedAt,
      )
      applied++
      continue
    }

    model.status = result.status
    model.errorDetails = result.status === "available" ? undefined : result.errorDetails
    if (result.status === "available" && result.acknowledged) {
      model.verifiedAt = result.testedAt
    } else if (!inconclusive) {
      // Definite failure (wrong reply, billing, not found, …): clear verification.
      model.verifiedAt = undefined
    }
    // else: keep any prior verifiedAt through an inconclusive first/retest miss
    // T3: carry availability beside the unchanged legacy status. A 429 keeps
    // status "unknown" but now carries reason "rate_limited" (AV-AC-9).
    model.availability = availabilityForResult(result, result.testedAt)
    if (result.gone) {
      model.errorDetails = `${result.errorDetails} (every model from this provider failed this way; check its base URL)`
      result.errorDetails = model.errorDetails
    }
    applied++
  }
  if (touched.size > 0) persistSyncCache()
  if (removed > 0) persistRemovedModels()
  // Provider-side removal must also purge the model from every opencode.json
  // instance on the host, not just the sync cache + removed list — otherwise
  // OpenCode engines keep offering a model the provider no longer serves.
  const configRemoved = removedTargets.length > 0 ? removeModelsFromAllConfigs(removedTargets) : 0
  return { applied, removed, configRemoved }
}
