import { Show, createEffect, createSignal, createUniqueId, onCleanup } from "solid-js"
import type { ShellInfo } from "@opencode/client"
import { Copy, RefreshCw } from "lucide-solid"

import { createAnsiStreamRenderer, hasAnsi } from "../lib/ansi"
import { useI18n } from "../lib/i18n"
import { captureBackendOperation } from "../lib/backend-operation"
import { appendShellOutput } from "../stores/shell-store"
import { shellStore } from "../stores/shells"
import { OutputWindow } from "./output-window"

interface ShellOutputDialogProps {
  open: boolean
  instanceId: string
  directory: string
  workspaceID?: string
  shell: ShellInfo | null
  onClose: () => void
}

export function ShellOutputDialog(props: ShellOutputDialogProps) {
  const { t } = useI18n()
  const id = `shell-output-${createUniqueId()}`
  const [output, setOutput] = createSignal("")
  const [outputHtml, setOutputHtml] = createSignal("")
  const [ansiEnabled, setAnsiEnabled] = createSignal(false)
  const [truncated, setTruncated] = createSignal(false)
  const [loading, setLoading] = createSignal(false)

  const [refreshTick, setRefreshTick] = createSignal(0)

  createEffect(() => {
    refreshTick()
    const shell = props.shell
    const directory = props.directory
    const workspaceID = props.workspaceID
    if (!props.open || !shell || !directory) return

    let active = true
    const operation = captureBackendOperation(props.instanceId, undefined, () => active)
    if (!operation.current()) return
    let cursor = 0
    let raw = ""
    let timer: ReturnType<typeof setTimeout> | undefined
    const render = () => {
      const ansi = hasAnsi(raw)
      setAnsiEnabled(ansi)
      if (!ansi) return setOutputHtml("")
      const renderer = createAnsiStreamRenderer()
      setOutputHtml(renderer.render(raw))
    }
    const poll = async () => {
      if (!operation.current()) return
      try {
        const result = await shellStore.output(props.instanceId, directory, shell.id, cursor, workspaceID)
        if (!operation.current()) return
        cursor = result.cursor
        if (result.output) {
          const next = appendShellOutput(raw, result.output)
          raw = next.output
          setOutput(raw)
          setTruncated((current) => current || result.truncated || next.truncated)
          render()
        } else if (result.truncated) {
          setTruncated(true)
        }
      } catch {
        if (!active || !operation.current()) return
        setAnsiEnabled(false)
        setOutputHtml("")
        setOutput(t("backgroundProcessOutputDialog.loadErrorFallback"))
      } finally {
        if (active) setLoading(false)
        if (!operation.current()) return
        timer = setTimeout(poll, 1000)
      }
    }

    setOutput("")
    setOutputHtml("")
    setAnsiEnabled(false)
    setTruncated(false)
    setLoading(true)
    void poll()
    onCleanup(() => {
      active = false
      setLoading(false)
      if (timer) clearTimeout(timer)
    })
  })

  return (
    <OutputWindow id={id} open={props.open} title={t("backgroundProcessOutputDialog.title")}
      onClose={props.onClose}
      actions={
        <div class="window-actions">
          <button type="button" class="window-icon-button" title={t("codeBlockInline.actions.copy")}
            aria-label={t("codeBlockInline.actions.copy")} disabled={!output()}
            onClick={() => { if (output()) void navigator.clipboard?.writeText(output()) }}>
            <Copy class="h-3.5 w-3.5" aria-hidden="true" />
          </button>
          <button type="button" class="window-icon-button" title={t("instanceShell.rightPanel.actions.refresh")}
            aria-label={t("instanceShell.rightPanel.actions.refresh")} disabled={loading()}
            onClick={() => setRefreshTick((n) => n + 1)}>
            <RefreshCw class="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      }>
      <div class="flex flex-col gap-2">
        <Show when={props.shell?.command}>
          {(command) => <pre class="output-window-command" dir="ltr">{command()}</pre>}
        </Show>
        <Show when={loading()}><p class="text-xs text-secondary">{t("backgroundProcessOutputDialog.loading")}</p></Show>
        <Show when={truncated()}><p class="text-xs text-secondary">{t("backgroundProcessOutputDialog.truncatedNotice")}</p></Show>
        <Show when={!loading()}>
          <Show when={ansiEnabled()} fallback={
            <pre class="border border-base bg-surface-inset p-4 font-mono text-xs text-primary whitespace-pre-wrap break-all">{output()}</pre>
          }>
            <pre class="border border-base bg-surface-inset p-4 font-mono text-xs text-primary whitespace-pre-wrap break-all" innerHTML={outputHtml()} />
          </Show>
        </Show>
      </div>
    </OutputWindow>
  )
}
