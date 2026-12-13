import { Show, createMemo, createSignal, type Component } from "solid-js"
import { FilterX, Terminal } from "lucide-solid"

import { useI18n } from "../../lib/i18n"
import { rowKey, type SyncedModelRow } from "../../lib/model-sync/filter-models"
import { selectedRows, selectionState } from "../../lib/model-sync/selection"
import { ModelSyncBulkBar } from "./model-sync-bulk-bar"
import { createModelSyncController } from "./model-sync-controller"
import { ModelSyncDetailsDialog } from "./model-sync-details-dialog"
import { ModelSyncEmptyProviders } from "./model-sync-empty-providers"
import { ModelSyncFiltersBar } from "./model-sync-filters-bar"
import { createModelSyncFilters } from "./model-sync-filter-state"
import { createGroupCollapse } from "./model-sync-group-collapse"
import { ModelSyncSyncCard } from "./model-sync-sync-card"
import { ModelSyncTable } from "./model-sync-table"

/**
 * Settings → Model Sync. Composition only: data/actions live in
 * model-sync-controller, filters in model-sync-filter-state, and the pieces
 * (sync card, filters bar, bulk bar, table, details dialog) are their own files.
 */
export const ModelSyncSettingsSection: Component = () => {
  const { t } = useI18n()
  const [models, setModels] = createSignal<SyncedModelRow[]>([])
  const filters = createModelSyncFilters(models)
  const sync = createModelSyncController({ models, setModels, onRowsLoaded: filters.ensureProviderSelection })
  const collapse = createGroupCollapse(filters.visibleGroups)

  // Test-details dialog: the row whose details are open (null = closed).
  const [detailsRow, setDetailsRow] = createSignal<SyncedModelRow | null>(null)
  // Keep the open dialog in sync with refreshed rows (poll updates
  // status/errorDetails; the dialog reads the freshest record by key).
  const activeDetails = createMemo(() => {
    const row = detailsRow()
    if (!row) return null
    return models().find((m) => rowKey(m.providerId, m.modelId) === rowKey(row.providerId, row.modelId)) ?? row
  })

  // Selection views: the header checkbox acts on the visible rows only.
  const headerState = createMemo(() => selectionState(sync.selection(), filters.visibleModels()))
  const hiddenSelectedCount = createMemo(
    () => sync.selection().size - selectedRows(sync.selection(), filters.visibleModels()).length,
  )

  return (
    <div class="settings-section-stack">
      <ModelSyncSyncCard
        status={sync.status()}
        pendingAction={sync.pendingAction()}
        lastSync={sync.lastSync()}
        error={sync.error()}
        testSummary={sync.testSummary()}
        onSync={() => void sync.syncModels()}
        onTestAll={() => void sync.testModels()}
        onClearCache={() => void sync.clearCache()}
      />

      {/* Model List Card */}
      <div class="settings-card">
        <div class="settings-card-header">
          <div class="settings-card-heading-with-icon">
            <Terminal class="settings-card-heading-icon" />
            <div>
              <h3 class="settings-card-title">{t("settings.section.modelSync.modelTitle")}</h3>
              <p class="settings-card-subtitle">{t("settings.section.modelSync.modelSubtitle")}</p>
            </div>
          </div>
        </div>

        <div class="settings-card-content">
          {/* Render filters bar unconditionally so the search field and category filter are always available */}
          <ModelSyncFiltersBar
            rows={models()}
            searchQuery={filters.searchQuery()}
            onSearchChange={filters.setSearchQuery}
            filter={filters.selectedFilter()}
            onFilterChange={filters.setSelectedFilter}
            providerId={filters.selectedProvider()}
            onProviderChange={filters.setSelectedProvider}
            providerOptions={filters.providerOptions()}
            selectedCapabilities={filters.selectedCapabilities()}
            onToggleCapability={filters.toggleCapability}
            selectedStatuses={filters.selectedStatuses()}
            onToggleStatus={filters.toggleStatus}
            selectedErrorTypes={filters.selectedErrorTypes()}
            onToggleErrorType={filters.toggleErrorType}
          />

          {/* Bulk actions for the selected rows: test, deactivate, or remove */}
          <ModelSyncBulkBar
            selectedCount={sync.selection().size}
            hiddenSelectedCount={hiddenSelectedCount()}
            busy={sync.isBusy()}
            pendingAction={sync.pendingAction()}
            onTestSelected={() => void sync.testSelected()}
            onRemoveSelected={() => void sync.removeSelected()}
            onDeactivateSelected={() => void sync.deactivateSelection()}
            onClearSelection={sync.clearSelection}
          />

          {/* Visually-hidden polite announcement of the visible result count (P2-b) */}
          <span class="model-sync-sr-only" role="status" aria-live="polite">
            {t("settings.section.modelSync.resultsAnnouncement", { count: filters.visibleModels().length })}
          </span>

          <Show when={models().length === 0 && sync.status() === "syncComplete"}>
            <p class="text-muted-foreground">{t("settings.section.modelSync.noModelsYet")}</p>
          </Show>

          <Show when={filters.visibleModels().length > 0}>
            <ModelSyncTable
              groups={filters.visibleGroups()}
              models={filters.visibleModels()}
              collapse={collapse}
              headerState={headerState()}
              busy={sync.isBusy()}
              isSelected={sync.isSelected}
              onToggleRow={sync.toggleRow}
              onToggleAll={() => sync.toggleRows(filters.visibleModels())}
              onOpenDetails={setDetailsRow}
              onTestModel={(model) => void sync.testSingleModel(model)}
              isProviderSelected={sync.isProviderSelected}
              onToggleProvider={sync.toggleProvider}
              isDeactivated={sync.isDeactivated}
              onToggleDeactivated={(model) => void sync.toggleModelDeactivated(model)}
              isRowActionPending={sync.isRowActionPending}
            />
          </Show>

          <ModelSyncEmptyProviders notes={sync.emptyProviders()} />

          <Show when={models().length > 0 && filters.visibleModels().length === 0}>
            <div class="settings-sync-status">
              <span class="text-muted-foreground">{t("settings.section.modelSync.noResults")}</span>
              <button
                class="selector-button selector-button-tertiary text-xs"
                title={t("settings.section.modelSync.clearAllFilters")}
                aria-label={t("settings.section.modelSync.clearAllFilters")}
                onClick={filters.clearFilters}
              >
                <FilterX class="w-3.5 h-3.5" />
              </button>
            </div>
          </Show>

          <Show when={sync.status() !== "syncComplete" && models().length === 0}>
            <p class="text-muted-foreground text-sm">{t("settings.section.modelSync.waitingForSync")}</p>
          </Show>
        </div>
      </div>

      {/* Test details dialog — opened by clicking a row's status badge. Keyed so
          it is rebuilt with the freshest row whenever a poll refresh updates it. */}
      <Show when={activeDetails()} keyed>
        {(row) => <ModelSyncDetailsDialog row={row} onClose={() => setDetailsRow(null)} />}
      </Show>
    </div>
  )
}
