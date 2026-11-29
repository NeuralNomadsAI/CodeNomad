import { Show, createEffect, createSignal, createUniqueId, onCleanup, untrack } from "solid-js"
import type { LoginStartResponse } from "../../../../server/src/api-types"
import { useI18n } from "../../lib/i18n"
import { serverApi } from "../../lib/api-client"
import { backends, type BackendId } from "../../lib/backend-client"
import { LOCAL_BACKEND_ID } from "../../lib/backend-identity"
import { backendEvents as serverEvents } from "../../lib/server-events"
import { HttpResponseError } from "../../lib/retryable-file-search"
import { SettingsInfoTip } from "./settings-info-tip"
import { SettingsSwitch } from "./settings-switch"
import { useSettingsRowTarget } from "./settings-row-target"

type Failure = "read" | "failed" | "unsupported-binary"
const states: LoginStartResponse["state"][] = ["on", "off", "unavailable"]
const checked = (value: LoginStartResponse) => {
  if (!value || !states.includes(value.state)) throw new Error("Invalid login start state")
  return value
}

/** Settings → OpenCode: the OS starts the OpenCode service at login. Stable row
 * anchor: `#opencode-login-start`. Reads on mount and reconnect; the latest
 * request wins and a change disables the switch until the server confirms it. */
export function OpenCodeLoginStartCard(props: { backendId?: BackendId } = {}) {
  const { t } = useI18n()
  const titleID = createUniqueId()
  const targetBackendId = () => props.backendId ?? LOCAL_BACKEND_ID
  const apiFor = (id: BackendId) => (id === LOCAL_BACKEND_ID ? serverApi : backends.get(id)?.api)
  const [status, setStatus] = createSignal<LoginStartResponse>()
  const [busy, setBusy] = createSignal(false)
  const [failure, setFailure] = createSignal<Failure>()
  let sequence = 0, disposed = false
  onCleanup(() => { disposed = true })
  const load = async (id = targetBackendId()) => {
    const request = ++sequence
    try {
      const api = apiFor(id)
      if (!api) throw new Error("Backend unavailable")
      const next = checked(await api.getOpenCodeLoginStart())
      if (!disposed && request === sequence && id === targetBackendId()) { setStatus(next); setFailure(undefined) }
    } catch { if (!disposed && request === sequence && id === targetBackendId()) setFailure("read") }
  }
  const change = async (enabled: boolean) => {
    if (busy()) return
    const id = targetBackendId()
    const request = ++sequence
    setBusy(true); setFailure(undefined)
    try {
      const api = apiFor(id)
      if (!api) throw new Error("Backend unavailable")
      const next = checked(await api.setOpenCodeLoginStart({ enabled }))
      if (!disposed && request === sequence && id === targetBackendId()) setStatus(next)
    } catch (error) {
      if (disposed || id !== targetBackendId()) return
      const code = error instanceof HttpResponseError ? (error.body as { error?: unknown } | undefined)?.error : undefined
      // Show what the OS actually has after a refused change, with the cause; an
      // unreadable state keeps its own error and Try again.
      await load(id)
      if (!disposed && id === targetBackendId() && failure() !== "read") setFailure(code === "login-start-unsupported-binary" ? "unsupported-binary" : "failed")
    } finally { if (!disposed && id === targetBackendId()) setBusy(false) }
  }
  createEffect(() => {
    const id = targetBackendId()
    sequence++
    setStatus(undefined)
    setFailure(undefined)
    setBusy(false)
    const reconnect = id === LOCAL_BACKEND_ID
      ? serverEvents.forInstance(() => undefined).onOpen(() => void load(id))
      : backends.get(id)?.events.onOpen(() => void load(id))
    onCleanup(() => { reconnect?.() })
    untrack(() => { void load(id) })
  })
  const unavailable = () => status()?.state === "unavailable"
  const [card, setCard] = createSignal<HTMLElement>()
  useSettingsRowTarget("opencode-login-start", card, () => !!status() || !!failure())
  return <section ref={setCard} id="opencode-login-start" class="settings-card" aria-labelledby={titleID} tabindex="-1">
    <div class="settings-card-header">
      <h3 id={titleID} class="settings-card-title">{t("settings.loginStart.title")}<SettingsInfoTip text={t("settings.loginStart.info")} help={{ page: "opencode", anchor: "login-start" }} /></h3>
      <SettingsSwitch label={t("settings.loginStart.title")} checked={status()?.state === "on"}
        disabled={busy() || !status() || unavailable()} onChange={enabled => void change(enabled)} />
    </div>
    <Show when={unavailable() || failure()}>
      <div class="settings-card-body">
        <Show when={unavailable()}><p class="settings-toggle-caption">{t("settings.loginStart.unavailable")}</p></Show>
        <Show when={failure()}>{code => <div role="alert" class="settings-info-actions">
          <span class="settings-toggle-caption">{t(`settings.loginStart.error.${code()}`)}</span>
          <Show when={code() === "read"}>
            <button type="button" class="window-action" onClick={() => void load()}>{t("settings.loginStart.retry")}</button>
          </Show>
        </div>}</Show>
      </div>
    </Show>
  </section>
}
