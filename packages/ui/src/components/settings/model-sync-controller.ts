import { createEffect, createSignal, onCleanup, onMount, type Accessor, type Setter } from "solid-js"

import { useI18n } from "../../lib/i18n"
import { createModelSyncApi, type ModelSyncApi } from "../../lib/model-sync/api"
import { inconclusiveKind, rowKey, rowsFromSyncResults, type SyncedModelRow } from "../../lib/model-sync/filter-models"
import { emptyProviderNotes, type EmptyProviderNote } from "../../lib/model-sync/provider-groups"
import {
  EMPTY_SELECTION,
  pruneSelection,
  selectedRows,
  toggleKey,
  toggleRows,
  type Selection,
} from "../../lib/model-sync/selection"

export type ModelSyncStatus = "idle" | "syncing" | "testing" | "syncComplete" | "syncError"

export interface ModelSyncControllerOptions {
  models: Accessor<SyncedModelRow[]>
  setModels: Setter<SyncedModelRow[]>
  /** Called whenever fresh rows replace the table (cache poll, sync, test, remove). */
  onRowsLoaded: (rows: SyncedModelRow[]) => void
}

const TEST_TIMEOUT_MS = 15_000
const POLL_INTERVAL_MS = 5_000

/** Tell the model selector to re-fetch providers (it merges the sync cache). */
const notifySyncComplete = () => window.dispatchEvent(new CustomEvent("model-sync-complete"))

/**
 * Data + actions behind the Model Sync settings section: loading and polling
 * the server cache, sync / test / remove, and the row selection used by the
 * bulk bar. Presentation-free, so the section can be pure composition.
 */
export function createModelSyncController(options: ModelSyncControllerOptions) {
  const { t } = useI18n()
  const { models, setModels, onRowsLoaded } = options
  const api: ModelSyncApi = createModelSyncApi({ fetchImpl: (input, init) => fetch(input, init) })

  const [status, setStatus] = createSignal<ModelSyncStatus>("idle")
  const [lastSync, setLastSync] = createSignal<number | null>(null)
  const [error, setError] = createSignal<string | null>(null)
  const [testSummary, setTestSummary] = createSignal<string | null>(null)
  // Row selection (keys survive poll refreshes) for bulk test / remove.
  const [selection, setSelection] = createSignal<Selection>(EMPTY_SELECTION)
  // Providers whose sync returned no models. They have no rows, so without this
  // they would silently disappear from the table.
  const [emptyProviders, setEmptyProviders] = createSignal<EmptyProviderNote[]>([], {
    equals: (a, b) => JSON.stringify(a) === JSON.stringify(b),
  })

  const isBusy = () => status() !== "idle"
  const failureMessage = (e: unknown) => (e as Error).message || t("settings.section.modelSync.unknownError")

  // Drop selected keys whose rows disappeared (removed, or gone after a refresh).
  createEffect(() => {
    const rows = models()
    setSelection((current) => pruneSelection(current, rows))
  })

  const rowsSignature = (rows: SyncedModelRow[]) =>
    rows
      .map(
        (r) =>
          `${r.providerId}/${r.modelId}:${r.status}:${r.lastTested ?? ""}:${r.contextWindow}:${r.type}:${r.errorDetails ?? ""}`,
      )
      .join("|")

  const loadCached = async () => {
    try {
      const data = await api.getCachedModels()
      const cachedRows = rowsFromSyncResults(data.results)
      setEmptyProviders(emptyProviderNotes(data.results))
      if (cachedRows.length > 0) {
        // REOPEN-AC-1: avoid unnecessary signal churn so poll refresh does not reset UI state.
        if (rowsSignature(cachedRows) !== rowsSignature(models())) setModels(cachedRows)
        onRowsLoaded(cachedRows)
      }
    } catch {
      // Non-fatal — keep current table
    }
  }

  // Load cached results on mount, then poll. Polling pauses during
  // sync/test so it doesn't overwrite in-flight rows.
  onMount(() => {
    void loadCached()
    const interval = setInterval(() => {
      if (status() === "idle") void loadCached()
    }, POLL_INTERVAL_MS)
    onCleanup(() => clearInterval(interval))
  })

  const syncModels = async () => {
    setStatus("syncing")
    setError(null)
    setModels([])
    try {
      const data = await api.syncModels({ providers: [] })
      const syncedRows = rowsFromSyncResults(data.results)
      setEmptyProviders(emptyProviderNotes(data.results))
      setModels(syncedRows)
      onRowsLoaded(syncedRows)
      setStatus("syncComplete")
      setLastSync(Date.now())

      // Model selector re-fetches providers with merged sync data
      notifySyncComplete()

      // Also persist synced models to opencode.json config
      try {
        await api.persist()
      } catch {
        // Non-fatal — persistence to config is best-effort
      }

      setTimeout(() => setStatus("idle"), 2000)
    } catch (e: unknown) {
      setStatus("syncError")
      setError((e as Error).message || t("settings.section.modelSync.syncError"))
      setTimeout(() => setStatus("idle"), 3000)
    }
  }

  const clearCache = async () => {
    try {
      await api.clearCache()
      setLastSync(Date.now())
    } catch (e: unknown) {
      setError((e as Error).message || t("settings.section.modelSync.clearCacheFailed"))
    }
  }

  const summarize = (counts: { available: number; noCredits: number; error: number; noKey: number; notVerified: number }, tested: number) => {
    const parts = [t("settings.section.modelSync.summary.available", { count: counts.available })]
    if (counts.noKey) parts.push(t("settings.section.modelSync.summary.noKey", { count: counts.noKey }))
    if (counts.noCredits) parts.push(t("settings.section.modelSync.summary.noCredits", { count: counts.noCredits }))
    if (counts.error) parts.push(t("settings.section.modelSync.summary.error", { count: counts.error }))
    if (counts.notVerified) parts.push(t("settings.section.modelSync.summary.notVerified", { count: counts.notVerified }))
    return `${t("settings.section.modelSync.summary.tested", { count: tested })} · ${parts.join(" · ")}`
  }

  // Test every row, or only `targets` (the selected rows). Bulk "Test all"
  // skips free-tier catalog models (separate free allowance ≠ paid credits);
  // an explicit selection (including free-tier) still runs.
  const testModels = async (targets?: SyncedModelRow[]) => {
    const snapshot = models()
    const toTest = targets ?? snapshot.filter((m) => !m.freeTier)
    if (toTest.length === 0) return
    setStatus("testing")
    setError(null)
    setTestSummary(null)
    const testKeys = new Set(toTest.map((m) => rowKey(m.providerId, m.modelId)))
    // Show the tested rows as "testing" while the batch runs
    setModels(snapshot.map((m) => (testKeys.has(rowKey(m.providerId, m.modelId)) ? { ...m, status: "testing" } : m)))
    try {
      // API keys are resolved server-side from env; none are sent from here
      const tests = toTest.map((m) => ({ providerId: m.providerId, modelId: m.modelId, timeoutMs: TEST_TIMEOUT_MS }))
      const data = await api.testModels({ tests, concurrency: Math.min(3, tests.length) })

      // Results come back in completion order, so match by provider/model, not index
      const byKey = new Map<string, any>()
      for (const r of data.results) byKey.set(rowKey(r.providerId, r.modelId), r)

      // Drop models the server removed (provider returned 404/410, or the model
      // is unsupported by the provider: batch-only, BYOK, privacy-blocked, retired)
      const removedCount = snapshot.filter((m) => byKey.get(rowKey(m.providerId, m.modelId))?.removed).length
      const updated = snapshot
        .filter((m) => !byKey.get(rowKey(m.providerId, m.modelId))?.removed)
        .map((m) => {
          const r = byKey.get(rowKey(m.providerId, m.modelId))
          if (!r) return m
          return {
            ...m,
            status: r.status,
            lastTested: r.testedAt ?? Date.now(),
            errorDetails: r.status === "available" ? undefined : r.errorDetails,
          }
        })

      setModels(updated)
      onRowsLoaded(updated)

      // Count only the rows this run tested
      const counts = { available: 0, noCredits: 0, error: 0, noKey: 0, notVerified: 0 }
      for (const m of updated) {
        const r = byKey.get(rowKey(m.providerId, m.modelId))
        if (!r) continue
        if (r.status === "available") counts.available++
        else if (r.status === "insufficient_funds") counts.noCredits++
        else if (r.status === "error") counts.error++
        else if (inconclusiveKind(r.errorDetails) === "key") counts.noKey++
        else counts.notVerified++
      }
      setTestSummary(summarize(counts, byKey.size))

      // Statuses are saved on the server now; let the model selector refresh
      notifySyncComplete()
      if (removedCount > 0) setError(t("settings.section.modelSync.sync.removed", { count: removedCount }))
    } catch (e: unknown) {
      setModels(snapshot) // restore previous statuses
      setError(t("settings.section.modelSync.testFailed", { message: failureMessage(e) }))
    } finally {
      setStatus("idle")
    }
  }

  const testSelected = () => testModels(selectedRows(selection(), models()))

  // Remove the selected models from the list. Persisted server-side (removed
  // list + opencode.json), so re-syncs and the model picker no longer include them.
  const removeSelected = async () => {
    const targets = selectedRows(selection(), models())
    if (targets.length === 0) return
    setStatus("testing") // reuse the busy state: disables the other actions
    setError(null)
    setTestSummary(null)
    try {
      const result = await api.removeModels({
        models: targets.map((m) => ({ providerId: m.providerId, modelId: m.modelId })),
      })
      const gone = new Set(targets.map((m) => rowKey(m.providerId, m.modelId)))
      const remaining = models().filter((m) => !gone.has(rowKey(m.providerId, m.modelId)))
      setModels(remaining)
      setSelection(EMPTY_SELECTION)
      onRowsLoaded(remaining)
      setTestSummary(t("settings.section.modelSync.bulk.removed", { count: result.removed + result.alreadyRemoved }))
      // The picker re-fetches providers and now skips the removed models
      notifySyncComplete()
    } catch (e: unknown) {
      setError(t("settings.section.modelSync.bulk.removeFailed", { message: failureMessage(e) }))
    } finally {
      setStatus("idle")
    }
  }

  // Test a single model by provider/model ID. "unknown" rows are testable —
  // that is exactly the state we want to resolve.
  const testSingleModel = async (model: SyncedModelRow) => {
    setStatus("testing")
    setError(null)
    try {
      await api.testModel({ providerId: model.providerId, modelId: model.modelId, timeoutMs: TEST_TIMEOUT_MS })

      // Refresh the cached models so the tested row's status updates immediately.
      await loadCached()
      notifySyncComplete()
    } catch (e: unknown) {
      setError(t("settings.section.modelSync.testFailed", { message: failureMessage(e) }))
    } finally {
      setStatus("idle")
    }
  }

  return {
    status,
    lastSync,
    error,
    testSummary,
    emptyProviders,
    isBusy,
    selection,
    syncModels,
    clearCache,
    testModels,
    testSelected,
    removeSelected,
    testSingleModel,
    isSelected: (model: SyncedModelRow) => selection().has(rowKey(model.providerId, model.modelId)),
    toggleRow: (model: SyncedModelRow) =>
      setSelection((current) => toggleKey(current, rowKey(model.providerId, model.modelId))),
    toggleRows: (rows: readonly SyncedModelRow[]) => setSelection((current) => toggleRows(current, rows)),
    clearSelection: () => setSelection(EMPTY_SELECTION),
  }
}

export type ModelSyncController = ReturnType<typeof createModelSyncController>
