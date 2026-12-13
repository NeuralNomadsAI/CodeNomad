import { Show, createSignal, type Component } from "solid-js"
import { EyeOff, FlaskConical, Loader2, Trash2, X } from "lucide-solid"

import { useI18n } from "../../lib/i18n"
import type { ModelSyncPendingAction } from "./model-sync-controller"

export interface ModelSyncBulkBarProps {
  /** Number of selected rows (across all filters). */
  selectedCount: number
  /** Number of selected rows hidden by the current filters. */
  hiddenSelectedCount: number
  /** True while a sync/test/remove/deactivate is running — actions disabled. */
  busy: boolean
  /** The in-flight bulk action, if any — its icon button spins. */
  pendingAction: ModelSyncPendingAction
  onTestSelected: () => void
  onRemoveSelected: () => void
  /** Soft-disable the selection + checked providers' models (SCR-2026-12-08-002). */
  onDeactivateSelected: () => void
  onClearSelection: () => void
}

type ConfirmKind = "none" | "remove" | "deactivate"

/**
 * Action bar shown while at least one model row is selected: test the
 * selection, soft-disable it or remove it from the model list. Icon-only
 * buttons (label = tooltip/aria-label); the running action swaps to a
 * spinning loader. Both destructive-ish actions confirm inline (C-2)
 * because both are persisted: removal is for good, deactivation hides
 * until re-activated.
 */
export const ModelSyncBulkBar: Component<ModelSyncBulkBarProps> = (props) => {
  const { t } = useI18n()
  const [confirmKind, setConfirmKind] = createSignal<ConfirmKind>("none")

  const cancel = () => setConfirmKind("none")
  const confirmLabel = () =>
    confirmKind() === "deactivate"
      ? t("settings.section.modelSync.bulk.confirmDeactivateTitle")
      : t("settings.section.modelSync.bulk.confirmTitle")
  const confirmText = () =>
    confirmKind() === "deactivate"
      ? t("settings.section.modelSync.bulk.confirmDeactivate", { count: props.selectedCount })
      : t("settings.section.modelSync.bulk.confirm", { count: props.selectedCount })

  return (
    <Show when={props.selectedCount > 0}>
      <div class="model-sync-bulk-bar" role="region" aria-label={t("settings.section.modelSync.bulk.region")}>
        <span class="model-sync-bulk-count" role="status" aria-live="polite">
          {t("settings.section.modelSync.bulk.selected", { count: props.selectedCount })}
          <Show when={props.hiddenSelectedCount > 0}>
            {" "}
            <span class="text-muted-foreground">
              {t("settings.section.modelSync.bulk.hidden", { count: props.hiddenSelectedCount })}
            </span>
          </Show>
        </span>

        <Show
          when={confirmKind() !== "none"}
          fallback={
            <div class="model-sync-bulk-actions">
              <button
                type="button"
                class="selector-button selector-button-secondary model-sync-bulk-button"
                disabled={props.busy}
                title={t("settings.section.modelSync.bulk.test")}
                aria-label={t("settings.section.modelSync.bulk.test")}
                onClick={props.onTestSelected}
              >
                <Show when={props.pendingAction === "test"} fallback={<FlaskConical class="w-3.5 h-3.5" />}>
                  <Loader2 class="w-3.5 h-3.5 animate-spin" />
                </Show>
              </button>
              <button
                type="button"
                class="selector-button selector-button-secondary model-sync-bulk-button"
                disabled={props.busy}
                title={t("settings.section.modelSync.bulk.deactivate")}
                aria-label={t("settings.section.modelSync.bulk.deactivate")}
                onClick={() => setConfirmKind("deactivate")}
              >
                <Show when={props.pendingAction === "deactivate"} fallback={<EyeOff class="w-3.5 h-3.5" />}>
                  <Loader2 class="w-3.5 h-3.5 animate-spin" />
                </Show>
              </button>
              <button
                type="button"
                class="selector-button selector-button-secondary model-sync-bulk-button model-sync-bulk-danger"
                disabled={props.busy}
                title={t("settings.section.modelSync.bulk.remove")}
                aria-label={t("settings.section.modelSync.bulk.remove")}
                onClick={() => setConfirmKind("remove")}
              >
                <Show when={props.pendingAction === "remove"} fallback={<Trash2 class="w-3.5 h-3.5" />}>
                  <Loader2 class="w-3.5 h-3.5 animate-spin" />
                </Show>
              </button>
              <button
                type="button"
                class="selector-button selector-button-tertiary model-sync-bulk-button"
                title={t("settings.section.modelSync.bulk.clear")}
                aria-label={t("settings.section.modelSync.bulk.clear")}
                onClick={props.onClearSelection}
              >
                <X class="w-3.5 h-3.5" />
              </button>
            </div>
          }
        >
          <div class="model-sync-bulk-confirm" role="alertdialog" aria-label={confirmLabel()}>
            <span>{confirmText()}</span>
            <Show
              when={confirmKind() === "deactivate"}
              fallback={
                <button
                  type="button"
                  class="selector-button selector-button-secondary model-sync-bulk-button model-sync-bulk-danger"
                  disabled={props.busy}
                  title={t("settings.section.modelSync.bulk.confirmRemove")}
                  aria-label={t("settings.section.modelSync.bulk.confirmRemove")}
                  onClick={() => {
                    cancel()
                    props.onRemoveSelected()
                  }}
                >
                  <Trash2 class="w-3.5 h-3.5" />
                </button>
              }
            >
              <button
                type="button"
                class="selector-button selector-button-secondary model-sync-bulk-button"
                disabled={props.busy}
                title={t("settings.section.modelSync.bulk.confirmDeactivateGo")}
                aria-label={t("settings.section.modelSync.bulk.confirmDeactivateGo")}
                onClick={() => {
                  cancel()
                  props.onDeactivateSelected()
                }}
              >
                <EyeOff class="w-3.5 h-3.5" />
              </button>
            </Show>
            <button
              type="button"
              class="selector-button selector-button-tertiary model-sync-bulk-button"
              title={t("settings.section.modelSync.bulk.cancel")}
              aria-label={t("settings.section.modelSync.bulk.cancel")}
              onClick={cancel}
            >
              <X class="w-3.5 h-3.5" />
            </button>
          </div>
        </Show>
      </div>
    </Show>
  )
}
