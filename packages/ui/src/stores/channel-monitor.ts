import { createSignal } from "solid-js"
import type { MonitorSnapshotPayload } from "@codenomad/api-types"
import { serverApi } from "../lib/api-client"
import { serverEvents } from "../lib/server-events"
import { getLogger } from "../lib/logger"

const log = getLogger("channel-monitor")

const MONITOR_TAB_ID = "monitor:channels"

const [monitorTabOpen, setMonitorTabOpen] = createSignal(false)
const [snapshot, setSnapshot] = createSignal<MonitorSnapshotPayload | null>(null)
const [loading, setLoading] = createSignal(false)
const [selectedConversationId, setSelectedConversationId] = createSignal<string | null>(null)
const [threadLoading, setThreadLoading] = createSignal(false)
const [threadMessages, setThreadMessages] = createSignal<
  Array<{ id: string; role: string; content: string; at?: string | null }>
>([])

let refreshPromise: Promise<void> | null = null

async function refreshMonitor() {
  if (refreshPromise) return refreshPromise
  setLoading(true)
  refreshPromise = serverApi
    .fetchMonitorConversations()
    .then((payload) => {
      setSnapshot({
        updatedAt: payload.updatedAt ?? Date.now(),
        channels: payload.channels ?? [],
        conversations: payload.conversations ?? [],
        alerts: payload.alerts ?? [],
      })
    })
    .catch((error) => {
      log.warn("Failed to refresh channel monitor", error)
    })
    .finally(() => {
      setLoading(false)
      refreshPromise = null
    })
  return refreshPromise
}

async function loadThread(conversationId: string) {
  setSelectedConversationId(conversationId)
  setThreadLoading(true)
  try {
    const payload = await serverApi.fetchMonitorThread(conversationId)
    setThreadMessages(payload.messages ?? [])
  } catch (error) {
    log.warn("Failed to load monitor thread", error)
    setThreadMessages([])
  } finally {
    setThreadLoading(false)
  }
}

function openChannelMonitorTab() {
  setMonitorTabOpen(true)
  void refreshMonitor()
}

function closeChannelMonitorTab() {
  setMonitorTabOpen(false)
}

serverEvents.on("monitor.updated", (event) => {
  if (event.type !== "monitor.updated") return
  setSnapshot(event.snapshot)
})

export {
  MONITOR_TAB_ID,
  monitorTabOpen,
  snapshot,
  loading,
  selectedConversationId,
  threadLoading,
  threadMessages,
  openChannelMonitorTab,
  closeChannelMonitorTab,
  refreshMonitor,
  loadThread,
}