import { createSignal, onCleanup, Show, type Accessor, type ParentProps } from "solid-js"
import { useI18n } from "../../lib/i18n"
import { showConfirmDialog } from "../../stores/alerts"
import { serverSettings } from "../../stores/preferences"
import { OpenCodeSetupProgress } from "./opencode-setup-progress"
import { OpenCodeInstallationNotice } from "./opencode-installation-notice"
import type { OpenCodeUpdateStatus } from "../../../../server/src/api-types"
import { localOpenCodeSetup, type OpenCodeSetupController } from "../../stores/opencode-setup"

export function OpenCodeSetupPanel(props: ParentProps<{
  controller?: OpenCodeSetupController
  binary?: Accessor<string | undefined>
}> = {}) {
  const { t } = useI18n()
  const ctrl = () => props.controller ?? localOpenCodeSetup
  const currentBinary = () => (props.binary ? props.binary() : serverSettings().opencodeBinary)
  const status = () => ctrl().status()
  const busy = () => ctrl().busy()
  const setupError = () => ctrl().error()
  const checkError = () => ctrl().checkError()
  const checking = () => ctrl().checking()
  const action = () => ctrl().action()
  const feedback = () => ctrl().feedback()
  const installationError = () => ctrl().installationError()
  const connected = () => ctrl().isConnected()
  const [restartPending, setRestartPending] = createSignal(false)
  const [confirmPending, setConfirmPending] = createSignal(false)
  let disposed = false
  onCleanup(() => { disposed = true })
  // Restart performs its own fresh admission read. A passive focus refresh must
  // not disable the control between pointer-down and click.
  const actionPending = () => busy() || restartPending() || confirmPending()
  const disabled = () => actionPending() || checking()
  const restartForTroubleshooting = async () => {
    const target = ctrl()
    if (actionPending() || target.checkError() || !target.status()?.canRestart) return
    const binary = currentBinary()
    setRestartPending(true)
    try {
      const confirmed = await showConfirmDialog(t("settings.opencode.setup.restartDescription"), {
        title: t("settings.opencode.setup.restartTroubleshooting"), variant: "warning",
        confirmLabel: t("settings.opencode.setup.restartTroubleshooting"), cancelLabel: t("alertDialog.actions.cancel"),
      })
      if (!confirmed || disposed || ctrl() !== target || binary !== currentBinary() || target.busy()
        || target.checkError() || !target.status()?.canRestart) return
      await target.run("restart", { resumeWorkspace: false })
    } finally {
      if (!disposed) setRestartPending(false)
    }
  }
  const reload = async () => {
    const target = ctrl()
    if (disabled() || target.checkError() || !target.status()?.canReload) return
    const binary = currentBinary()
    setConfirmPending(true)
    try {
      const confirmed = await showConfirmDialog(t("settings.opencode.setup.reloadDescription"), {
        title: t("settings.opencode.setup.reload"), variant: "warning",
        confirmLabel: t("settings.opencode.setup.reload"), cancelLabel: t("alertDialog.actions.cancel"),
      })
      if (!confirmed || disposed || ctrl() !== target || binary !== currentBinary() || target.busy() || target.checking()
        || target.checkError() || !target.status()?.canReload) return
      await target.run("reload")
    } finally {
      if (!disposed) setConfirmPending(false)
    }
  }
  // Replacing OpenCode 1.x removes an npm package: always confirm it, and fence
  // the confirmation against a changed executable, status or concurrent action.
  const install = async () => {
    const target = ctrl()
    const legacy = target.status()?.legacyReplacement
    if (!legacy) return void target.run("install")
    if (disabled() || !target.status()?.canUpgrade) return
    const binary = currentBinary()
    setConfirmPending(true)
    try {
      const confirmed = await showConfirmDialog(t("settings.opencode.setup.legacy.confirm", legacy), {
        title: t("settings.opencode.setup.legacy.title", { version: legacy.version }), variant: "warning",
        confirmLabel: t("settings.opencode.setup.legacy.action", { version: legacy.version }), cancelLabel: t("alertDialog.actions.cancel"),
      })
      const current = target.status()
      if (!confirmed || disposed || ctrl() !== target || binary !== currentBinary() || target.busy() || target.checking()
        || !current?.canUpgrade || current.legacyReplacement?.path !== legacy.path) return
      // The server re-verifies this exact installation under its lock.
      await target.run("install", { replaceLegacy: { path: legacy.path, version: legacy.version } })
    } finally {
      if (!disposed) setConfirmPending(false)
    }
  }
  const installLabel = (data: OpenCodeUpdateStatus) => data.legacyReplacement
    ? t("settings.opencode.setup.legacy.action", { version: data.legacyReplacement.version })
    : data.foreignInstallation && data.installationSource !== "managed" ? t("settings.opencode.setup.foreign.install")
      : data.needsSharedInstallation ? t("settings.opencode.setup.sharedInstall")
        : data.state === "missing" ? t("settings.opencode.setup.install") : t("settings.opencode.update.action", { version: data.latestVersion ?? "" })
  const progress = () => checking() ? "settings.opencode.update.checking"
    : action() === "install" ? "settings.opencode.update.updating"
      : action() ? `settings.opencode.setup.progress.${action()}` : undefined
  return <><OpenCodeSetupProgress controller={ctrl()} /><div class="opencode-setup-panel" aria-busy={disabled()}>
    <Show when={status()} fallback={<p role="status">{t(progress() ?? (checkError() ? "settings.opencode.setup.serviceError" : "settings.opencode.update.checking"))}</p>}>
      {data => <>
        <Show when={!busy()}><p class="settings-toggle-title" role="status">{t(progress() ?? (checkError() ? "settings.opencode.setup.disconnected" : connected() ? "settings.opencode.setup.connected"
          : data().state === "ready" ? "settings.opencode.setup.disconnected" : `settings.opencode.setup.${data().state}`))}</p></Show>
        <div class="settings-info-grid">
          <div class="settings-info-row"><span>{t("settings.opencode.update.installed")}</span><span>{data().currentVersion ?? "—"}</span></div>
          <Show when={!data().daemonVersion || data().daemonVersion !== data().currentVersion}>
            <div class="settings-info-row"><span>{t("settings.opencode.setup.daemon")}</span><span>{data().daemonVersion ?? "—"}</span></div>
          </Show>
        </div>
        <Show when={data().installationSource === "managed"}>
          <p class="settings-toggle-caption">{t("settings.opencode.setup.source.managed")}</p>
        </Show>
        <Show when={!busy() && data().updateAvailable && data().latestVersion}>
          <p role="status">{t("settings.opencode.update.available", { version: data().latestVersion ?? "" })}</p>
        </Show>
        <Show when={data().target === "wsl"}><p class="settings-toggle-caption">{t("settings.opencode.setup.wsl")}</p></Show>
        <Show when={data().serviceState === "restart_required" || data().serviceState === "restart_available"}>
          <p role="status">{t(data().serviceState === "restart_required" ? "settings.opencode.setup.restartRequired" : "settings.opencode.setup.restartAvailable")}</p>
        </Show>
        <Show when={!checkError() && data().serviceState === "error"}><p role="alert">{t("settings.opencode.setup.serviceError")}</p></Show>
        <Show when={data().checkError}><p role="status">{t("settings.opencode.update.checkFailed")}</p></Show>
        <Show when={!data().canUpgrade && (data().updateAvailable || data().state === "missing" || data().state === "update_required" || data().serviceState === "incompatible")}>
          <p>{t("settings.opencode.setup.manual")}</p>
        </Show>
        <div class="settings-info-actions">
          <Show when={data().canUpgrade}><button type="button" class="selector-button selector-button-primary w-auto" disabled={disabled()} onClick={() => void install()}>
            {action() === "install" ? t("settings.opencode.update.updating") : installLabel(data())}
          </button></Show>
          <Show when={data().state === "ready" && !connected() && data().serviceState !== "restart_required" && data().serviceState !== "incompatible"}>
            <button type="button" class="selector-button selector-button-secondary w-auto" disabled={disabled()} onClick={() => void ctrl().run("start")}>{t("settings.opencode.setup.connect")}</button>
          </Show>
          <Show when={connected() && ctrl().canContinue()}>
            <button type="button" class="selector-button selector-button-secondary w-auto" disabled={disabled()} onClick={() => void ctrl().continueSetup()}>{t("settings.opencode.setup.continue")}</button>
          </Show>
          <Show when={data().canRestart && (data().serviceState === "restart_required" || data().serviceState === "restart_available")}><button type="button" class="selector-button selector-button-primary w-auto" disabled={actionPending() || checkError()} onClick={() => void ctrl().run("restart")}>{t("settings.opencode.setup.restart")}</button></Show>
        </div>
        <Show when={data().canUpgrade && (data().state === "missing" || data().needsSharedInstallation)}>
          <p class="settings-toggle-caption">{t("settings.opencode.setup.sharedInstallDescription")}</p>
        </Show>
        <OpenCodeInstallationNotice status={data()} />
      </>}
    </Show>
    <Show when={checkError()}><p class="settings-error-message" role="alert">{t("settings.opencode.setup.serviceError")}</p></Show>
    <Show when={setupError()}><p class="settings-error-message" role="alert">{t(installationError() ? `settings.opencode.setup.${installationError()}` : "settings.opencode.setup.actionFailed")}</p></Show>
    <Show when={feedback()}><p role="status">{t(`settings.opencode.setup.${feedback()}`)}</p></Show>
    <div class="settings-info-actions"><button type="button" class="selector-button selector-button-secondary w-auto" disabled={disabled()} onClick={() => void ctrl().refresh(false, true)}>
      {t(checking() ? "settings.opencode.update.checking" : "settings.opencode.setup.check")}
    </button></div>
    {props.children}
    <Show when={status()}>
      {data => <>
        <details class="settings-disclosure">
          <summary>{t("settings.opencode.setup.diagnostics")}</summary>
          <div class="settings-info-grid">
            <div class="settings-info-row"><span>{t("settings.opencode.setup.minimum")}</span><span>{data().minimumVersion}</span></div>
            <Show when={data().recommendedVersion !== data().minimumVersion}>
              <div class="settings-info-row"><span>{t("settings.opencode.setup.recommended")}</span><span>{data().recommendedVersion}</span></div>
            </Show>
          </div>
          <Show when={data().incompatibilityReason && data().incompatibilityReason !== "native_contract"}>
            <p role="alert">{t(`settings.opencode.setup.${data().incompatibilityReason}`)}</p>
          </Show>
        </details>
        <details class="settings-disclosure">
          <summary>{t("settings.opencode.setup.troubleshooting")}</summary>
          <div class="settings-info-actions"><button type="button" class="selector-button selector-button-secondary w-auto" disabled={actionPending() || checkError() || !data().canRestart} onClick={() => void restartForTroubleshooting()}>{t("settings.opencode.setup.restartTroubleshooting")}</button></div>
          <Show when={data().canReload}>
            <div class="settings-info-actions"><button type="button" class="selector-button selector-button-secondary w-auto" disabled={disabled() || checkError()} onClick={() => void reload()}>{t("settings.opencode.setup.reload")}</button></div>
          </Show>
        </details>
      </>}
    </Show>
  </div></>
}
