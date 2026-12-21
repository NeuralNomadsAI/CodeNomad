import type { FastifyInstance } from "fastify"
import type { ChannelMonitorService } from "../../monitor/service.js"
import type { ChannelConversation } from "../../monitor/types.js"

export interface ChannelMonitorRouteDeps {
  channelMonitor: ChannelMonitorService
}

export function registerChannelMonitorRoutes(app: FastifyInstance, deps: ChannelMonitorRouteDeps) {
  app.get("/api/monitor/channels", async (_request, reply) => {
    const snapshot = deps.channelMonitor.getSnapshot()
    if (!snapshot.updatedAt) {
      await deps.channelMonitor.refresh()
    }
    const fresh = deps.channelMonitor.getSnapshot()
    return reply.send({
      channels: fresh.channels,
      updatedAt: fresh.updatedAt,
    })
  })

  app.get("/api/monitor/conversations", async (_request, reply) => {
    const snapshot = deps.channelMonitor.getSnapshot()
    if (!snapshot.updatedAt) {
      await deps.channelMonitor.refresh()
    }
    const fresh = deps.channelMonitor.getSnapshot()
    return reply.send({
      channels: fresh.channels,
      conversations: fresh.conversations,
      alerts: fresh.alerts,
      updatedAt: fresh.updatedAt,
    })
  })

  app.get<{ Querystring: { source?: string; channel?: string; peerId?: string; id?: string } }>(
    "/api/monitor/conversations/thread",
    async (request, reply) => {
      const snapshot = deps.channelMonitor.getSnapshot()
      const id = request.query.id?.trim()
      let conversation: ChannelConversation | undefined

      if (id) {
        conversation = snapshot.conversations.find((row) => row.id === id)
      } else if (request.query.source && request.query.peerId) {
        const source = request.query.source as ChannelConversation["source"]
        const channel = request.query.channel ?? (source === "wa" ? "whatsapp" : request.query.channel ?? "unknown")
        conversation = snapshot.conversations.find(
          (row) => row.source === source && row.channel === channel && row.peerId === request.query.peerId,
        )
      }

      if (!conversation) {
        return reply.status(404).send({ error: "conversation_not_found" })
      }

      const messages = await deps.channelMonitor.loadThread(conversation)
      return reply.send({ conversation, messages })
    },
  )

  app.post("/api/monitor/refresh", async (_request, reply) => {
    const snapshot = await deps.channelMonitor.refresh()
    return reply.send(snapshot)
  })
}