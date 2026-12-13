import { Button } from "@kobalte/core/button"
import type { Component } from "solid-js"
import { RefreshCw } from "lucide-solid"

import { useI18n } from "../../lib/i18n"
import type { SyncedModelRow } from "../../lib/model-sync/filter-models"
import { CAPABILITY_META } from "./model-sync-capabilities"
import { ModelStatusBadge, ModelTypeBadge } from "./model-sync-status-badge"

export interface ModelSyncRowProps {
  model: SyncedModelRow
  selected: boolean
  busy: boolean
  onToggleSelected: () => void
  onOpenDetails: () => void
  onTest: () => void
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
    <tr class="model-row" classList={{ "is-selected": props.selected }}>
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
      </td>
      <td>
        <ModelTypeBadge providerName={props.model.providerName} type={props.model.type} />
      </td>
      <td style={{ color: "var(--text-muted)" }}>{lastTested()}</td>
      <td>
        <Button
          class="selector-button selector-button-tertiary text-xs"
          disabled={isTesting()}
          title={t("settings.section.modelSync.testModel.tooltip")}
          onClick={props.onTest}
        >
          {isTesting() ? <span class="spinner spinner-tiny mr-1" /> : <RefreshCw class="w-3 h-3" />}
          {isTesting() ? t("settings.section.modelSync.status.testing") : t("settings.section.modelSync.testModel")}
        </Button>
      </td>
    </tr>
  )
}
