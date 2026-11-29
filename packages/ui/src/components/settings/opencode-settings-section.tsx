import { Select } from "@kobalte/core/select"
import { Show, createEffect, createMemo, createSignal, onCleanup, untrack, type Component } from "solid-js"
import { ChevronDown } from "lucide-solid"
import { preferencesForBackend, useConfig, type ServerLogLevel } from "../../stores/preferences"
import { useI18n } from "../../lib/i18n"
import { backends, type BackendId } from "../../lib/backend-client"
import { backendEvents } from "../../lib/backend-events"
import { LOCAL_BACKEND_ID } from "../../lib/backend-identity"
import { serverDisplayName } from "../../lib/codenomad-link"
import { serversUsable } from "../../lib/server-meta"
import { backendRegistry } from "../../stores/remote-backends"
import { createOpenCodeSetupController, localOpenCodeSetup, type OpenCodeSetupController } from "../../stores/opencode-setup"
import { OpenCodeUpdateCard } from "./opencode-update-card"
import { OpenCodeExecutableCard } from "./opencode-executable-card"
import { OpenCodeLoginStartCard } from "./opencode-login-start-card"
import { OpenCodeLogsAction } from "./opencode-logs-action"

type LogLevelOption = { value: ServerLogLevel; label: string }
type ServerOption = { value: BackendId; label: string }

export const OpenCodeSettingsSection: Component = () => {
  const { t } = useI18n()
  const hostConfig = useConfig()
  const remoteServers = createMemo(() =>
    hostConfig.preferences().multiBackend === true && serversUsable() ? hostConfig.remoteServers() : [],
  )
  const [selectedBackendId, setSelectedBackendId] = createSignal<BackendId>(LOCAL_BACKEND_ID)
  const serverOptions = createMemo<ServerOption[]>(() => [
    { value: LOCAL_BACKEND_ID, label: t("folderSelection.browseMenu.thisComputer") },
    ...remoteServers().map((server) => ({ value: server.id, label: serverDisplayName(server, remoteServers()) })),
  ])
  const selectedServerOption = createMemo(
    () => serverOptions().find((option) => option.value === selectedBackendId()) ?? serverOptions()[0],
  )
  const isLocal = () => selectedBackendId() === LOCAL_BACKEND_ID

  createEffect(() => {
    const id = selectedBackendId()
    if (id !== LOCAL_BACKEND_ID && !remoteServers().some((server) => server.id === id)) {
      setSelectedBackendId(LOCAL_BACKEND_ID)
    }
  })

  createEffect(() => {
    const id = selectedBackendId()
    if (id === LOCAL_BACKEND_ID) return
    void backendRegistry.ensure(id)
  })

  const admissionState = () => (isLocal() ? "compatible" : backendRegistry.state(selectedBackendId()))
  const remoteClient = createMemo(() => {
    if (isLocal()) return undefined
    const id = selectedBackendId()
    if (backendRegistry.state(id) !== "compatible") return undefined
    const signal = backendEvents.signal(id)
    if (!signal || signal.aborted) return undefined
    return backends.get(id)
  })

  const [remoteSetup, setRemoteSetup] = createSignal<OpenCodeSetupController>()
  createEffect(() => {
    const client = remoteClient()
    if (!client) {
      setRemoteSetup(undefined)
      return
    }
    const id = client.id
    const signal = backendEvents.signal(id)
    const config = preferencesForBackend(id)
    void config.ensureLoaded().catch(() => undefined)
    const controller = createOpenCodeSetupController(() => {
      const active = backends.get(id)
      if (active !== client || signal?.aborted || backendEvents.signal(id) !== signal) return undefined
      return active.api
    })
    setRemoteSetup(controller)
    let initialized = false
    let previousBinary: string | undefined
    createEffect(() => {
      const loaded = config.isLoaded()
      const binary = config.serverSettings().opencodeBinary
      if (!loaded) return
      if (!initialized) {
        initialized = true
        previousBinary = binary
        return
      }
      if (binary !== previousBinary) {
        previousBinary = binary
        untrack(() => controller.invalidate())
      }
    })
    onCleanup(() => {
      controller.dispose()
      setRemoteSetup((current) => (current === controller ? undefined : current))
    })
  })

  const activeConfig = () => (isLocal() ? hostConfig : preferencesForBackend(selectedBackendId()))
  const activeController = () => (isLocal() ? localOpenCodeSetup : remoteSetup())
  const ready = () => isLocal() || Boolean(remoteSetup())

  const retryRemote = () => {
    const id = selectedBackendId()
    if (id === LOCAL_BACKEND_ID) return
    backendRegistry.detach(id)
    void backendRegistry.ensure(id)
  }

  const remoteStatusMessage = () => {
    const state = admissionState()
    if (state === "refused") return t("remoteRestore.refused")
    if (state === "unauthorized") return t("authRecovery.title")
    if (state === "unreachable") return t("remoteRestore.unreachable")
    return t("remoteRestore.admitting")
  }
  const remoteErrorState = () => admissionState() === "refused" || admissionState() === "unauthorized" || admissionState() === "unreachable"
  const canRetryRemote = () => admissionState() === "unauthorized" || admissionState() === "unreachable"

  const logLevelOptions = createMemo<LogLevelOption[]>(() => [
    { value: "DEBUG", label: t("settings.opencode.logLevel.option.debug") },
    { value: "INFO", label: t("settings.opencode.logLevel.option.info") },
    { value: "WARN", label: t("settings.opencode.logLevel.option.warn") },
    { value: "ERROR", label: t("settings.opencode.logLevel.option.error") },
  ])
  const selectedLogLevel = createMemo(
    () => logLevelOptions().find((option) => option.value === hostConfig.serverSettings().logLevel) ?? logLevelOptions()[0],
  )

  return (
    <div class="settings-section-stack">
      <Show when={remoteServers().length > 0}>
        <div class="settings-card">
          <div class="settings-card-body">
            <div class="settings-toggle-row settings-toggle-row-compact">
              <h3 class="settings-card-title">{t("settings.opencode.server.title")}</h3>
              <Select<ServerOption>
                value={selectedServerOption()}
                onChange={(option) => option && setSelectedBackendId(option.value)}
                options={serverOptions()}
                optionValue="value"
                optionTextValue="label"
                itemComponent={(itemProps) => (
                  <Select.Item item={itemProps.item} class="selector-option">
                    <Select.ItemLabel class="selector-option-label">{itemProps.item.rawValue.label}</Select.ItemLabel>
                  </Select.Item>
                )}
              >
                <Select.Trigger class="selector-trigger" aria-label={t("settings.opencode.server.title")}>
                  <div class="flex-1 min-w-0">
                    <Select.Value<ServerOption>>
                      {(state) => <span class="selector-trigger-primary selector-trigger-primary--align-left">{state.selectedOption()?.label}</span>}
                    </Select.Value>
                  </div>
                  <Select.Icon class="selector-trigger-icon"><ChevronDown class="w-3 h-3" /></Select.Icon>
                </Select.Trigger>
                <Select.Portal>
                  <Select.Content class="selector-popover"><Select.Listbox class="selector-listbox" /></Select.Content>
                </Select.Portal>
              </Select>
            </div>
          </div>
        </div>
      </Show>

      <Show
        when={ready()}
        fallback={
          <div class="settings-card">
            <div class="settings-card-body">
              <p class={remoteErrorState() ? "settings-error-message" : undefined} role={remoteErrorState() ? "alert" : "status"}>
                {remoteStatusMessage()}
              </p>
              <Show when={canRetryRemote()}>
                <div class="settings-info-actions">
                  <button type="button" class="selector-button selector-button-secondary w-auto" onClick={retryRemote}>
                    {t("settings.opencode.update.retry")}
                  </button>
                </div>
              </Show>
            </div>
          </div>
        }
      >
        <OpenCodeUpdateCard
          controller={activeController()}
          binary={() => activeConfig().serverSettings().opencodeBinary}
        />
        <Show when={isLocal()}>
          <OpenCodeExecutableCard />
        </Show>
        <OpenCodeLoginStartCard backendId={selectedBackendId()} />

        <Show when={isLocal()}>
          <div class="settings-card">
            <div class="settings-card-body">
              <div class="settings-toggle-row settings-toggle-row-compact">
                <h3 class="settings-card-title">{t("settings.opencode.logLevel.title")}</h3>
                <Select<LogLevelOption>
                  value={selectedLogLevel()}
                  onChange={(option) => option && hostConfig.updateLogLevel(option.value)}
                  options={logLevelOptions()}
                  optionValue="value"
                  optionTextValue="label"
                  itemComponent={(itemProps) => (
                    <Select.Item item={itemProps.item} class="selector-option">
                      <Select.ItemLabel class="selector-option-label">{itemProps.item.rawValue.label}</Select.ItemLabel>
                    </Select.Item>
                  )}
                >
                  <Select.Trigger class="selector-trigger" aria-label={t("settings.opencode.logLevel.title")}>
                    <div class="flex-1 min-w-0">
                      <Select.Value<LogLevelOption>>
                        {(state) => <span class="selector-trigger-primary selector-trigger-primary--align-left">{state.selectedOption()?.label}</span>}
                      </Select.Value>
                    </div>
                    <Select.Icon class="selector-trigger-icon"><ChevronDown class="w-3 h-3" /></Select.Icon>
                  </Select.Trigger>
                  <Select.Portal>
                    <Select.Content class="selector-popover"><Select.Listbox class="selector-listbox" /></Select.Content>
                  </Select.Portal>
                </Select>
              </div>
              <OpenCodeLogsAction />
            </div>
          </div>
        </Show>
      </Show>
    </div>
  )
}
