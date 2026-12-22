import { For, Show, createMemo, createSignal } from "solid-js"
import { ArrowLeft, Loader2, Radio } from "lucide-solid"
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
import "../../styles/panels/monitor-layout.css"

type Pane = "channels" | "conversations" | "transcript" | "alerts"
const PANES: Pane[] = ["channels", "conversations", "transcript", "alerts"]
const KNOWN_SOURCES = ["ultron", "wa", "codenomad", "nomadworks", "opencode"]

function formatTime(value?: string | null): string {
  if (!value) return ""
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return ""
  return date.toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })
}

export function ChannelMonitorPanel() {
  const { t } = useI18n()
  const [pane, setPane] = createSignal<Pane>("conversations")
  const [sourceFilter, setSourceFilter] = createSignal<string>("all")

  const conversations = createMemo(() => snapshot()?.conversations ?? [])
  const channels = createMemo(() => snapshot()?.channels ?? [])
  const alerts = createMemo(() => snapshot()?.alerts ?? [])
  const selected = createMemo(() => conversations().find((row) => row.id === selectedConversationId()) ?? null)

  const sources = createMemo(() => {
    const present = new Set([...channels().map((row) => row.source), ...conversations().map((row) => row.source)])
    return KNOWN_SOURCES.filter((source) => present.has(source as never))
  })
  const visibleConversations = createMemo(() =>
    sourceFilter() === "all" ? conversations() : conversations().filter((row) => row.source === sourceFilter()),
  )

  const sourceLabel = (source: string) => (KNOWN_SOURCES.includes(source) ? t(`monitor.source.${source}` as never) : source)
  const healthLabel = (health: string) => t(`monitor.health.${health}` as never)
  const paneLabel = (id: Pane) => t(`monitor.sections.${id}` as never)

  const openConversation = (id: string) => {
    void loadThread(id)
    setPane("transcript")
  }

  return (
    <div class="monitor-panel">
      <header class="monitor-panel-header">
        <div class="flex items-center gap-2 min-w-0">
          <Radio class="h-4 w-4 shrink-0 text-[var(--sw-gold,#d4af37)]" aria-hidden="true" />
          <h1 class="monitor-panel-title truncate">{t("monitor.title")}</h1>
        </div>
        <button type="button" class="btn-secondary text-xs monitor-touch" disabled={loading()} onClick={() => void refreshMonitor()}>
          <Show when={loading()} fallback={t("monitor.refresh")}>
            <Loader2 class="h-3.5 w-3.5 animate-spin inline-block" />
          </Show>
        </button>
      </header>

      <nav class="monitor-tabs" role="tablist" aria-label={t("monitor.title")}>
        <For each={PANES}>
          {(id) => (
            <button
              type="button"
              role="tab"
              class="monitor-tab"
              aria-selected={pane() === id}
              data-active={pane() === id}
              onClick={() => setPane(id)}
            >
              {paneLabel(id)}
              <Show when={id === "alerts" && alerts().length > 0}>
                <span class="monitor-badge ml-1">{alerts().length}</span>
              </Show>
            </button>
          )}
        </For>
      </nav>

      <div class="monitor-panel-body" data-pane={pane()}>
        <div class="monitor-column" data-column="side">
          <section class="monitor-section" data-pane="channels" aria-label={t("monitor.sections.channels")}>
            <p class="monitor-muted mb-2">{t("monitor.sections.channels")}</p>
            <For each={channels()}>
              {(channel) => (
                <div class="monitor-channel-card" data-health={channel.health}>
                  <div class="flex items-center justify-between gap-2">
                    <strong class="text-sm min-w-0 break-words">{channel.label}</strong>
                    <span class="monitor-badge shrink-0">{sourceLabel(channel.source)}</span>
                  </div>
                  <p class="monitor-muted mt-1">{healthLabel(channel.health)}</p>
                  <Show when={channel.detail}>
                    <p class="text-xs mt-1 break-words">{channel.detail}</p>
                  </Show>
                </div>
              )}
            </For>
          </section>

          <section class="monitor-section" data-pane="alerts" aria-label={t("monitor.sections.alerts")}>
            <p class="monitor-muted mb-2">{t("monitor.sections.alerts")}</p>
            <Show when={alerts().length > 0} fallback={<p class="monitor-muted">{t("monitor.emptyAlerts")}</p>}>
              <For each={alerts()}>
                {(alert) => (
                  <div class="monitor-alert-row" data-severity={alert.severity}>
                    <strong class="text-sm break-words">{alert.title}</strong>
                    <p class="text-xs mt-1 break-words">{alert.message}</p>
                  </div>
                )}
              </For>
            </Show>
          </section>
        </div>

        <section class="monitor-section" data-pane="conversations" aria-label={t("monitor.sections.conversations")}>
          <p class="monitor-muted mb-2">{t("monitor.sections.conversations")}</p>
          <Show when={sources().length > 1}>
            <div class="monitor-filters" role="group" aria-label={t("monitor.filter.label")}>
              <For each={["all", ...sources()]}>
                {(source) => (
                  <button
                    type="button"
                    class="monitor-chip"
                    data-active={sourceFilter() === source}
                    aria-pressed={sourceFilter() === source}
                    onClick={() => setSourceFilter(source)}
                  >
                    {source === "all" ? t("monitor.filter.all") : sourceLabel(source)}
                  </button>
                )}
              </For>
            </div>
          </Show>
          <Show
            when={visibleConversations().length > 0}
            fallback={<p class="monitor-muted">{t("monitor.emptyConversations")}</p>}
          >
            <For each={visibleConversations()}>
              {(row) => (
                <button
                  type="button"
                  class="monitor-conversation-row"
                  data-selected={selectedConversationId() === row.id}
                  onClick={() => openConversation(row.id)}
                >
                  <div class="flex items-center justify-between gap-2">
                    <strong class="text-sm truncate min-w-0">{row.title}</strong>
                    <Show when={(row.unreadCount ?? 0) > 0}>
                      <span class="monitor-badge shrink-0">{row.unreadCount}</span>
                    </Show>
                  </div>
                  <p class="monitor-muted mt-1 break-words">
                    {sourceLabel(row.source)} · {row.channel}
                    <Show when={row.status}> · {row.status}</Show>
                    <Show when={formatTime(row.lastMessageAt)}> · {formatTime(row.lastMessageAt)}</Show>
                  </p>
                  <Show when={row.preview}>
                    <p class="text-xs mt-1 truncate">{row.preview}</p>
                  </Show>
                </button>
              )}
            </For>
          </Show>
        </section>

        <section class="monitor-section" data-pane="transcript" aria-label={t("monitor.sections.transcript")}>
          <div class="flex items-center gap-2 mb-2">
            <button type="button" class="monitor-back monitor-touch" onClick={() => setPane("conversations")} aria-label={t("monitor.back")}>
              <ArrowLeft class="h-4 w-4" aria-hidden="true" />
            </button>
            <p class="monitor-muted">{t("monitor.sections.transcript")}</p>
          </div>
          <Show when={selected()} fallback={<p class="monitor-muted">{t("monitor.pickConversation")}</p>}>
            {(conv) => (
              <>
                <p class="text-sm font-medium mb-2 break-words">{conv().title}</p>
                <Show when={threadLoading()}>
                  <Loader2 class="h-4 w-4 animate-spin" aria-hidden="true" />
                </Show>
                <div class="monitor-transcript">
                  <Show when={!threadLoading() && threadMessages().length === 0}>
                    <p class="monitor-muted">{t("monitor.emptyThread")}</p>
                  </Show>
                  <For each={threadMessages()}>
                    {(message) => (
                      <div class="monitor-message-row" data-role={message.role}>
                        <p class="monitor-muted">
                          {message.role}
                          <Show when={formatTime(message.at)}> · {formatTime(message.at)}</Show>
                        </p>
                        <p class="text-sm whitespace-pre-wrap break-words">{message.content}</p>
                      </div>
                    )}
                  </For>
                </div>
              </>
            )}
          </Show>
        </section>
      </div>
    </div>
  )
}
