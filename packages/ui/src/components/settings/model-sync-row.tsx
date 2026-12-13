import { Button } from "@kobalte/core/button"
import { Show, type Component } from "solid-js"
import { Eye, EyeOff, FlaskConical, Loader2 } from "lucide-solid"

import { useI18n } from "../../lib/i18n"
import type { SyncedModelRow } from "../../lib/model-sync/filter-models"
import { CAPABILITY_META } from "./model-sync-capabilities"
import { ModelStatusBadge, ModelTypeBadge } from "./model-sync-status-badge"

export interface ModelSyncRowProps {
  model: SyncedModelRow
  selected: boolean
  busy: boolean
  /** Soft-disabled by the user (SCR-2026-12-08-002): badge + re-activate affordance. */
  deactivated: boolean
  /** This row's single-model test is in flight — the test icon spins. */
  testPending: boolean
  /** This row's activate/deactivate toggle is in flight — its icon spins. */
  togglePending: boolean
  onToggleSelected: () => void
  onOpenDetails: () => void
  onTest: () => void
  onToggleDeactivated: () => void
}

/** One model row: select checkbox, columns, status button (opens details), test button. */
export const ModelSyncRow: Component<ModelSyncRowProps> = (props) => {
  const { t } = useI18n()

  const capabilityIcons = () => {
    const enabled = CAPABILITY_META.filter((cap) => props.model.capabilities?.[cap.key])
    if (enabled.length === 0) return <span class="text-muted-foreground text-xs">—</span>
    return (
      <div class="flex items-center gap-1">
        {enabled.map((cap) => (
          <span class="relative" title={t(cap.labelKey)}>
            <cap.icon class="w-3.5 h-3.5 opacity-80 hover:opacity-100 transition-opacity" style={{ color: cap.color }} />
          </span>
        ))}
      </div>
    )
  }

  const isTesting = () => props.model.status === "testing"
  const lastTested = () => {
    const at = props.model.lastTested
    return at !== null && at > 0 ? new Date(at).toLocaleString() : t("settings.section.modelSync.lastTested.never")
  }

  return (
    <tr class="model-row" classList={{ "is-selected": props.selected, "is-deactivated": props.deactivated }}>
      <td class="model-sync-select-col">
        <input
          type="checkbox"
          class="model-sync-checkbox"
          aria-label={t("settings.section.modelSync.bulk.selectRow", { name: props.model.modelName })}
          checked={props.selected}
          disabled={props.busy}
          onChange={props.onToggleSelected}
        />
      </td>
      <td style={{ color: "var(--text-primary)" }}>{props.model.providerName}</td>
      <td style={{ color: "var(--text-secondary)" }}>{props.model.modelName}</td>
      <td style={{ color: "var(--text-secondary)" }}>{props.model.contextWindow}</td>
      <td>{capabilityIcons()}</td>
      <td>
        <div class="flex flex-col items-start gap-1">
          <button
            type="button"
            class="model-sync-status-cell"
            title={t("settings.section.modelSync.details.tooltip")}
            aria-label={t("settings.section.modelSync.details.tooltip")}
            onClick={props.onOpenDetails}
          >
            <ModelStatusBadge
              status={props.model.status}
              errorDetails={props.model.errorDetails}
              freeTier={props.model.freeTier}
            />
          </button>
          <Show when={props.deactivated}>
            <span class="flex items-center gap-1 px-2 py-0.5 rounded text-xs font-medium text-gray-400 bg-gray-400/10">
              <EyeOff class="w-3 h-3" />
              {t("settings.section.modelSync.status.deactivated")}
            </span>
          </Show>
        </div>
      </td>
      <td>
        <ModelTypeBadge providerName={props.model.providerName} type={props.model.type} />
      </td>
      <td style={{ color: "var(--text-muted)" }}>{lastTested()}</td>
      <td>
        <div class="flex items-center gap-1">
          <Button
            class="selector-button selector-button-tertiary text-xs"
            disabled={isTesting() || props.testPending}
            title={t("settings.section.modelSync.testModel.tooltip")}
            aria-label={isTesting() || props.testPending ? t("settings.section.modelSync.status.testing") : t("settings.section.modelSync.testModel")}
            onClick={props.onTest}
          >
            <Show when={isTesting() || props.testPending} fallback={<FlaskConical class="w-3.5 h-3.5" />}>
              <Loader2 class="w-3.5 h-3.5 animate-spin" />
            </Show>
          </Button>
          <Button
            class="selector-button selector-button-tertiary text-xs"
            disabled={props.busy || props.togglePending}
            title={t(props.deactivated ? "settings.section.modelSync.row.reactivateTooltip" : "settings.section.modelSync.row.deactivateTooltip")}
            aria-label={t(props.deactivated ? "settings.section.modelSync.row.reactivate" : "settings.section.modelSync.row.deactivate")}
            onClick={props.onToggleDeactivated}
          >
            <Show
              when={props.togglePending}
              fallback={
                <Show when={props.deactivated} fallback={<EyeOff class="w-3.5 h-3.5" />}>
                  <Eye class="w-3.5 h-3.5" />
                </Show>
              }
            >
              <Loader2 class="w-3.5 h-3.5 animate-spin" />
            </Show>
          </Button>
        </div>
      </td>
    </tr>
  )
}
