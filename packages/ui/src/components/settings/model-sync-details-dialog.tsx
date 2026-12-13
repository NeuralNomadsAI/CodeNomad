import { For, type Component, type JSX } from "solid-js"

import { useI18n } from "../../lib/i18n"
import { statusKind, type SyncedModelRow } from "../../lib/model-sync/filter-models"
import { localRecommendations } from "../../lib/model-sync/recommendations"
import { testRequestFor } from "../../lib/model-sync/test-request"
import { ModelStatusBadge } from "./model-sync-status-badge"

// Display-status vocabulary (statusKind) -> label key.
const STATUS_LABEL_KEYS: Record<string, string> = {
  available: "settings.section.modelSync.status.available",
  free_tier: "settings.section.modelSync.status.freeTier",
  insufficient_funds: "settings.section.modelSync.status.insufficientFunds",
  error: "settings.section.modelSync.status.error",
  testing: "settings.section.modelSync.status.testing",
  unknown: "settings.section.modelSync.status.unknown",
  key: "settings.section.modelSync.status.needsKey",
  timeout: "settings.section.modelSync.status.notVerified",
  other: "settings.section.modelSync.status.notVerified",
}

// Render recommendation text; turn a bare URL into a link.
function renderRecommendation(rec: string): JSX.Element {
  const urlMatch = rec.match(/https?:\/\/\S+/)
  if (!urlMatch) return rec
  const url = urlMatch[0]
  const before = rec.slice(0, urlMatch.index)
  const after = rec.slice((urlMatch.index ?? 0) + url.length)
  return (
    <>
      {before}
      <a href={url} target="_blank" rel="noreferrer noopener">{url}</a>
      {after}
    </>
  )
}

export interface ModelSyncDetailsDialogProps {
  row: SyncedModelRow
  onClose: () => void
}

/** Test-details dialog: the model, its last status, the request sent, the result and what to do next. */
export const ModelSyncDetailsDialog: Component<ModelSyncDetailsDialogProps> = (props) => {
  const { t } = useI18n()
  const details = props.row
  const statusLabel = t(STATUS_LABEL_KEYS[statusKind(details)] ?? STATUS_LABEL_KEYS.unknown)

  return (
    <div class="model-sync-details-overlay" role="presentation" onClick={props.onClose}>
      <div
        class="model-sync-details-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={t("settings.section.modelSync.details.title")}
        onClick={(e: MouseEvent) => e.stopPropagation()}
      >
        <div class="model-sync-details-header">
          <h4>{t("settings.section.modelSync.details.title")}</h4>
          <button
            type="button"
            class="selector-button selector-button-tertiary text-xs"
            onClick={props.onClose}
            aria-label={t("settings.section.modelSync.details.close")}
          >
            ✕
          </button>
        </div>

        <div class="model-sync-details-body">
          <dl class="model-sync-details-grid">
            <dt>{t("settings.section.modelSync.provider")}</dt>
            <dd>{details.providerName} <span class="text-muted-foreground">({details.providerId})</span></dd>
            <dt>{t("settings.section.modelSync.modelName")}</dt>
            <dd>{details.modelName}</dd>
            <dt>{t("settings.section.modelSync.modelId")}</dt>
            <dd><code>{details.modelId}</code></dd>
            <dt>{t("settings.section.modelSync.status")}</dt>
            <dd>
              <ModelStatusBadge
                status={details.status}
                errorDetails={details.errorDetails}
                freeTier={details.freeTier}
              />{" "}
              <span class="text-muted-foreground">({statusLabel})</span>
            </dd>
            <dt>{t("settings.section.modelSync.lastTested")}</dt>
            <dd>
              {details.lastTested !== null && details.lastTested > 0
                ? new Date(details.lastTested).toLocaleString()
                : t("settings.section.modelSync.lastTested.never")}
            </dd>
          </dl>

          <h5 class="model-sync-details-heading">{t("settings.section.modelSync.details.testRequest")}</h5>
          <pre class="model-sync-details-pre">{JSON.stringify(testRequestFor(details), null, 2)}</pre>

          {details.errorDetails ? (
            <>
              <h5 class="model-sync-details-heading">{t("settings.section.modelSync.details.result")}</h5>
              <pre class="model-sync-details-pre model-sync-details-error">{details.errorDetails}</pre>

              <h5 class="model-sync-details-heading">{t("settings.section.modelSync.details.recommendations")}</h5>
              <ul class="model-sync-details-list">
                <For each={localRecommendations(details)}>{(rec) => <li>{renderRecommendation(rec)}</li>}</For>
              </ul>
            </>
          ) : details.status === "available" ? (
            <>
              <h5 class="model-sync-details-heading">{t("settings.section.modelSync.details.result")}</h5>
              <p class="text-sm" style={{ color: "var(--text-secondary)" }}>
                {t("settings.section.modelSync.details.resultAvailable")}
              </p>
            </>
          ) : (
            <p class="text-sm text-muted-foreground">{t("settings.section.modelSync.details.noResult")}</p>
          )}
        </div>
      </div>
    </div>
  )
}
