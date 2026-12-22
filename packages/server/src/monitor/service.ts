import type { EventBus } from "../events/bus.js"
import type { NotifyRegistry } from "../notify/registry.js"
import type { Logger } from "../logger.js"
import { collectUltronMonitor, fetchUltronThread } from "./collectors/ultron.js"
import { collectWaMonitor, fetchWaThread } from "./collectors/wa.js"
import { collectCodeNomadMonitor, fetchCodeNomadThread, type CodeNomadCollectorDeps } from "./collectors/codenomad.js"
import { collectNomadWorksMonitor, fetchNomadWorksThread } from "./collectors/nomadworks.js"
import { collectOpenCodeMonitor, fetchOpenCodeThread, type OpenCodeCollectorDeps } from "./collectors/opencode.js"
import type { CollectorResult } from "./collectors/shared.js"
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
      /** Local chat engine sessions (CodeNomad channel). Omitted → channel not collected. */
      codenomad?: CodeNomadCollectorDeps
      /** OpenCode instances behind the workspace manager. Omitted → channel not collected. */
      opencode?: OpenCodeCollectorDeps
      /** NomadWorks task lanes on disk. Defaults on. */
      nomadworks?: boolean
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
      const [ultron, wa, extras] = await Promise.all([
        collectUltronMonitor(),
        collectWaMonitor(),
        this.collectInternal(),
      ])
      const conversations = mergeConversations(ultron.conversations, wa.conversations, ...extras.map((r) => r.conversations))
      const alerts = [...buildAlerts(ultron, wa), ...extras.flatMap((r) => r.alerts)]

      const next: MonitorSnapshot = {
        updatedAt: Date.now(),
        channels: [...ultron.channels, ...wa.channels, ...extras.flatMap((r) => r.channels)],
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

  /** CodeNomad / NomadWorks / OpenCode: in-process sources. One failing never blanks the others. */
  private async collectInternal(): Promise<CollectorResult[]> {
    const jobs: Array<Promise<CollectorResult>> = []
    const { codenomad, opencode, nomadworks } = this.deps
    if (codenomad) jobs.push(Promise.resolve().then(() => collectCodeNomadMonitor(codenomad)))
    if (nomadworks !== false) jobs.push(collectNomadWorksMonitor())
    if (opencode) jobs.push(collectOpenCodeMonitor(opencode))
    const settled = await Promise.allSettled(jobs)
    return settled.flatMap((result) => {
      if (result.status === "fulfilled") return [result.value]
      this.deps.logger?.warn({ error: result.reason }, "Channel monitor collector failed")
      return []
    })
  }

  async loadThread(conversation: ChannelConversation): Promise<ChannelMessage[]> {
    switch (conversation.source) {
      case "ultron":
        return fetchUltronThread(conversation.channel, conversation.peerId)
      case "wa":
        return fetchWaThread(conversation.peerId)
      case "codenomad":
        return this.deps.codenomad ? fetchCodeNomadThread(this.deps.codenomad.store, conversation.peerId) : []
      case "nomadworks":
        return fetchNomadWorksThread(conversation.peerId)
      case "opencode":
        return this.deps.opencode
          ? fetchOpenCodeThread(this.deps.opencode, conversation.channel, conversation.peerId)
          : []
      default:
        return []
    }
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

/** Per-source cap so a busy channel (wa has ~1,000 chats) cannot push the others off the list. */
const MAX_PER_SOURCE = 60
const MAX_TOTAL = 300

function recency(row: ChannelConversation): number {
  return Date.parse(row.lastMessageAt ?? row.updatedAt ?? "") || 0
}

function mergeConversations(...lists: ChannelConversation[][]): ChannelConversation[] {
  const merged = lists.flatMap((list) => [...list].sort((a, b) => recency(b) - recency(a)).slice(0, MAX_PER_SOURCE))
  merged.sort((a, b) => recency(b) - recency(a))
  return merged.slice(0, MAX_TOTAL)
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

  if (wa.reachable && wa.status && wa.status.engine?.live !== true) {
    const session = wa.status.engine?.session
    alerts.push({
      id: `wa-session-${now}`,
      severity: "error",
      code: "CHANNEL_WA_SESSION_DOWN",
      title: "WhatsApp session disconnected",
      message: `${session?.name ? `"${session.name}"` : "The WhatsApp session"} is ${session?.status ?? "not live"}; no messages are being received.`,
      at: now,
      source: "wa",
    })
  }

  if (wa.authRequired) {
    alerts.push({
      id: `wa-auth-${now}`,
      severity: "warning",
      code: "CHANNEL_WA_AUTH",
      title: "wa monitor not authorised",
      message: "wa answered 401. Set WA_MONITOR_TOKEN in starworld/.env.local and restart the wa sidecar.",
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