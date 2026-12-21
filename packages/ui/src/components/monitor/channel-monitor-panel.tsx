import { For, Show, createMemo } from "solid-js"
import { Loader2, Radio } from "lucide-solid"
import { useI18n } from "../../lib/i18n"
import {
  loadThread,
  loading,
  refreshMonitor,
  selectedConversationId,
  snapshot,
  threadLoading,
  threadMessages,
} from "../../stores/channel-monitor"
import "../../styles/panels/monitor.css"

function formatHealthLabel(t: (key: string) => string, health: string): string {
  switch (health) {
    case "up":
      return t("monitor.health.up")
    case "degraded":
      return t("monitor.health.degraded")
    case "down":
      return t("monitor.health.down")
    default:
      return t("monitor.health.unknown")
  }
}

export function ChannelMonitorPanel() {
  const { t } = useI18n()
  const conversations = createMemo(() => snapshot()?.conversations ?? [])
  const channels = createMemo(() => snapshot()?.channels ?? [])
  const alerts = createMemo(() => snapshot()?.alerts ?? [])
  const selected = createMemo(() => conversations().find((row) => row.id === selectedConversationId()) ?? null)

  return (
    <div class="monitor-panel">
      <header class="monitor-panel-header">
        <div class="flex items-center gap-2">
          <Radio class="h-4 w-4 text-[var(--sw-gold,#d4af37)]" aria-hidden="true" />
          <h1 class="monitor-panel-title">{t("monitor.title")}</h1>
        </div>
        <button
          type="button"
          class="btn-secondary text-xs"
          disabled={loading()}
          onClick={() => void refreshMonitor()}
        >
          <Show when={loading()} fallback={t("monitor.refresh")}>
            <Loader2 class="h-3.5 w-3.5 animate-spin inline-block" />
          </Show>
        </button>
      </header>

      <div class="monitor-panel-body">
        <section class="monitor-section" aria-label={t("monitor.sections.channels")}>
          <p class="monitor-muted mb-2">{t("monitor.sections.channels")}</p>
          <For each={channels()}>
            {(channel) => (
              <div class="monitor-channel-card" data-health={channel.health}>
                <div class="flex items-center justify-between gap-2">
                  <strong class="text-sm">{channel.label}</strong>
                  <span class="monitor-badge">{channel.source}</span>
                </div>
                <p class="monitor-muted mt-1">{formatHealthLabel(t, channel.health)}</p>
                <Show when={channel.detail}>
                  <p class="text-xs mt-1">{channel.detail}</p>
                </Show>
              </div>
            )}
          </For>
        </section>

        <section class="monitor-section" aria-label={t("monitor.sections.conversations")}>
          <p class="monitor-muted mb-2">{t("monitor.sections.conversations")}</p>
          <Show
            when={conversations().length > 0}
            fallback={<p class="monitor-muted">{t("monitor.emptyConversations")}</p>}
          >
            <For each={conversations()}>
              {(row) => (
                <button
                  type="button"
                  class="monitor-conversation-row"
                  data-selected={selectedConversationId() === row.id}
                  onClick={() => void loadThread(row.id)}
                >
                  <div class="flex items-center justify-between gap-2">
                    <strong class="text-sm truncate">{row.title}</strong>
                    <Show when={(row.unreadCount ?? 0) > 0}>
                      <span class="monitor-badge">{row.unreadCount}</span>
                    </Show>
                  </div>
                  <p class="monitor-muted mt-1">
                    {row.channel} · {row.source}
                    <Show when={row.status}> · {row.status}</Show>
                  </p>
                  <Show when={row.preview}>
                    <p class="text-xs mt-1 truncate">{row.preview}</p>
                  </Show>
                </button>
              )}
            </For>
          </Show>
        </section>

        <section class="monitor-section" aria-label={t("monitor.sections.transcript")}>
          <p class="monitor-muted mb-2">{t("monitor.sections.transcript")}</p>
          <Show when={selected()} fallback={<p class="monitor-muted">{t("monitor.pickConversation")}</p>}>
            {(conv) => (
              <>
                <p class="text-sm font-medium mb-2">{conv().title}</p>
                <Show when={threadLoading()}>
                  <Loader2 class="h-4 w-4 animate-spin" aria-hidden="true" />
                </Show>
                <div class="monitor-transcript">
                  <For each={threadMessages()}>
                    {(message) => (
                      <div class="monitor-message-row" data-role={message.role}>
                        <p class="monitor-muted">{message.role}</p>
                        <p class="text-sm whitespace-pre-wrap">{message.content}</p>
                      </div>
                    )}
                  </For>
                </div>
              </>
            )}
          </Show>

          <div class="mt-4 border-t border-[var(--sw-hairline,rgba(255,255,255,0.08))] pt-3">
            <p class="monitor-muted mb-2">{t("monitor.sections.alerts")}</p>
            <Show when={alerts().length > 0} fallback={<p class="monitor-muted">{t("monitor.emptyAlerts")}</p>}>
              <For each={alerts()}>
                {(alert) => (
                  <div class="monitor-alert-row">
                    <strong class="text-sm">{alert.title}</strong>
                    <p class="text-xs mt-1">{alert.message}</p>
                  </div>
                )}
              </For>
            </Show>
          </div>
        </section>
      </div>
    </div>
  )
}