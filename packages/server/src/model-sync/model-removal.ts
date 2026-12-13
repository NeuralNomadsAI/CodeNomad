import { readFileSync, writeFileSync } from "node:fs"
import { findAllOpencodeJsonPaths } from "./opencode-config"
import { log, persistRemovedModels, persistSyncCache, removedModels, syncCache } from "./sync-store"

/**
 * Delete model entries from EVERY opencode.json instance on this host
 * (`provider.<id>.models.<modelId>` in each file findAllOpencodeJsonPaths
 * returns: workspace/repo SSOT, shared user configs, per-user configs).
 * Best-effort per file: an unreadable/unwritable instance (e.g. another
 * user's root-owned config) logs a warning and never blocks removal, since
 * the removed-list file already keeps the models out of every synced list.
 * Files are only rewritten when a target was actually present.
 * Returns the total number of entries deleted across all files.
 */
export function removeModelsFromAllConfigs(
  targets: ReadonlyArray<{ providerId: string; modelId: string }>,
): number {
  if (targets.length === 0) return 0
  let total = 0
  for (const configPath of findAllOpencodeJsonPaths()) {
    try {
      const config = JSON.parse(readFileSync(configPath, "utf-8")) as {
        provider?: Record<string, { models?: Record<string, unknown> }>
      }
      let deleted = 0
      for (const { providerId, modelId } of targets) {
        const models = config.provider?.[providerId]?.models
        if (models && Object.prototype.hasOwnProperty.call(models, modelId)) {
          delete models[modelId]
          deleted++
        }
      }
      if (deleted > 0) {
        writeFileSync(configPath, JSON.stringify(config, null, 2) + "\n", "utf-8")
        total += deleted
      }
    } catch (error) {
      log.warn(
        `Could not remove models from ${configPath}: ${error instanceof Error ? error.message : String(error)}`,
      )
    }
  }
  return total
}

/**
 * Remove models from the model list for good (user action in the Model Sync
 * dialog). Each model is dropped from the sync cache, recorded in the persisted
 * removed list (so re-syncs and test runs never bring it back) and deleted from
 * every opencode.json instance on the host. Clearing the sync cache is
 * the way to restore them.
 */
export function removeSyncedModels(
  targets: ReadonlyArray<{ providerId: string; modelId: string }>,
  reason = "Removed by user",
): { removed: number; alreadyRemoved: number; configRemoved: number } {
  const now = Date.now()
  let removed = 0
  let alreadyRemoved = 0
  const touchedProviders = new Set<string>()
  const seen = new Set<string>()
  const valid: Array<{ providerId: string; modelId: string }> = []

  for (const target of targets) {
    if (!target?.providerId || !target?.modelId) continue
    const key = `${target.providerId}/${target.modelId}`
    if (seen.has(key)) continue
    seen.add(key)
    valid.push(target)

    const entry = syncCache.get(target.providerId)
    const index = entry ? entry.data.models.findIndex((m) => m.id === target.modelId) : -1
    if (entry && index >= 0) {
      entry.data.models.splice(index, 1)
      touchedProviders.add(target.providerId)
    }

    if (removedModels.has(key) && index < 0) {
      alreadyRemoved++
      continue
    }
    if (!removedModels.has(key)) removedModels.set(key, { reason, removedAt: now })
    removed++
  }

  if (touchedProviders.size > 0) persistSyncCache()
  if (removed > 0) persistRemovedModels()
  // Always sweep every config instance, even for already-removed models:
  // entries recorded in the removed list by older builds (or by test-driven
  // removal) can still be sitting in opencode.json files, and re-removing
  // them here is what heals those ghosts.
  const configRemoved = removeModelsFromAllConfigs(valid)
  return { removed, alreadyRemoved, configRemoved }
}
