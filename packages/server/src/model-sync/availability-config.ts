import type { ModelAvailability } from "../../../ui/src/types/session"
import { blocking } from "../../../ui/src/lib/model-sync/availability"
import { readFileSync, writeFileSync, mkdirSync, existsSync } from "node:fs"
import { join } from "node:path"
import { findOpencodeJson } from "./opencode-config"
import { removeModelsFromAllConfigs } from "./model-removal"
import { resolveProviderApiKey } from "./provider-configs"
import { configHome, getCachedSyncResults, removedModels } from "./sync-store"

// D-6: when OpenCode's config parser rejects the additive `availability`
// field, the marker lives in this sidecar file instead. Both locations are
// kept reconciled by persistSyncedModelsToConfig().
export const MODEL_AVAILABILITY_FILE = join(
  configHome(), ".config", "codenomad", "model-availability.json",
)

export interface OpenCodeConfigParserGate {
  /** True when the candidate opencode.json is accepted by OpenCode's parser. */
  accepts(configJson: string): boolean
}

/**
 * Default gate: OpenCode tolerates unknown keys inside model entries, so an
 * additive `availability` object parses as long as its shape is the shared
 * ModelAvailability record. Invalid shapes are rejected and trigger the D-6
 * fallback rather than writing a field OpenCode cannot read.
 */
export const openCodeConfigParserGate: OpenCodeConfigParserGate = {
  accepts(configJson: string): boolean {
    try {
      const parsed = JSON.parse(configJson) as {
        provider?: Record<string, { models?: Record<string, { availability?: unknown }> }>
      }
      for (const provider of Object.values(parsed.provider ?? {})) {
        for (const model of Object.values(provider.models ?? {})) {
          const raw = model.availability
          if (raw == null) continue
          if (typeof raw !== "object" || Array.isArray(raw)) return false
          const record = raw as Record<string, unknown>
          if (!["available", "unavailable", "unknown"].includes(String(record.status))) return false
          if (record.reason !== null && typeof record.reason !== "string") return false
          if (record.checkedAt !== undefined && typeof record.checkedAt !== "number") return false
          if (record.availableAt != null && typeof record.availableAt !== "number") return false
        }
      }
      return true
    } catch {
      return false
    }
  },
}

/**
 * Parser-fixture proof for AV-AC-10: a representative opencode.json carrying
 * the additive field must be accepted by the gate before the config slice
 * closes; a rejecting gate drives the sidecar fallback path.
 */
export function validateAvailabilityConfigFixture(gate: OpenCodeConfigParserGate = openCodeConfigParserGate): boolean {
  const fixture = {
    $schema: "https://opencode.ai/config.json",
    provider: {
      fixture: {
        models: {
          "fixture/model": {
            name: "Fixture",
            availability: {
              status: "unavailable",
              reason: "rate_limited",
              availableAt: 1_800_000_120_000,
              retryAfterMs: 120_000,
              remainingCredits: null,
              checkedAt: 1_800_000_000_000,
              source: "response_429",
            },
          },
        },
      },
    },
  }
  return gate.accepts(JSON.stringify(fixture))
}

function writeModelAvailabilityFallback(map: Record<string, ModelAvailability>): string {
  const dir = join(configHome(), ".config", "codenomad")
  if (!existsSync(dir)) mkdirSync(dir, { recursive: true })
  const payload = { version: 1, availability: map }
  writeFileSync(MODEL_AVAILABILITY_FILE, JSON.stringify(payload, null, 2), "utf-8")
  return MODEL_AVAILABILITY_FILE
}

/**
 * Persist synced models back to opencode.json so that OpenCode / NomadWorks
 * agents pick up the latest model lists, context limits, and capabilities.
 *
 * For each provider in the sync cache:
 *  - New models are added
 *  - Existing models get updated limits and capability flags
 *  - Models recorded in the removed list (provider-side or user removal) are
 *    deleted from the config, and swept from every other opencode.json
 *    instance on the host — a removed model must never survive as a ghost
 *    entry the OpenCode engines still offer.
 */
export function persistSyncedModelsToConfig(
  options: { parserGate?: OpenCodeConfigParserGate } = {},
): {
  updated: number
  added: number
  configRemoved: number
  path: string
  availabilityLocation: "opencode.json" | "model-availability.json"
  parserAccepted: boolean
} {
  const parserGate = options.parserGate ?? openCodeConfigParserGate
  const configPath = findOpencodeJson()
  if (!configPath) {
    throw new Error("opencode.json not found — cannot persist synced models")
  }

  const raw = readFileSync(configPath, "utf-8")
  const config = JSON.parse(raw) as {
    provider?: Record<string, {
      models?: Record<string, {
        name?: string
        tool_call?: boolean
        reasoning?: boolean
        attachment?: boolean
        limit?: { context?: number; output?: number; input?: number }
        cost?: { input?: number; output?: number }
        availability?: ModelAvailability
        [key: string]: unknown
      }>
      [key: string]: unknown
    }>
  }

  if (!config.provider) {
    config.provider = {}
  }

  let added = 0
  let updated = 0
  let configRemoved = 0
  const availabilityMap: Record<string, ModelAvailability> = {}

  // Purge removed-list models from this config before merging cached models,
  // so a later Sync → Persist can never resurrect (or leave behind) a model
  // the provider removed or the user deleted. Keys are `provider/modelId`
  // where modelId itself may contain slashes — split on the first slash.
  const removedTargets: Array<{ providerId: string; modelId: string }> = []
  for (const key of removedModels.keys()) {
    const sep = key.indexOf("/")
    if (sep <= 0) continue
    const providerId = key.slice(0, sep)
    const modelId = key.slice(sep + 1)
    removedTargets.push({ providerId, modelId })
    const models = config.provider[providerId]?.models
    if (models && Object.prototype.hasOwnProperty.call(models, modelId)) {
      delete models[modelId]
      configRemoved++
    }
  }

  for (const result of getCachedSyncResults()) {
    const providerId = result.providerId
    if (!config.provider[providerId]) {
      // SCR-2026-12-05-001 (T4): relaxed skip rule. Skip a provider only when it
      // is absent from the config AND has no resolvable apiKey from env/config.
      // When a key exists, create the provider entry with that key so the
      // synced models are persisted (TECH_NOTES §2 Q2). This fixes the
      // persistence double-break for `source:"api"` providers like `opencode`
      // that model-sync covers but the config did not list.
      const apiKey = resolveProviderApiKey(providerId)
      if (!apiKey) continue
      config.provider[providerId] = { apiKey, models: {} }
    }

    if (!config.provider[providerId].models) {
      config.provider[providerId].models = {}
    }

    const modelsMap = config.provider[providerId].models!

    for (const synced of result.models) {
      const existing = modelsMap[synced.id]
      const cap = synced.capabilities
      const marker = synced.availability && blocking(synced.availability) ? synced.availability : null

      const modelEntry: Record<string, unknown> = {
        name: synced.name,
        tool_call: cap?.tools ?? existing?.tool_call ?? false,
        reasoning: cap?.reasoning ?? existing?.reasoning ?? false,
        attachment: cap?.image ?? existing?.attachment ?? false,
        limit: {
          context: synced.limit?.context ?? existing?.limit?.context ?? 0,
          output: synced.limit?.output ?? existing?.limit?.output ?? 0,
          ...(synced.limit?.input || existing?.limit?.input
            ? { input: synced.limit?.input ?? existing?.limit?.input }
            : {}),
        },
        ...(synced.cost?.input || synced.cost?.output
          ? { cost: { input: synced.cost?.input ?? 0, output: synced.cost?.output ?? 0 } }
          : existing?.cost
            ? { cost: existing.cost }
            : {}),
      }

      // D-1/D-6: additive marker only. A recovered model loses the marker but
      // keeps its entry; `...existing` preserves every other field verbatim.
      const merged: Record<string, unknown> = { ...existing, ...modelEntry }
      if (marker) {
        merged.availability = marker
        availabilityMap[`${providerId}/${synced.id}`] = marker
      } else {
        delete merged.availability
      }

      modelsMap[synced.id] = merged as (typeof modelsMap)[string]
      if (existing) updated++
      else added++
    }
  }

  const candidateJson = JSON.stringify(config, null, 2)
  const parserAccepted = parserGate.accepts(candidateJson)
  let serialized = candidateJson
  if (!parserAccepted) {
    // Keep opencode.json parseable; the sidecar file is now authoritative.
    for (const provider of Object.values(config.provider ?? {})) {
      for (const model of Object.values(provider.models ?? {})) {
        delete (model as Record<string, unknown>).availability
      }
    }
    serialized = JSON.stringify(config, null, 2)
  }
  writeFileSync(configPath, serialized, "utf-8")
  writeModelAvailabilityFallback(availabilityMap)

  // The primary config is already purged above; sweep the remaining
  // instances (shared/per-user configs) so no ghost entries survive there.
  if (removedTargets.length > 0) {
    configRemoved += removeModelsFromAllConfigs(removedTargets)
  }

  return {
    updated,
    added,
    configRemoved,
    path: configPath,
    availabilityLocation: parserAccepted ? "opencode.json" : "model-availability.json",
    parserAccepted,
  }
}
