/**
 * Pure, locally testable Model Sync module (SCR-2026-11-23-001, TASK-2026-11-23-004).
 *
 * Dependency-free row mapping + search/filter/grouping logic for the CodeNomad
 * Model Sync panel. No Solid / DOM / fetch runtime dependencies — pure functions
 * and types only, so they can be unit-tested with `node:test`.
 */

import { errorTypeOf, statusFacetOf, type ErrorType } from "./error-type"
import { isFreeTierModel } from "./free-tier"

export type ModelSyncFilter ="all" | "capabilities" | "provider" | "model" | "id" | "category" | "status"

export interface ModelCapabilities {
  tools: boolean
  image: boolean
  video: boolean
  reasoning: boolean
  audio: boolean
  cloud: boolean
}

export interface SyncedModelRow {
  providerId: string
  providerName: string
  modelId: string
  modelName: string
  contextWindow: string
  capabilities: ModelCapabilities
  status: string
  type: string
  lastTested: number | null
  errorDetails?: string
  /** Cloud zero-price / free-allowance model (not local 0/0). */
  freeTier?: boolean
  /** Catalog cost when present (used to recover freeTier if sync omitted the flag). */
  cost?: { input?: number; output?: number } | null
  /** API the provider serves this model on (OpenCode: chat-completions | messages | responses | ...). */
  apiFormat?: string
}

export interface ProviderGroup {
  providerId: string
  providerName: string
  models: SyncedModelRow[]
}

export interface ModelFilterOptions {
  /** Free-text search across provider/model/model-id/context-window. Empty/blank → no filtering. */
  search?: string
  /** Active filter kind. Defaults to "all". */
  filter?: ModelSyncFilter
  /** Provider id to restrict rows to (provider selector). `null`/undefined → no restriction. */
  providerId?: string | null
  /**
   * Capability toggles (icon bar). A model must have ALL of these enabled
   * (AND logic, same as the model picker). Empty/undefined → no restriction.
   */
  capabilities?: readonly CapabilityKey[]
  /**
   * Status-filter query: matches the row's display status kind
   * (see statusKind) exactly or by substring, case-insensitively.
   * Empty/undefined → no restriction.
   */
  statusQuery?: string
  /**
   * Status facet (chips): a model's raw status must be one of these (OR within
   * the facet, AND with every other filter). Empty/undefined → no restriction.
   */
  statuses?: readonly string[]
  /**
   * Error-type facet (chips): a model's failure class (see errorTypeOf) must be
   * one of these. Rows with no error never match a non-empty facet.
   * Empty/undefined → no restriction.
   */
  errorTypes?: readonly ErrorType[]
}

export const CAPABILITY_KEYS = ["tools", "image", "video", "reasoning", "audio", "cloud"] as const
export type CapabilityKey = (typeof CAPABILITY_KEYS)[number]

export const DEFAULT_CAPABILITIES: ModelCapabilities = {
  tools: false,
  image: false,
  video: false,
  reasoning: false,
  audio: false,
  cloud: false,
}

export function formatContext(ctx: number): string {
  if (ctx >= 1_000_000) return `${(ctx / 1_000_000).toFixed(1)}M`
  if (ctx >= 1000) return `${(ctx / 1000).toFixed(0)}K`
  return String(ctx)
}

export function rowsFromSyncResults(results: readonly unknown[] | null | undefined): SyncedModelRow[] {
  const rows: SyncedModelRow[] = []
  for (const r of results ?? []) {
    const result = r as { providerId?: string; providerName?: string; models?: unknown }
    const models = result?.models as unknown[] | undefined
    if (!models) continue
    const providerId = String(result?.providerId ?? "")
    const providerName = String(result?.providerName ?? result?.providerId ?? "")
    for (const m of models) {
      const model = m as Record<string, unknown>
      const limit = (model.limit ?? undefined) as { context?: number; input?: number } | undefined
      rows.push({
        providerId,
        providerName,
        modelId: String(model.id ?? ""),
        modelName: String(model.name ?? model.id ?? ""),
        contextWindow: formatContext(Number(limit?.context ?? limit?.input ?? 0)) || "N/A",
        capabilities: (model.capabilities ?? DEFAULT_CAPABILITIES) as ModelCapabilities,
        status: String(model.status ?? "unknown"),
        type: String(model.source ?? "unknown"),
        lastTested: model.lastTested === null || model.lastTested === undefined ? null : Number(model.lastTested),
        errorDetails: (model.errorDetails as string | undefined) ?? undefined,
        cost: (model.cost as SyncedModelRow["cost"]) ?? undefined,
        freeTier:
          typeof model.freeTier === "boolean"
            ? model.freeTier
            : isFreeTierModel({
                providerId,
                id: String(model.id ?? ""),
                cost: model.cost as SyncedModelRow["cost"],
              }),
        apiFormat: typeof model.apiFormat === "string" && model.apiFormat ? model.apiFormat : undefined,
      })
    }
  }
  return rows
}

export function rowKey(providerId: string, modelId: string): string {
  return `${providerId}/${modelId}`
}

/** Case-insensitive substring match over provider/model/model-id/context window. Empty/blank query → true (no filtering). */
export function matchesSearch(model: SyncedModelRow, query: string | null | undefined): boolean {
  const q = (query ?? "").trim().toLowerCase()
  if (!q) return true
  return (
    model.providerName.toLowerCase().includes(q) ||
    model.modelName.toLowerCase().includes(q) ||
    model.modelId.toLowerCase().includes(q) ||
    model.contextWindow.toLowerCase().includes(q)
  )
}

/** True when the model has at least one enabled capability; with a capability query, true when enabled for that capability. */
export function hasCapability(model: SyncedModelRow, capability?: string): boolean {
  const caps = model.capabilities
  const enabled = CAPABILITY_KEYS.filter((k) => caps[k])
  const q = (capability ?? "").trim().toLowerCase()
  if (!q) return enabled.length > 0
  return enabled.some((k) => k === q || k.includes(q) || q.includes(k))
}

/**
 * Filter composition for the Model Sync panel.
 *
 * Semantics (REOPEN-AC-3: scoped filters do not fall back to broad matchesSearch):
 * - `all`          → free-text search over provider/model/id/context (P0-a).
 * - `capabilities` → capability-scoped (P1-b). Empty query = any enabled capability;
 *                    non-empty query matches enabled capability key (exact/substring).
 * - `provider`     → providerId scope ANDed with free-text search (P0-b).
 * - `model`        → field-scoped to modelName + modelId only. Empty query = no text filter.
 * - `id`           → field-scoped to modelId only. Empty query = no text filter.
 * - `category`     → field-scoped to row `type` (sync source/category label, e.g. "ollama",
 *                    "openai"). Empty query = no text filter.
 * - `status`       → field-scoped to the row's display status kind (statusKind).
 *                    Empty query = no text filter.
 */
export function matchesFilter(
  model: SyncedModelRow,
  filter: ModelSyncFilter,
  query: string,
  providerId?: string | null,
  statusQuery?: string,
): boolean {
  const q = (query ?? "").trim().toLowerCase()
  switch (filter) {
    case "all":
      // P0-a fix: free-text search applies even under the default "all" filter.
      return matchesSearch(model, query)
    case "capabilities":
      // P1-b fix: capability filter honors its own query/suggestions.
      return hasCapability(model, q)
    case "provider":
      // P0-b fix: provider filter is reachable and scoped by provider id, ANDed with search.
      if (providerId && model.providerId !== providerId) return false
      return matchesSearch(model, query)
    case "model":
      // REOPEN-AC-3: field-scoped to model name/id only; no broad matchesSearch fallback.
      return !q ? true : `${model.modelName} ${model.modelId}`.toLowerCase().includes(q)
    case "id":
      // REOPEN-AC-3: field-scoped to model id only; no broad matchesSearch fallback.
      return !q ? true : model.modelId.toLowerCase().includes(q)
    case "category":
      // REOPEN-AC-3: field-scoped to row.type (sync source/category) only; no broad fallback.
      return !q ? true : (model.type || "").toLowerCase().includes(q)
    case "status": {
      // Field-scoped to the display status kind (statusKind); no broad fallback.
      // Under the status filter the search box IS the status query (same
      // pattern as category/id/model), falling back to statusQuery when the
      // free-text query is empty.
      const effective = q || (statusQuery ?? "").trim().toLowerCase()
      return !effective ? true : statusKind(model).toLowerCase().includes(effective)
    }
    default:
      return true
  }
}

/**
 * Display-status vocabulary shared by the table, the filter bar, and the
 * test-details dialog. Free-tier catalog / free-tier limit hits use
 * `free_tier`; "unknown" otherwise splits into inconclusive kinds.
 */
export function statusKind(
  model: Pick<SyncedModelRow, "status" | "errorDetails" | "freeTier">,
): string {
  const facet = statusFacetOf(model)
  if (facet === "free_tier") return "free_tier"
  if (model.status === "unknown") return inconclusiveKind(model.errorDetails) ?? "unknown"
  return model.status
}

export function providerGroups(models: readonly SyncedModelRow[], opts?: ModelFilterOptions): ProviderGroup[] {
  const search = opts?.search ?? ""
  const filter = opts?.filter ?? "all"
  const providerId = opts?.providerId ?? null
  const requiredCaps = opts?.capabilities ?? []
  const statusQuery = opts?.statusQuery
  const statuses = opts?.statuses ?? []
  const errorTypes = opts?.errorTypes ?? []

  const groups: ProviderGroup[] = []
  const byId = new Map<string, ProviderGroup>()
  for (const model of models ?? []) {
    if (providerId && model.providerId !== providerId) continue
    if (!matchesFilter(model, filter, search, providerId, statusQuery)) continue
    if (requiredCaps.length > 0 && !requiredCaps.every((cap) => model.capabilities?.[cap])) continue
    if (statuses.length > 0 && !statuses.includes(statusFacetOf(model))) continue
    if (errorTypes.length > 0) {
      const type = errorTypeOf(model)
      if (!type || !errorTypes.includes(type)) continue
    }

    let group = byId.get(model.providerId)
    if (!group) {
      group = { providerId: model.providerId, providerName: model.providerName, models: [] }
      byId.set(model.providerId, group)
      groups.push(group)
    }
    group.models.push(model)
  }
  return groups
}

/**
 * "unknown" plus errorDetails means the model was tested but the result was
 * inconclusive. The server prefixes the details with the cause.
 */
export function inconclusiveKind(errorDetails?: string): "key" | "timeout" | "other" | null {
  if (!errorDetails) return null
  if (/^(No API key|Authentication error)/.test(errorDetails)) return "key"
  if (/^Timeout/.test(errorDetails)) return "timeout"
  return "other"
}
