import type { EventBus } from "../events/bus.js"
import type { NotifyRegistry } from "../notify/registry.js"
import type { Logger } from "../logger.js"
import { collectUltronMonitor, fetchUltronThread } from "./collectors/ultron.js"
import { collectWaMonitor, fetchWaThread } from "./collectors/wa.js"
import type {
  ChannelConversation,
  ChannelMessage,
  MonitorAlert,
  MonitorSnapshot,
} from "./types.js"

const DEFAULT_POLL_MS = 30_000

export class ChannelMonitorService {
  private snapshot: MonitorSnapshot = {
    updatedAt: 0,
    channels: [],
    conversations: [],
    alerts: [],
  }

  private timer: ReturnType<typeof setInterval> | null = null
  private running = false
  private readonly alertedKeys = new Set<string>()

  constructor(
    private readonly deps: {
      eventBus: EventBus
      notifyRegistry?: NotifyRegistry
      logger?: Logger
    },
  ) {}

  getSnapshot(): MonitorSnapshot {
    return this.snapshot
  }

  start() {
    if (this.timer) return
    const pollMs = Number.parseInt(process.env.CHANNEL_MONITOR_POLL_MS || String(DEFAULT_POLL_MS), 10) || DEFAULT_POLL_MS
    void this.refresh()
    this.timer = setInterval(() => void this.refresh(), pollMs)
    this.deps.logger?.info({ pollMs }, "Channel monitor polling started")
  }

  stop() {
    if (this.timer) {
      clearInterval(this.timer)
      this.timer = null
    }
  }

  async refresh(): Promise<MonitorSnapshot> {
    if (this.running) return this.snapshot
    this.running = true
    try {
      const [ultron, wa] = await Promise.all([collectUltronMonitor(), collectWaMonitor()])
      const conversations = mergeConversations(ultron.conversations, wa.conversations)
      const alerts = buildAlerts(ultron, wa)

      const next: MonitorSnapshot = {
        updatedAt: Date.now(),
        channels: [...ultron.channels, ...wa.channels],
        conversations,
        alerts,
      }

      this.snapshot = next
      this.deps.eventBus.publish({
        type: "monitor.updated",
        snapshot: next,
      })

      this.emitNotifyAlerts(alerts)
      return next
    } catch (error) {
      this.deps.logger?.warn({ error }, "Channel monitor refresh failed")
      return this.snapshot
    } finally {
      this.running = false
    }
  }

  async loadThread(conversation: ChannelConversation): Promise<ChannelMessage[]> {
    if (conversation.source === "ultron") {
      return fetchUltronThread(conversation.channel, conversation.peerId)
    }
    if (conversation.source === "wa") {
      return fetchWaThread(conversation.peerId)
    }
    return []
  }

  private emitNotifyAlerts(alerts: MonitorAlert[]) {
    const notifyInstanceId = process.env.CHANNEL_MONITOR_NOTIFY_INSTANCE_ID?.trim()
    const registry = this.deps.notifyRegistry
    if (!notifyInstanceId || !registry) return

    for (const alert of alerts) {
      if (alert.severity !== "warning" && alert.severity !== "error" && alert.severity !== "critical") continue
      const key = `${alert.code}:${alert.message}`
      if (this.alertedKeys.has(key)) continue
      this.alertedKeys.add(key)
      registry.register({
        instanceId: notifyInstanceId,
        source: "system",
        category: "channels",
        priority: alert.severity === "critical" ? "urgent" : "high",
        severity: alert.severity === "critical" ? "critical" : alert.severity === "error" ? "error" : "warning",
        eventType: alert.code,
        title: alert.title,
        message: alert.message,
        metadata: { monitorAlertId: alert.id },
      })
    }
  }
}

function mergeConversations(a: ChannelConversation[], b: ChannelConversation[]): ChannelConversation[] {
  const merged = [...a, ...b]
  merged.sort((left, right) => {
    const leftTs = Date.parse(left.lastMessageAt ?? left.updatedAt ?? "") || 0
    const rightTs = Date.parse(right.lastMessageAt ?? right.updatedAt ?? "") || 0
    return rightTs - leftTs
  })
  return merged.slice(0, 200)
}

function buildAlerts(
  ultron: Awaited<ReturnType<typeof collectUltronMonitor>>,
  wa: Awaited<ReturnType<typeof collectWaMonitor>>,
): MonitorAlert[] {
  const now = Date.now()
  const alerts: MonitorAlert[] = []

  if (!ultron.reachable) {
    alerts.push({
      id: `ultron-down-${now}`,
      severity: "error",
      code: "CHANNEL_ULTRON_DOWN",
      title: "Ultron unreachable",
      message: "CodeNomad cannot reach Ultron on loopback — voice may fall back to legacy engines.",
      at: now,
      source: "ultron",
    })
  }

  if (!wa.reachable) {
    alerts.push({
      id: `wa-down-${now}`,
      severity: "warning",
      code: "CHANNEL_WA_DOWN",
      title: "wa inbox unreachable",
      message: "The WhatsApp inbox sidecar is not responding on loopback.",
      at: now,
      source: "wa",
    })
  }

  const queueAlert = wa.status?.queueAlert
  if (queueAlert?.message) {
    const severity =
      queueAlert.severity === "critical" ? "critical" : queueAlert.severity === "warning" ? "warning" : "info"
    alerts.push({
      id: `wa-queue-${now}`,
      severity,
      code: "CHANNEL_WA_QUEUE",
      title: "WhatsApp queue",
      message: queueAlert.message,
      at: now,
      source: "wa",
    })
  }

  if (wa.status?.stats?.needsReview && wa.status.stats.needsReview > 0) {
    alerts.push({
      id: `wa-review-${now}`,
      severity: "warning",
      code: "CHANNEL_WA_NEEDS_REVIEW",
      title: "Conversations need review",
      message: `${wa.status.stats.needsReview} chat(s) marked needs_review in wa.`,
      at: now,
      source: "wa",
    })
  }

  return alerts
}