import { Button } from "@kobalte/core/button"
import { Show, type Component } from "solid-js"
import { Eraser, FlaskConical, Loader2, RefreshCw } from "lucide-solid"

import { useI18n } from "../../lib/i18n"
import type { ModelSyncPendingAction, ModelSyncStatus } from "./model-sync-controller"

export interface ModelSyncSyncCardProps {
  status: ModelSyncStatus
  /** The in-flight action, if any — its icon button spins. */
  pendingAction: ModelSyncPendingAction
  lastSync: number | null
  error: string | null
  testSummary: string | null
  onSync: () => void
  onTestAll: () => void
  onClearCache: () => void
}

/** "Sync / Test / Clear cache" card with the progress, summary and error line. */
export const ModelSyncSyncCard: Component<ModelSyncSyncCardProps> = (props) => {
  const { t } = useI18n()
  return (
    <div class="settings-card">
      <div class="settings-card-header">
        <div class="settings-card-heading-with-icon">
          <RefreshCw class="settings-card-heading-icon" />
          <div>
            <h3 class="settings-card-title">{t("settings.section.modelSync.title")}</h3>
            <p class="settings-card-subtitle">{t("settings.section.modelSync.subtitle")}</p>
          </div>
        </div>
      </div>

      <div class="settings-card-content">
        <div class="settings-action-bar">
          <Button
            class="selector-button selector-button-primary"
            disabled={props.status === "syncing"}
            title={t("settings.section.modelSync.syncButton")}
            aria-label={t("settings.section.modelSync.syncButton")}
            onClick={props.onSync}
          >
            <Show when={props.pendingAction === "sync"} fallback={<RefreshCw class="w-4 h-4" />}>
              <Loader2 class="w-4 h-4 animate-spin" />
            </Show>
          </Button>

          <Button
            class="selector-button selector-button-secondary"
            disabled={props.status !== "idle"}
            title={t("settings.section.modelSync.testModelsButton")}
            aria-label={t("settings.section.modelSync.testModelsButton")}
            onClick={props.onTestAll}
          >
            <Show when={props.pendingAction === "testAll"} fallback={<FlaskConical class="w-4 h-4" />}>
              <Loader2 class="w-4 h-4 animate-spin" />
            </Show>
          </Button>

          <Button
            class="selector-button selector-button-secondary"
            disabled={props.status !== "idle"}
            title={t("settings.section.modelSync.clearCacheButton")}
            aria-label={t("settings.section.modelSync.clearCacheButton")}
            onClick={props.onClearCache}
          >
            <Show when={props.pendingAction === "clear"} fallback={<Eraser class="w-4 h-4" />}>
              <Loader2 class="w-4 h-4 animate-spin" />
            </Show>
          </Button>
        </div>

        {props.status === "idle" && props.testSummary && (
          <div class="settings-sync-status">
            <span>{props.testSummary}</span>
          </div>
        )}

        {props.status === "idle" && props.error && (
          <div class="settings-sync-status">
            <span class="text-error">{props.error}</span>
          </div>
        )}

        {props.status !== "idle" && (
          <div class="settings-sync-status">
            {props.status === "syncing" && <span>{t("settings.section.modelSync.syncing")}</span>}
            {props.status === "syncComplete" && (
              <span>
                {t("settings.section.modelSync.syncComplete")} {new Date(props.lastSync!).toLocaleTimeString()}
              </span>
            )}
            {props.status === "syncError" && (
              <span class="text-error">
                {t("settings.section.modelSync.syncError")}: {props.error}
              </span>
            )}
          </div>
        )}
      </div>
    </div>
  )
}
