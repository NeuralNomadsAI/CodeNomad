import { For, Show, createEffect, type Component } from "solid-js"
import { ChevronDown, ChevronRight, ChevronsDownUp, ChevronsUpDown } from "lucide-solid"

import { useI18n } from "../../lib/i18n"
import type { ProviderGroup, SyncedModelRow } from "../../lib/model-sync/filter-models"
import type { ModelSyncRowPendingAction } from "./model-sync-controller"
import type { GroupCollapse } from "./model-sync-group-collapse"
import { ModelSyncRow } from "./model-sync-row"

const COLUMN_LABEL_KEYS = [
  "settings.section.modelSync.provider",
  "settings.section.modelSync.modelName",
  "settings.section.modelSync.contextWindow",
  "settings.section.modelSync.capabilities",
  "settings.section.modelSync.status",
  "settings.section.modelSync.type",
  "settings.section.modelSync.lastTested",
  "settings.section.modelSync.actions",
] as const
// select checkbox + data columns
const COLUMN_COUNT = COLUMN_LABEL_KEYS.length + 1

export interface ModelSyncTableProps {
  groups: ProviderGroup[]
  /** Flat list of the rows in `groups` (what the header checkbox acts on). */
  models: SyncedModelRow[]
  collapse: GroupCollapse
  /** "none" | "some" | "all" over `models` — header checkbox state. */
  headerState: "none" | "some" | "all"
  busy: boolean
  isSelected: (model: SyncedModelRow) => boolean
  onToggleRow: (model: SyncedModelRow) => void
  onToggleAll: () => void
  onOpenDetails: (model: SyncedModelRow) => void
  onTestModel: (model: SyncedModelRow) => void
  /** Provider scoping (SCR-2026-12-08-002, D-2): header checkbox state/toggle. */
  isProviderSelected: (providerId: string) => boolean
  onToggleProvider: (providerId: string) => void
  /** Soft-disable state/toggle per row (SCR-2026-12-08-002, D-1). */
  isDeactivated: (model: SyncedModelRow) => boolean
  onToggleDeactivated: (model: SyncedModelRow) => void
  /** Which row action (test/toggle) is currently running on a row, if any. */
  isRowActionPending: (model: SyncedModelRow, action: ModelSyncRowPendingAction) => boolean
}

/** Model Status table: provider groups (collapsible) of selectable model rows. */
export const ModelSyncTable: Component<ModelSyncTableProps> = (props) => {
  const { t } = useI18n()
  const modelCount = (count: number) =>
    t(count === 1 ? "settings.section.modelSync.group.count.one" : "settings.section.modelSync.group.count.other", { count })

  return (
    <>
      <Show when={props.groups.length > 1}>
        <div class="model-sync-groups-toolbar">
          <button
            type="button"
            class="selector-button selector-button-tertiary text-xs model-sync-groups-toggle-all"
            title={t(props.collapse.allCollapsed() ? "settings.section.modelSync.group.expandAll" : "settings.section.modelSync.group.collapseAll")}
            aria-label={t(props.collapse.allCollapsed() ? "settings.section.modelSync.group.expandAll" : "settings.section.modelSync.group.collapseAll")}
            onClick={props.collapse.toggleAll}
          >
            <Show when={props.collapse.allCollapsed()} fallback={<ChevronsDownUp class="w-3.5 h-3.5" />}>
              <ChevronsUpDown class="w-3.5 h-3.5" />
            </Show>
          </button>
        </div>
      </Show>

      <div class="model-sync-table-scroll">
        <table class="model-sync-table">
          <thead>
            <tr>
              <th class="model-sync-select-col">
                <input
                  type="checkbox"
                  class="model-sync-checkbox"
                  aria-label={t("settings.section.modelSync.bulk.selectAll")}
                  title={t("settings.section.modelSync.bulk.selectAll")}
                  checked={props.headerState === "all"}
                  ref={(el: HTMLInputElement) => {
                    // `indeterminate` is a DOM property only (no attribute)
                    createEffect(() => {
                      el.indeterminate = props.headerState === "some"
                    })
                  }}
                  disabled={props.busy}
                  onChange={props.onToggleAll}
                />
              </th>
              <For each={COLUMN_LABEL_KEYS}>
                {(key) => <th style={{ color: "var(--text-muted)" }}>{t(key)}</th>}
              </For>
            </tr>
          </thead>
          <tbody>
            <For each={props.groups}>
              {(group: ProviderGroup) => (
                <>
                  <tr class="provider-group">
                    <td colSpan={COLUMN_COUNT} class="provider-header">
                      <input
                        type="checkbox"
                        class="model-sync-checkbox"
                        aria-label={t("settings.section.modelSync.provider.selectProvider", { provider: group.providerName })}
                        title={t("settings.section.modelSync.provider.selectProvider", { provider: group.providerName })}
                        checked={props.isProviderSelected(group.providerId)}
                        disabled={props.busy}
                        onChange={() => props.onToggleProvider(group.providerId)}
                      />
                      <button
                        type="button"
                        class="model-sync-group-toggle"
                        aria-expanded={!props.collapse.isCollapsed(group.providerId)}
                        aria-label={t(
                          props.collapse.isCollapsed(group.providerId)
                            ? "settings.section.modelSync.group.expand"
                            : "settings.section.modelSync.group.collapse",
                          { provider: group.providerName },
                        )}
                        onClick={() => props.collapse.toggle(group.providerId)}
                      >
                        <Show when={props.collapse.isCollapsed(group.providerId)} fallback={<ChevronDown class="w-4 h-4" />}>
                          <ChevronRight class="w-4 h-4" />
                        </Show>
                        <span class="model-sync-group-name">{group.providerName}</span>
                        <span class="model-sync-group-count">{modelCount(group.models.length)}</span>
                      </button>
                    </td>
                  </tr>
                  <Show when={!props.collapse.isCollapsed(group.providerId)}>
                    <For each={group.models}>
                      {(model: SyncedModelRow) => (
                        <ModelSyncRow
                          model={model}
                          selected={props.isSelected(model)}
                          busy={props.busy}
                          deactivated={props.isDeactivated(model)}
                          testPending={props.isRowActionPending(model, "test")}
                          togglePending={props.isRowActionPending(model, "toggle")}
                          onToggleSelected={() => props.onToggleRow(model)}
                          onOpenDetails={() => props.onOpenDetails(model)}
                          onTest={() => props.onTestModel(model)}
                          onToggleDeactivated={() => props.onToggleDeactivated(model)}
                        />
                      )}
                    </For>
                  </Show>
                </>
              )}
            </For>
          </tbody>
        </table>
      </div>
    </>
  )
}
