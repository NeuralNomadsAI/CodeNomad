/**
 * Single owner of the model-sync state: the in-memory sync cache and the
 * removed-models list, both persisted under ~/.config/codenomad. Every other
 * model-sync module reads and mutates them through this module so there is
 * exactly one instance per process.
 */
import { readFileSync, writeFileSync, mkdirSync, existsSync } from "node:fs"
import { join } from "node:path"
import { homedir } from "node:os"
import { createLogger } from "../logger"
import type { ModelSyncResult, SyncedModel } from "./sync-types"

export const log = createLogger({ component: "model-sync" })

/**
 * CodeNomad state root. `HOME` is honoured explicitly so tests (and alternate
 * configs) can redirect cache/config files; `homedir()` alone ignores HOME
 * under Bun and would write into the real user home during unit tests.
 */
export function configHome(): string {
  return process.env.HOME || homedir()
}

// Cache for model sync results
export const syncCache: Map<string, { data: ModelSyncResult; timestamp: number }> = new Map()
const CACHE_TTL = 5 * 60 * 1000 // 5 minutes

// File-based persistence path
const SYNC_CACHE_FILE = join(configHome(), ".config", "codenomad", "model-sync-cache.json")

export function getCachedSync(providerId: string): ModelSyncResult | null {
  const cached = syncCache.get(providerId)
  if (cached && Date.now() - cached.timestamp < CACHE_TTL) {
    return cached.data
  }
  return null
}

export function setCachedSync(providerId: string, data: ModelSyncResult): void {
  syncCache.set(providerId, { data, timestamp: Date.now() })
  persistSyncCache()
}

// Persist sync cache to file so it survives server restarts
export function persistSyncCache(): void {
  try {
    const dir = join(configHome(), ".config", "codenomad")
    if (!existsSync(dir)) mkdirSync(dir, { recursive: true })

    const serialized: Record<string, { data: ModelSyncResult; timestamp: number }> = {}
    for (const [key, value] of syncCache.entries()) {
      serialized[key] = value
    }
    writeFileSync(SYNC_CACHE_FILE, JSON.stringify(serialized, null, 2), "utf-8")
  } catch (error) {
    // Non-fatal — in-memory cache still works
    log.warn(`Could not save model sync cache to ${SYNC_CACHE_FILE}: ${error instanceof Error ? error.message : String(error)}`)
  }
}

// Load sync cache from file on startup
function loadSyncCacheFromFile(): void {
  try {
    if (!existsSync(SYNC_CACHE_FILE)) return
    const raw = readFileSync(SYNC_CACHE_FILE, "utf-8")
    const parsed = JSON.parse(raw) as Record<string, { data: ModelSyncResult; timestamp: number }>
    for (const [key, value] of Object.entries(parsed)) {
      syncCache.set(key, value)
    }
  } catch {
    // Non-fatal — start with empty cache
  }
}

// Models the provider said don't exist (404/410). Kept in their own file so
// a re-sync from a static provider list doesn't bring them back.
const REMOVED_MODELS_FILE = join(configHome(), ".config", "codenomad", "model-sync-removed.json")
export const removedModels = new Map<string, { reason: string; removedAt: number }>()

function loadRemovedModels(): void {
  try {
    if (!existsSync(REMOVED_MODELS_FILE)) return
    const parsed = JSON.parse(readFileSync(REMOVED_MODELS_FILE, "utf-8")) as Record<string, { reason: string; removedAt: number }>
    for (const [key, value] of Object.entries(parsed)) removedModels.set(key, value)
  } catch (error) {
    log.warn(`Could not read ${REMOVED_MODELS_FILE}: ${error instanceof Error ? error.message : String(error)}`)
  }
}

export function persistRemovedModels(): void {
  try {
    const dir = join(configHome(), ".config", "codenomad")
    if (!existsSync(dir)) mkdirSync(dir, { recursive: true })
    writeFileSync(REMOVED_MODELS_FILE, JSON.stringify(Object.fromEntries(removedModels), null, 2), "utf-8")
    log.info(`Saved ${removedModels.size} removed model(s) to ${REMOVED_MODELS_FILE}`)
  } catch (error) {
    log.warn(`Could not save removed models to ${REMOVED_MODELS_FILE}: ${error instanceof Error ? error.message : String(error)}`)
  }
}

// Models the user soft-disabled (SCR-2026-12-08-002). Parallel to the removed
// list but reversible: entries stay in the cache/config and can be
// re-activated in place. Persisted in its own file so the two sets can never
// bleed into each other (MS-AC-12).
const DEACTIVATED_MODELS_FILE = join(configHome(), ".config", "codenomad", "model-sync-deactivated.json")
export const deactivatedModels = new Map<string, { reason: string; deactivatedAt: number }>()

function loadDeactivatedModels(): void {
  try {
    if (!existsSync(DEACTIVATED_MODELS_FILE)) return
    const parsed = JSON.parse(readFileSync(DEACTIVATED_MODELS_FILE, "utf-8")) as Record<string, { reason: string; deactivatedAt: number }>
    for (const [key, value] of Object.entries(parsed)) deactivatedModels.set(key, value)
  } catch (error) {
    log.warn(`Could not read ${DEACTIVATED_MODELS_FILE}: ${error instanceof Error ? error.message : String(error)}`)
  }
}

export function persistDeactivatedModels(): void {
  try {
    const dir = join(configHome(), ".config", "codenomad")
    if (!existsSync(dir)) mkdirSync(dir, { recursive: true })
    writeFileSync(DEACTIVATED_MODELS_FILE, JSON.stringify(Object.fromEntries(deactivatedModels), null, 2), "utf-8")
    log.info(`Saved ${deactivatedModels.size} deactivated model(s) to ${DEACTIVATED_MODELS_FILE}`)
  } catch (error) {
    log.warn(`Could not save deactivated models to ${DEACTIVATED_MODELS_FILE}: ${error instanceof Error ? error.message : String(error)}`)
  }
}

/** Where this server process reads and writes model-sync state */
export function getModelSyncPaths() {
  return { home: configHome(), cacheFile: SYNC_CACHE_FILE, removedFile: REMOVED_MODELS_FILE, deactivatedFile: DEACTIVATED_MODELS_FILE, pid: process.pid }
}

export function getRemovedModels(): Array<{ key: string; reason: string; removedAt: number }> {
  return Array.from(removedModels.entries()).map(([key, v]) => ({ key, ...v }))
}

// Load on module init
loadSyncCacheFromFile()
loadRemovedModels()
loadDeactivatedModels()

/** "providerId/modelId" keys of every model the user or a test removed. */
export function getRemovedModelKeys(): string[] {
  return Array.from(removedModels.keys())
}

/** "providerId/modelId" keys of every model the user soft-disabled (SCR-2026-12-08-002). */
export function getDeactivatedModelKeys(): string[] {
  return Array.from(deactivatedModels.keys())
}

export function getDeactivatedModels(): Array<{ key: string; reason: string; deactivatedAt: number }> {
  return Array.from(deactivatedModels.entries()).map(([key, v]) => ({ key, ...v }))
}

// Get all cached sync results (for merging into model selector)
export function getCachedSyncResults(): ModelSyncResult[] {
  return Array.from(syncCache.values()).map((v) => v.data)
}

// Build a lookup map of "providerId/modelId" → SyncedModel for quick merging
export function getCachedModelMap(): Map<string, SyncedModel> {
  const map = new Map<string, SyncedModel>()
  for (const result of getCachedSyncResults()) {
    for (const model of result.models) {
      map.set(`${result.providerId}/${model.id}`, model)
    }
  }
  return map
}

export function clearSyncCache(): void {
  syncCache.clear()
  persistSyncCache()
  // Clearing the cache also brings back models removed after a 404/410
  removedModels.clear()
  persistRemovedModels()
  // Mirror of the removed list: clearing the cache re-activates every
  // soft-disabled model too (SCR-2026-12-08-002, D-1 "mirror" semantics).
  deactivatedModels.clear()
  persistDeactivatedModels()
}
