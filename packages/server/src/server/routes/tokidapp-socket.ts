import { enrichAttachmentWithVision, REALTIME_ENABLED } from "./tokidapp-shared"
import { clearActiveVoiceEngine, getActiveVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { WebSocket } from "ws"
import { registerTokidappSocket, setOwnerSession, tokidappSessionId, unregisterTokidappSocket } from "../ws-socket-registry"
import type { WsSocketRef } from "../ws-socket-registry"
import { clearAudioBuffer } from "../../plugins/tokidapp/concierge/openai-realtime"
import { clearEngineAttempts, teardownAllVoiceEngines } from "./tokidapp-voice-engines"
import { getDeepgramSession } from "../../plugins/tokidapp/concierge/deepgram-realtime"
import { injectionDebounceTimers, normalizeInjectionAttachments, pendingInjectionPayloads, scheduleRealtimeInjection } from "./tokidapp-injection"
import { routeMessage } from "./tokidapp-router"
import { handleWorkspaceMessage } from "./socket-workspace-messages"
import type { SocketContext } from "./socket-workspace-messages"
import { handleToolMessage } from "./tokidapp-socket-tools"
import { handleVoiceMessage } from "./tokidapp-socket-voice"

// Tracks sessions that have already received the greeting so reconnects
// (client WS drop/reconnect, pong timeout) don't re-send the greeting and
// flood the chat with duplicate "Assistant ready" system messages.
const greetedSessions = new Set<string>()

export function attachTokidappSocket(ws: WebSocket, userId: string, isOwner: boolean) {
  const sessionId = tokidappSessionId(userId)
  setOwnerSession(sessionId, isOwner)
  const socketRef: WsSocketRef = {
    send: (msg: string) => {
      if (ws.readyState === WebSocket.OPEN) ws.send(msg)
    },
    close: (code?: number, reason?: string) => {
      ws.close(code, reason)
    },
  }

  registerTokidappSocket(sessionId, socketRef)

  if (!greetedSessions.has(sessionId)) {
    greetedSessions.add(sessionId)
    socketRef.send(JSON.stringify({
      type: "orchestrator_greeting",
      sessionId,
      voiceMode: REALTIME_ENABLED,
      content: "Star World Assistant ready.",
    }))

    if (REALTIME_ENABLED) {
      const greetingText = "Hey there. I'm Star World Assistant. What can I do for you?"
      socketRef.send(JSON.stringify({
        type: "stream",
        delta: greetingText,
      }))
    }
  }

  const ctx: SocketContext = {
    sessionId,
    socketRef,
    isOwner,
    dbSessionId: null,
    orchestratorSessions: new Map(),
    taskWatchers: new Map(),
  }
  const { orchestratorSessions, taskWatchers } = ctx
  const watcherAbortController = new AbortController()

  const cleanup = () => {
    // Abort all watchers for this session — triggers unsubscribe via AbortSignal
    watcherAbortController.abort()
    unregisterTokidappSocket(sessionId)
    orchestratorSessions.delete(sessionId)
    // Clean up all nomadworks task watchers for this session
    for (const [, unwatch] of taskWatchers) {
      unwatch()
    }
    taskWatchers.clear()
    clearAudioBuffer(sessionId)
    teardownAllVoiceEngines(sessionId, "socket-close")
    clearEngineAttempts(sessionId)
    clearActiveVoiceEngine(sessionId)
    // Clear injection debounce timers and pending payloads for this session
    const timer = injectionDebounceTimers.get(sessionId)
    if (timer) {
      clearTimeout(timer)
      injectionDebounceTimers.delete(sessionId)
    }
    pendingInjectionPayloads.delete(sessionId)
    // Allow a fresh greeting on next full login / new session cycle.
    greetedSessions.delete(sessionId)
  }

  ws.on("message", async (data, isBinary) => {
    if (isBinary) return
    const raw = typeof data === "string" ? data : data.toString("utf8")
    const trimmed = raw.trim()
    if (!trimmed) return

    try {
      const msg = JSON.parse(trimmed)
      // A new check can start while this message waits for the last one
      while (ctx.checking) {
        const checking = ctx.checking
        await checking
        if (ctx.checking === checking) ctx.checking = undefined
      }

      if (msg.type === "ping") {
        socketRef.send(JSON.stringify({ type: "pong", ts: Date.now() }))
        return
      }

      if (msg.type === "cancel") {
        socketRef.send(JSON.stringify({ type: "message", content: "Cancelled." }))
        return
      }

      if (handleWorkspaceMessage(ctx, msg) || handleToolMessage(ctx, msg)) return

      if (msg.type === "message" && msg.content) {
        const attachments = normalizeInjectionAttachments(msg.attachments)

        // Chat → Voice union: inject into active engine FIRST with raw content
        // (no await on vision analysis). The Realtime API processes images
        // natively via input_image — GPT-4o-mini pre-analysis is only needed
        // for the routeMessage() fallback and would add 1-3s latency before
        // the realtime injection, creating race conditions with live voice.
        if (getActiveVoiceEngine(sessionId) === "deepgram") {
          const dgSession = getDeepgramSession(sessionId)
          if (dgSession?.connected) {
            ;(dgSession as any).sendMessage?.(msg.content)
          }
        } else {
          scheduleRealtimeInjection(sessionId, msg.content, attachments)
        }

        // Run vision analysis for routeMessage fallback (can overlap with
        // the 300ms debounce + Realtime response generation).
        const enrichedContent = await enrichAttachmentWithVision(msg.content)

        routeMessage(
          enrichedContent,
          (outgoing) => socketRef.send(outgoing),
          msg.workflowSlug,
          msg.workflowStep,
          msg.agentType,
          ctx.dbSessionId,
          msg.provider,
          taskWatchers,
          isOwner,
        )
        return
      }

      await handleVoiceMessage(ctx, msg)
    } catch {
      // Ignore malformed JSON
    }
  })

  ws.on("close", cleanup)
  ws.on("error", cleanup)
}
