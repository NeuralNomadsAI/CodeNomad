import { Show, createMemo } from "solid-js"
import type { ShellInfo } from "@opencode/client"
import { Check, Circle, Minus, Trash2, X } from "lucide-solid"
import { useI18n } from "../lib/i18n"
import { shellCommandLabel } from "../lib/shell-command-label"

interface BackgroundShellRowProps {
  shell: ShellInfo
  removing: boolean
  onOutput: () => void
  onRemove: (button: HTMLButtonElement) => void
}

export function BackgroundShellRow(props: BackgroundShellRowProps) {
  const { t } = useI18n()
  const label = createMemo(() => shellCommandLabel(props.shell.command))
  const state = () => {
    if (props.shell.status === "running") return "running"
    if (props.shell.status === "killed") return "killed"
    if (props.shell.status === "timeout") return "timeout"
    return props.shell.exit !== undefined && props.shell.exit !== 0 ? "failed" : "exited"
  }
  const status = () => t(`instanceShell.backgroundProcesses.status.${state()}`)
  const removeLabel = () => t(`instanceShell.backgroundProcesses.actions.${state() === "running" ? "stopRemove" : "remove"}`)
  return (
    <article class="status-process-card" data-shell-id={props.shell.id}>
      <button type="button" class="status-process-command"
        aria-label={`${props.shell.command} — ${status()}`}
        onClick={() => props.onOutput()}
      >
        <span class="status-process-state" data-state={state()} aria-hidden="true">
          <Show when={state() !== "running"} fallback={<Circle fill="currentColor" />}>
            <Show when={state() !== "killed"} fallback={<Minus />}>
              <Show when={state() !== "failed" && state() !== "timeout"} fallback={<X />}><Check /></Show>
            </Show>
          </Show>
        </span>
        <span class="status-process-label" dir="ltr">
          <Show when={label()} fallback={<span class="min-w-0 truncate">{props.shell.command}</span>}>
            {(value) => <><strong>{value().program}</strong><Show when={value().args}>
              <span class="status-process-args">{value().args}</span>
            </Show></>}
          </Show>
        </span>
      </button>
      <button type="button" class="window-icon-button" title={removeLabel()} aria-label={removeLabel()}
        aria-disabled={props.removing} onClick={event => { if (!props.removing) props.onRemove(event.currentTarget) }}>
        <Trash2 class="h-3.5 w-3.5" aria-hidden="true" />
      </button>
    </article>
  )
}
