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

/** Which panel-level action is currently running (drives the spinning icon). */
export type ModelSyncPendingAction = "sync" | "testAll" | "test" | "deactivate" | "remove" | "clear" | null

/** Which per-row action is running on a row (drives that row's spinning icon). */
export type ModelSyncRowPendingAction = "test" | "toggle"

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
  // In-flight action tracking for the icon buttons' spinner state. Distinct
  // from `status` (busy/idle): this names WHICH button is working.
  const [pendingAction, setPendingAction] = createSignal<ModelSyncPendingAction>(null)
  const [pendingRowAction, setPendingRowAction] = createSignal<{ key: string; action: ModelSyncRowPendingAction } | null>(null)
  const [lastSync, setLastSync] = createSignal<number | null>(null)
  const [error, setError] = createSignal<string | null>(null)
  const [testSummary, setTestSummary] = createSignal<string | null>(null)
  // Row selection (keys survive poll refreshes) for bulk test / remove.
  const [selection, setSelection] = createSignal<Selection>(EMPTY_SELECTION)
  // Provider selection (SCR-2026-12-08-002, D-2): scopes Sync/Test to the
  // checked provider groups; empty = all providers (MS-AC-3).
  const [selectedProviderIds, setSelectedProviderIds] = createSignal<ReadonlySet<string>>(new Set())
  // Soft-disabled models (SCR-2026-12-08-002): server-persisted keys
  // ("providerId/modelId") mirrored here so rows can badge + toggle.
  const [deactivatedKeys, setDeactivatedKeys] = createSignal<ReadonlySet<string>>(new Set())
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
    // Drop provider selections for providers that no longer have rows.
    setSelectedProviderIds((current) => {
      if (current.size === 0) return current
      const live = new Set(rows.map((r) => r.providerId))
      const next = new Set([...current].filter((id) => live.has(id)))
      return next.size === current.size ? current : next
    })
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
      setDeactivatedKeys(new Set(Array.isArray(data.deactivatedKeys) ? data.deactivatedKeys : []))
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
    // Resolve the provider scope BEFORE clearing the rows (names come from
    // the current table). D-2: checked providers sync only themselves; an
    // empty selection syncs every provider (MS-AC-2/MS-AC-3). A scoped sync
    // replaces the table with that subset until the idle poll reloads the
    // full cache (~5s) — the poll is the source of truth.
    const providerIds = Array.from(selectedProviderIds())
    const providers = providerIds.length === 0
      ? []
      : providerIds.map((id) => ({
          id,
          name: models().find((m) => m.providerId === id)?.providerName ?? id,
          models: [],
        }))
    setStatus("syncing")
    setPendingAction("sync")
    setError(null)
    setModels([])
    try {
      const data = await api.syncModels({ providers })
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
    } finally {
      setPendingAction(null)
    }
  }

  const clearCache = async () => {
    setPendingAction("clear")
    try {
      await api.clearCache()
      setLastSync(Date.now())
      // The server clears the deactivated set with the cache (mirrors removed);
      // refresh the local mirror so row badges follow immediately.
      void loadCached()
    } catch (e: unknown) {
      setError((e as Error).message || t("settings.section.modelSync.clearCacheFailed"))
    } finally {
      setPendingAction(null)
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
    // D-2 scoping for the default (no explicit targets) Test: only the
    // checked providers' models; empty selection tests everything.
    // Free-tier rows stay skipped by default in both cases.
    const providerIds = selectedProviderIds()
    const pool = targets
      ? snapshot
      : providerIds.size > 0
        ? snapshot.filter((m) => providerIds.has(m.providerId))
        : snapshot
    const toTest = targets ?? pool.filter((m) => !m.freeTier)
    if (toTest.length === 0) return
    setStatus("testing")
    setPendingAction(targets ? "test" : "testAll")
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
      setPendingAction(null)
    }
  }

  const testSelected = () => testModels(selectedRows(selection(), models()))

  // Remove the selected models from the list. Persisted server-side (removed
  // list + opencode.json), so re-syncs and the model picker no longer include them.
  const removeSelected = async () => {
    const targets = selectedRows(selection(), models())
    if (targets.length === 0) return
    setStatus("testing") // reuse the busy state: disables the other actions
    setPendingAction("remove")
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
      setPendingAction(null)
    }
  }

  // ---- Soft-disable (SCR-2026-12-08-002) -----------------------------------
  // The local mirror of the server's deactivated set; rows badge/toggle from
  // it. Server state is the source of truth — every change goes through the
  // idempotent routes and is then mirrored here + broadcast to the picker.

  const isDeactivated = (model: SyncedModelRow) => deactivatedKeys().has(rowKey(model.providerId, model.modelId))

  const setModelsDeactivated = async (targets: SyncedModelRow[], deactivated: boolean, pendingRowKey?: string) => {
    if (targets.length === 0) return
    setStatus("testing") // reuse the busy state: disables the other actions
    // Spinner target: the clicked row's toggle, or the bulk-bar Deactivate button.
    if (pendingRowKey) setPendingRowAction({ key: pendingRowKey, action: "toggle" })
    else setPendingAction("deactivate")
    setError(null)
    setTestSummary(null)
    try {
      const modelsArg = targets.map((m) => ({ providerId: m.providerId, modelId: m.modelId }))
      let summary: string
      if (deactivated) {
        const result = await api.deactivateModels({ models: modelsArg })
        summary = t("settings.section.modelSync.bulk.deactivated", { count: result.deactivated + result.alreadyDeactivated })
      } else {
        const result = await api.activateModels({ models: modelsArg })
        summary = t("settings.section.modelSync.bulk.activated", { count: result.activated + result.alreadyActive })
      }
      setDeactivatedKeys((current) => {
        const next = new Set<string>(current)
        for (const m of targets) {
          const key = rowKey(m.providerId, m.modelId)
          if (deactivated) next.add(key)
          else next.delete(key)
        }
        return next
      })
      setTestSummary(summary)
      // Picker refetches /cached and rebuilds its gate (MS-AC-10/MS-AC-11)
      notifySyncComplete()
    } catch (e: unknown) {
      setError(t(deactivated ? "settings.section.modelSync.bulk.deactivateFailed" : "settings.section.modelSync.bulk.activateFailed", { message: failureMessage(e) }))
    } finally {
      setStatus("idle")
      setPendingAction(null)
      setPendingRowAction(null)
    }
  }

  /** Per-row toggle (MS-AC-4): deactivate when active, re-activate when quieted (C-3). */
  const toggleModelDeactivated = async (model: SyncedModelRow) => {
    await setModelsDeactivated([model], !isDeactivated(model), rowKey(model.providerId, model.modelId))
  }

  /**
   * Bulk-bar "Deactivate" (MS-AC-6/8): the union of the selected rows and
   * every model of the provider-checked groups (D-3 group scope).
   */
  const deactivateSelection = async () => {
    const targets = new Map<string, SyncedModelRow>()
    for (const row of selectedRows(selection(), models())) {
      targets.set(rowKey(row.providerId, row.modelId), row)
    }
    const providerIds = selectedProviderIds()
    if (providerIds.size > 0) {
      for (const row of models()) {
        if (providerIds.has(row.providerId)) targets.set(rowKey(row.providerId, row.modelId), row)
      }
    }
    await setModelsDeactivated([...targets.values()], true)
  }

  // Test a single model by provider/model ID. "unknown" rows are testable —
  // that is exactly the state we want to resolve.
  const testSingleModel = async (model: SyncedModelRow) => {
    setStatus("testing")
    setPendingRowAction({ key: rowKey(model.providerId, model.modelId), action: "test" })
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
      setPendingRowAction(null)
    }
  }

  return {
    status,
    lastSync,
    error,
    testSummary,
    emptyProviders,
    isBusy,
    // Icon-button spinner state: which action (panel- or row-level) is running.
    pendingAction,
    isRowActionPending: (model: SyncedModelRow, action: ModelSyncRowPendingAction) =>
      pendingRowAction()?.key === rowKey(model.providerId, model.modelId) && pendingRowAction()?.action === action,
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
    // Provider scoping (D-2)
    selectedProviderIds,
    isProviderSelected: (providerId: string) => selectedProviderIds().has(providerId),
    toggleProvider: (providerId: string) =>
      setSelectedProviderIds((current) => {
        const next = new Set(current)
        if (next.has(providerId)) next.delete(providerId)
        else next.add(providerId)
        return next
      }),
    clearProviderSelection: () => setSelectedProviderIds(new Set<string>()),
    // Soft-disable (SCR-2026-12-08-002)
    deactivatedKeys,
    isDeactivated,
    toggleModelDeactivated,
    deactivateSelection,
  }
}

export type ModelSyncController = ReturnType<typeof createModelSyncController>
