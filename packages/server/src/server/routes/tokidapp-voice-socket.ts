import { enrichAttachmentWithVision, parseVoiceEngine, parseVoiceLocale, REALTIME_ENABLED, voiceWss } from "./tokidapp-shared"
import { clearActiveVoiceEngine, getActiveVoiceEngine, setActiveVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { WebSocket } from "ws"
import { clearAudioBuffer, commitAudioBuffer, getRealtimeSession, hasEnoughInputAudio, resetInputAudio } from "../../plugins/tokidapp/concierge/openai-realtime"
import { clearEngineAttempts, descendVoiceEngine, markEngineAttempted, startDeepgramVoiceSession, startLocalVoiceSession, startNomadWorksPMAVoiceSession, startUltronVoiceSession, startVoiceRealtimeSession, teardownAllVoiceEngines } from "./tokidapp-voice-engines"
import { createOrnithSession, getOrnithSession } from "../../plugins/tokidapp/concierge/ornith-realtime"
import { getDeepgramSession, preSessionAudio as deepgramPreSessionAudio } from "../../plugins/tokidapp/concierge/deepgram-realtime"
import { injectionDebounceTimers, pendingInjectionPayloads } from "./tokidapp-injection"
import { routeMessage } from "./tokidapp-router"
import { finishVoiceInput, interruptVoiceResponse, routeVoiceAudio } from "./voice-input-routing"
import type { FastifyInstance } from "fastify"
import type { VoiceRealtimeSocket } from "./tokidapp-shared"
import type { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import type { AuthManager } from "../../auth/manager"
import { authenticateVoiceUpgrade } from "./voice-socket-auth"
import { setOwnerSession } from "../ws-socket-registry"
import { handleWorkspaceMessage } from "./socket-workspace-messages"
import type { SocketContext } from "./socket-workspace-messages"

const voiceSockets = new Map<string, VoiceRealtimeSocket>()

function attachVoiceSocket(ws: WebSocket, userId: string) {
  const sessionId = `voice_${userId}`
  // authenticateVoiceUpgrade lets nobody else in
  const isOwner = true
  setOwnerSession(sessionId, isOwner)
  const socketRef: VoiceRealtimeSocket = {
    send: (msg: string) => {
      if (ws.readyState === WebSocket.OPEN) ws.send(msg)
    },
    close: (code?: number, reason?: string) => {
      ws.close(code, reason)
    },
  }

  voiceSockets.set(sessionId, socketRef)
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
    voiceSockets.delete(sessionId)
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
  }

  ws.on("message", async (data, isBinary) => {
    if (isBinary) return
    const raw = typeof data === "string" ? data : data.toString("utf8")
    const trimmed = raw.trim()
    if (!trimmed) return

    try {
      const msg = JSON.parse(trimmed)

      if (msg.type === "ping") {
        socketRef.send(JSON.stringify({ type: "pong", ts: Date.now() }))
        return
      }

      if (msg.type === "cancel") {
        // Cancel the in-progress response on the active engine
        if (getActiveVoiceEngine(sessionId) === "deepgram") {
          const dgSession = getDeepgramSession(sessionId)
          if (dgSession?.connected && dgSession.responseInProgress) {
            dgSession.responseInProgress = false
          }
        } else {
          const sess = getRealtimeSession(sessionId)
          if (sess?.connected && sess.responseInProgress) {
            sess.ws.send(JSON.stringify({ type: "response.cancel" }))
            sess.responseInProgress = false
            // Drain queued responses
            const next = sess.pendingResponseQueue.shift()
            if (next) next()
          }
        }
        socketRef.send(JSON.stringify({ type: "voice_cancelled" }))
        return
      }

      if (msg.type === "voice_start") {
        const engine = parseVoiceEngine(msg.engine)
        console.log("[voice-ws] voice_start received, engine:", engine, "REALTIME_ENABLED:", REALTIME_ENABLED)
        setActiveVoiceEngine(sessionId, engine)
        // A fresh voice_start restarts the descent from the requested tier.
        clearEngineAttempts(sessionId)
        markEngineAttempted(sessionId, engine)

        if (engine === "ultron") {
          await startUltronVoiceSession(
            sessionId,
            msg.voice,
            socketRef,
            typeof msg.tokidappSessionId === "string" ? msg.tokidappSessionId : undefined,
            {
              locale: parseVoiceLocale(msg.locale),
              interpret: Boolean(msg.interpret),
            },
          )
        } else if (engine === "deepgram") {
          // Deepgram engine — requires DEEPGRAM_ENABLED=true + DEEPGRAM_API_KEY
          startDeepgramVoiceSession(
            sessionId,
            msg.voice,
            socketRef,
            typeof msg.tokidappSessionId === "string" ? msg.tokidappSessionId : undefined,
          )
        } else if (engine === "local") {
          // Local engine — whisper.cpp / faster-whisper STT + Piper TTS + Ollama LLM
          startLocalVoiceSession(
            sessionId,
            msg.voice,
            socketRef,
            typeof msg.tokidappSessionId === "string" ? msg.tokidappSessionId : undefined,
            {
              locale: parseVoiceLocale(msg.locale),
              interpret: Boolean(msg.interpret),
            },
          )
        } else if (engine === "ornith") {
          // Ornith 31B-dense engine — self-hosted realtime model
          try {
            const sendToClient = (msg: string) => socketRef.send(msg)
            createOrnithSession(socketRef as unknown as WebSocket, sessionId, {
              voiceId: typeof msg.voice === "string" ? msg.voice : "ornith-default",
              sendToClient,
              locale: parseVoiceLocale(msg.locale),
              interpret: Boolean(msg.interpret),
            })

            // Send voice_ready confirmation
            socketRef.send(JSON.stringify({
              type: "voice_ready",
              voice: msg.voice || "ornith-default",
              engine: "ornith",
              sessionId,
              locale: parseVoiceLocale(msg.locale),
              interpret: Boolean(msg.interpret),
            }))

            // Ornith messages arrive on the same WS — dispatch to handler
            // (handled by the main message loop below)
          } catch (err: any) {
            console.error("[voice-ws] Failed to start ornith voice session:", err?.message)
            socketRef.send(JSON.stringify({
              type: "error",
              content: `Failed to start ornith voice session: ${err?.message}`,
              engine: "ornith",
            }))
          }
        } else if (engine === "nomadworks-pma") {
          // NomadWorks PMA composite voice adapter (OpenAI or Grok/xAI)
          await startNomadWorksPMAVoiceSession(sessionId, msg.voice, socketRef, msg.tokidappSessionId, {
            locale: parseVoiceLocale(msg.locale),
            interpret: Boolean(msg.interpret),
          })
        } else {
          // OpenAI Realtime engine (default, backward-compatible)
          if (REALTIME_ENABLED) {
            startVoiceRealtimeSession(
              sessionId,
              msg.voice,
              socketRef,
              typeof msg.tokidappSessionId === "string" ? msg.tokidappSessionId : undefined,
              typeof msg.agentId === "string" ? msg.agentId : undefined,
              msg.locale,
            )
          } else {
            console.log("[voice-ws] REALTIME_ENABLED is false — descending the fallback chain")
            descendVoiceEngine(
              sessionId,
              "openai",
              socketRef,
              typeof msg.tokidappSessionId === "string" ? msg.tokidappSessionId : undefined,
              "OPENAI_API_KEY missing",
              { voice: msg.voice, locale: parseVoiceLocale(msg.locale), interpret: Boolean(msg.interpret) },
            )
          }
        }
        return
      }

      if (msg.type === "voice_reset") {
        // Client finished playing an AI response — clear any residual audio
        // (echo / background noise captured during playback) so it doesn't
        // get committed as user input.
        console.log("[voice-ws] voice_reset received — clearing audio buffer")
        clearAudioBuffer(sessionId)
        return
      }

      if (msg.type === "voice_interrupt") {
        // Barge-in: cancel the current assistant response so the user can
        // interrupt mid-speech. Clear the audio buffer to discard any
        // residual playback capture.
        interruptVoiceResponse(sessionId)
        clearAudioBuffer(sessionId)
        console.log("[voice-ws] voice_interrupt — cancelled assistant response")
        socketRef.send(JSON.stringify({ type: "voice_interrupted" }))
        return
      }

      if (msg.type === "voice_stop") {
        if (getActiveVoiceEngine(sessionId) === "deepgram") {
          // Deepgram: send audio via pre-session buffer or direct session
          const dgSession = getDeepgramSession(sessionId)
          if (dgSession?.connected) {
            // Session is live — flush any pre-session audio
            const pending = deepgramPreSessionAudio.drain(sessionId)
            for (const chunk of pending) {
              (dgSession as any).sendAudio?.(chunk)
            }
          }
          // Deepgram STT auto-commits on utterance end, so we just acknowledge
          socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
        } else if (getActiveVoiceEngine(sessionId) === "ultron") {
          finishVoiceInput(sessionId)
          socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
        } else if (getActiveVoiceEngine(sessionId) === "local") {
          try {
            finishVoiceInput(sessionId)
          } catch {
            /* non-critical */
          }
          socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
        } else if (getActiveVoiceEngine(sessionId) === "ornith") {
          // Ornith: commit buffered audio for processing
          const ornithSess = getOrnithSession(sessionId)
          if (ornithSess?.connected) {
            // Ornith handles audio commit internally via VAD
            socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
          } else {
            socketRef.send(JSON.stringify({
              type: "voice_cancelled",
              content: "No speech detected. Hold the microphone a little longer.",
            }))
          }
        } else {
          // OpenAI Realtime: commit buffered audio for processing
          if (hasEnoughInputAudio(sessionId)) {
            commitAudioBuffer(sessionId)
          } else {
            resetInputAudio(sessionId)
            socketRef.send(JSON.stringify({
              type: "voice_cancelled",
              content: "No speech detected. Hold the microphone a little longer.",
            }))
          }
        }
        return
      }

      if (msg.type === "voice_disconnect") {
        // Full teardown of the voice session — close every engine, clear
        // audio buffers, and reset state. The WebSocket itself stays open
        // so the client can re-connect with voice_start if needed.
        teardownAllVoiceEngines(sessionId, "complete")
        clearAudioBuffer(sessionId)
        socketRef.send(JSON.stringify({ type: "voice_disconnected" }))
        return
      }

      if (msg.type === "audio" && msg.data) {
        routeVoiceAudio(sessionId, msg.data)
        return
      }

      // ── Voice Socket Message Router ─────────────────────────

      if (handleWorkspaceMessage(ctx, msg)) return

      if (msg.type === "message" && msg.content) {
        // Auto-analyze image attachments via vision API and enrich the context.
        // This runs asynchronously — the Realtime session content is enriched
        // before injection so the AI can "see" images without the user asking.
        const enrichedContent = await enrichAttachmentWithVision(msg.content)

        // Inject the text into the active voice session so the AI can see
        // what the user typed (e.g. file attachments, follow-ups).
        if (getActiveVoiceEngine(sessionId) === "deepgram") {
          const dgSession = getDeepgramSession(sessionId)
          if (dgSession?.connected) {
            ;(dgSession as any).sendMessage?.(enrichedContent)
          }
        } else {
          const rtSession = getRealtimeSession(sessionId)
          if (rtSession?.connected) {
            rtSession.ws.send(JSON.stringify({
              type: "conversation.item.create",
              item: {
                type: "message",
                role: "user",
                content: [{ type: "input_text", text: enrichedContent }],
              },
            }))
            // Trigger a response so the AI processes the text and responds
            if (!rtSession.responseInProgress) {
              rtSession.responseInProgress = true
              rtSession.ws.send(JSON.stringify({ type: "response.create" }))
            } else {
              rtSession.pendingResponseQueue.push(() => {
                rtSession.responseInProgress = true
                rtSession.ws.send(JSON.stringify({ type: "response.create" }))
              })
            }
          }
        }
        routeMessage(
          enrichedContent,
          (outgoing) => socketRef.send(outgoing),
          msg.workflowSlug as string | undefined,
          msg.workflowStep as number | undefined,
          msg.agentType as string | undefined,
          ctx.dbSessionId,
          msg.provider as string | undefined,
          taskWatchers,
          isOwner,
        )
        return
      }

    } catch {
      // Ignore malformed JSON
    }
  })

  ws.on("close", cleanup)
  ws.on("error", cleanup)
}

export function registerVoiceRealtimeWebSocket(
  app: FastifyInstance,
  starGuardJwtHandler?: StarGuardJwtHandler,
  authManager?: AuthManager,
) {
  console.log("[voice-ws] registerVoiceRealtimeWebSocket called, starGuardJwtHandler:", !!starGuardJwtHandler, "cookieAuth:", !!authManager)

  app.server.on("upgrade", (request, socket, head) => {
    const rawUrl = request.url ?? "/"
    let parsed: URL
    try {
      parsed = new URL(rawUrl, "http://localhost")
    } catch {
      return
    }

    if (!parsed.pathname.startsWith("/api/voice/session")) return

    // The JWT is optional: a logged-in tab without sessionStorage's JWT authenticates by session cookie.
    const token = parsed.searchParams.get("token") || ""
    console.log("[voice-ws] upgrade request received, token length:", token.length)

    authenticateVoiceUpgrade(request, token, { starGuardJwtHandler, authManager }).then((result) => {
      if (!result.ok) {
        console.log(`[voice-ws] upgrade refused — ${result.status}`)
        socket.write(result.status === 403 ? "HTTP/1.1 403 Forbidden\r\n\r\n" : "HTTP/1.1 401 Unauthorized\r\n\r\n")
        socket.destroy()
        return
      }
      console.log("[voice-ws] upgrade authenticated via", result.identity.via, "userId:", result.identity.userId)
      voiceWss.handleUpgrade(request, socket, head, (ws) => {
        console.log("[voice-ws] WS upgrade complete, calling attachVoiceSocket")
        attachVoiceSocket(ws, result.identity.userId)
      })
    }).catch((err) => {
      console.log("[voice-ws] auth error:", err?.message || err)
      socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n")
      socket.destroy()
    })
  })
}
