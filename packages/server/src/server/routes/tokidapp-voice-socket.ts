import type { FastifyInstance } from "fastify"
import { REALTIME_ENABLED, STARGUARD_BASE, WORKSPACE_ROOT, enrichAttachmentWithVision, isWsTransportSessionKey, parseVoiceEngine, parseVoiceLocale, resolveStarworldSessionId, sendOrchestratorStateForSession, voiceWss } from "./tokidapp-shared"
import type { VoiceRealtimeSocket } from "./tokidapp-shared"
import type { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { isOwnerIdentity } from "../../auth/owner-allowlist"
import { TERMINAL_VOICE_ENGINE, clearActiveVoiceEngine, getActiveVoiceEngine, setActiveVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { WebSocket } from "ws"
import { bridge } from "./nomadworks-bridge"
import { clearAudioBuffer, commitAudioBuffer, getRealtimeSession, hasEnoughInputAudio, resetInputAudio, sendAudioChunk } from "../../plugins/tokidapp/concierge/openai-realtime"
import { clearEngineAttempts, descendVoiceEngine, markEngineAttempted, startDeepgramVoiceSession, startLocalVoiceSession, startNomadWorksPMAVoiceSession, startUltronVoiceSession, startVoiceRealtimeSession, teardownAllVoiceEngines } from "./tokidapp-voice-engines"
import { createOrnithSession, getOrnithSession, handleOrnithMessage } from "../../plugins/tokidapp/concierge/ornith-realtime"
import { preSessionAudio as deepgramPreSessionAudio, getDeepgramSession } from "../../plugins/tokidapp/concierge/deepgram-realtime"
import { getVoiceSession } from "../../plugins/tokidapp/concierge/voice-speech-orchestrator"
import { gitCommitPush, triggerVercelDeploy } from "../../plugins/tokidapp/concierge/codebase-tools"
import { handleOrchestrateMessage } from "./tokidapp-orchestrate"
import { injectionDebounceTimers, pendingInjectionPayloads } from "./tokidapp-injection"
import { resolveApproval, submitApprovalDecision } from "../../plugins/tokidapp/orchestrator/approval-queue"
import { resolvePrompt } from "../../plugins/tokidapp/concierge/interactive-session"
import { routeMessage } from "./tokidapp-router"

const voiceSockets = new Map<string, VoiceRealtimeSocket>()

function attachVoiceSocket(ws: WebSocket, userId: string) {
  const sessionId = `voice_${userId}`
  const socketRef: VoiceRealtimeSocket = {
    send: (msg: string) => {
      if (ws.readyState === WebSocket.OPEN) ws.send(msg)
    },
    close: (code?: number, reason?: string) => {
      ws.close(code, reason)
    },
  }

  voiceSockets.set(sessionId, socketRef)
  const orchestratorSessions = new Map<string, string>()
  const taskWatchers = new Map<string, () => void>()
  let dbSessionId: string | null = null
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
        if (getActiveVoiceEngine(sessionId) === "deepgram") {
          const dgSession = getDeepgramSession(sessionId)
          if (dgSession?.connected && dgSession.responseInProgress) {
            dgSession.responseInProgress = false
          }
        } else if (getActiveVoiceEngine(sessionId) === "ultron") {
          const ultronSession = getVoiceSession(sessionId)
          if (ultronSession?.connected) ultronSession.stop()
        } else if (getActiveVoiceEngine(sessionId) === "local") {
          const localSession = getVoiceSession(sessionId)
          if (localSession?.connected) {
            localSession.stop()
          }
        } else if (getActiveVoiceEngine(sessionId) === "ornith") {
          const ornithSess = getOrnithSession(sessionId)
          if (ornithSess?.connected && ornithSess.responseInProgress) {
            ornithSess.responseInProgress = false
            const next = ornithSess.pendingResponseQueue.shift()
            if (next) next()
          }
        } else {
          const sess = getRealtimeSession(sessionId)
          if (sess && sess.responseInProgress) {
            sess.ws.send(JSON.stringify({ type: "response.cancel" }))
            sess.responseInProgress = false
            // Drain any queued responses
            const next = sess.pendingResponseQueue.shift()
            if (next) next()
          }
        }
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
          getVoiceSession(sessionId)?.stop()
          socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
        } else if (getActiveVoiceEngine(sessionId) === "local") {
          const localSess = getVoiceSession(sessionId)
          try {
            localSess?.stop?.()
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
        // Browser tier has no server session — nothing to route audio to.
        if (getActiveVoiceEngine(sessionId) === TERMINAL_VOICE_ENGINE) return
        if (getActiveVoiceEngine(sessionId) === "deepgram") {
          // Deepgram: route audio directly to the STT connection
          const dgSession = getDeepgramSession(sessionId)
          if (dgSession?.connected) {
            ;(dgSession as any).sendAudio?.(msg.data)
          } else {
            // Queue in pre-session buffer until session is live
            deepgramPreSessionAudio.enqueue(sessionId, msg.data)
          }
        } else if (getActiveVoiceEngine(sessionId) === "ultron") {
          const ultronSession = getVoiceSession(sessionId)
          ultronSession?.sendAudio(msg.data)
        } else if (getActiveVoiceEngine(sessionId) === "local") {
          // Local engine: route audio to the orchestrator session
          const localSession = getVoiceSession(sessionId)
          if (localSession) {
            localSession.sendAudio(msg.data)
          }
        } else if (getActiveVoiceEngine(sessionId) === "ornith") {
          // Ornith: route audio to the ornith session
          const ornithSess = getOrnithSession(sessionId)
          if (ornithSess?.connected) {
            // Audio is handled via handleAudioBuffer → handleAudioCommit
            handleOrnithMessage(ornithSess, JSON.stringify({
              type: "input_audio_buffer.append",
              audio: msg.data,
            }))
          }
        } else {
          // OpenAI Realtime: buffer audio chunks
          sendAudioChunk(sessionId, msg.data)
        }
        return
      }

      // ── Voice Socket Message Router ─────────────────────────

      if (msg.type === "session_bind" && msg.sessionId) {
        const candidate = String(msg.sessionId).trim()
        if (!candidate || isWsTransportSessionKey(candidate)) {
          socketRef.send(JSON.stringify({
            type: "error",
            content: "session_bind requires StarWorld DB sessionId",
          }))
          return
        }
        dbSessionId = candidate
        socketRef.send(JSON.stringify({ type: "session_bound", sessionId: candidate }))
        return
      }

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
          dbSessionId,
          msg.provider as string | undefined,
          taskWatchers,
        )
        return
      }

      if (msg.type === "orchestrate" && msg.intent) {
        handleOrchestrateMessage(
          sessionId,
          dbSessionId,
          msg.intent as string,
          (msg.context as Record<string, unknown>) || {},
          socketRef,
          orchestratorSessions,
        )
        return
      }

      if (msg.type === "approval_decision" && msg.approvalId) {
        ;(async () => {
          const decision = msg.decision as string
          if (decision === "approve" || decision === "reject") {
            resolveApproval(
              msg.approvalId as string,
              decision === "approve" ? "approved" : "rejected",
            )
            await submitApprovalDecision(
              msg.approvalId as string,
              decision as "approve" | "reject",
              msg.comment as string | undefined,
            )
            socketRef.send(JSON.stringify({
              type: "approval_update",
              approvalId: msg.approvalId,
              status: decision === "approve" ? "APPROVED" : "REJECTED",
            }))
          }
        })()
        return
      }

      if (msg.type === "dag_query") {
        ;(async () => {
          await sendOrchestratorStateForSession(sessionId, dbSessionId, orchestratorSessions, socketRef)
        })()
        return
      }

      if (msg.type === "deploy" && msg.commitMsg) {
        ;(async () => {
          const gitResult = await gitCommitPush(msg.commitMsg, WORKSPACE_ROOT, STARGUARD_BASE, (outgoing) => socketRef.send(outgoing))
          socketRef.send(JSON.stringify({ type: "deploy_status", status: "committed", commitMsg: msg.commitMsg, commitHash: gitResult }))
          const deployResult = await triggerVercelDeploy(WORKSPACE_ROOT, (outgoing) => socketRef.send(outgoing))
          socketRef.send(JSON.stringify({ type: "deploy_status", status: deployResult.includes("failed") ? "failed" : "building", logs: deployResult }))
        })()
        return
      }

      if (msg.type === "nomadworks_invoke") {
        ;(async () => {
          try {
            const starworldSessionId = resolveStarworldSessionId(dbSessionId)
            if (!starworldSessionId) {
              socketRef.send(JSON.stringify({
                type: "error",
                content: "StarWorld session not bound. Reconnect TokiDAPP from StarGuard.",
              }))
              return
            }
            const result = await bridge.createTaskFile({
              intent: msg.intent || "",
              agentType: msg.agentType || "developer",
              context: (msg.context as Record<string, unknown>) || {},
              sessionId: starworldSessionId,
              complexity: msg.complexity as "tiny" | "standard" | "complex" | undefined,
            })
            socketRef.send(JSON.stringify({ type: "nomadworks_task_status", ...result, status: "created" }))

            // Start watching for task status changes and stream updates back to client.
            // onStatus auto-evicts from taskWatchers; signal enables AbortController cleanup.
            const unwatch = bridge.watchTask(
              result.taskId,
              (outgoing) => socketRef.send(outgoing),
              () => { taskWatchers?.delete(result.taskId) },
            )
            taskWatchers?.set(result.taskId, unwatch)
          } catch (err) {
            socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_invoke failed: ${(err as Error).message}` }))
          }
        })()
        return
      }

      if (msg.type === "nomadworks_status") {
        ;(async () => {
          try {
            const status = await bridge.readTaskStatus(msg.taskId as string)
            if (status) {
              socketRef.send(JSON.stringify({ type: "nomadworks_task_status", ...status }))
            } else {
              socketRef.send(JSON.stringify({ type: "error", content: `Task ${msg.taskId} not found` }))
            }
          } catch (err) {
            socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_status failed: ${(err as Error).message}` }))
          }
        })()
        return
      }

      if (msg.type === "nomadworks_list") {
        ;(async () => {
          try {
            const sessionId = msg.sessionId as string | undefined
            const tasks = await bridge.listTasks(sessionId)
            socketRef.send(JSON.stringify({
              type: "nomadworks_list",
              tasks,
            }))
          } catch (err) {
            socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_list failed: ${(err as Error).message}` }))
          }
        })()
        return
      }

      if (msg.type === "interactive_response") {
        if (!msg.promptId || typeof msg.promptId !== "string") {
          socketRef.send(JSON.stringify({ type: "error", content: "interactive_response requires promptId" }))
          return
        }
        try {
          const resolved = resolvePrompt(msg.promptId, (msg.response as Record<string, unknown>) || {})
          socketRef.send(JSON.stringify({
            type: "interactive_response_ack",
            promptId: msg.promptId,
            status: resolved ? "resolved" : "not_found",
          }))
        } catch (err) {
          socketRef.send(JSON.stringify({
            type: "error",
            content: `interactive_response failed: ${(err as Error).message}`,
          }))
        }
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
) {
  console.log("[voice-ws] registerVoiceRealtimeWebSocket called, starGuardJwtHandler:", !!starGuardJwtHandler)

  app.server.on("upgrade", (request, socket, head) => {
    const rawUrl = request.url ?? "/"
    let parsed: URL
    try {
      parsed = new URL(rawUrl, "http://localhost")
    } catch {
      return
    }

    if (!parsed.pathname.startsWith("/api/voice/session")) return

    const token = parsed.searchParams.get("token") || ""
    // Only log token prefix in development; in production log length only to avoid leaking partial tokens
    const tokenInfo = process.env.NODE_ENV === "production"
      ? `token length: ${token.length}`
      : `token length: ${token.length}, token prefix: ${token.substring(0, 20)}...`
    console.log("[voice-ws] upgrade request received,", tokenInfo)
    if (!token) {
      console.log("[voice-ws] no token — 401")
      socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n")
      socket.destroy()
      return
    }

    if (starGuardJwtHandler) {
      console.log("[voice-ws] JWT handler enabled, verifying token...")
      starGuardJwtHandler.verify(token).then((payload) => {
        if (!payload) {
          console.log("[voice-ws] JWT verification returned null — 401")
          socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n")
          socket.destroy()
          return
        }
        if (!isOwnerIdentity(payload)) {
          console.log("[voice-ws] voice session requires owner identity — 403")
          socket.write("HTTP/1.1 403 Forbidden\r\n\r\n")
          socket.destroy()
          return
        }
        console.log("[voice-ws] JWT verified OK, userId:", payload.userId)
        voiceWss.handleUpgrade(request, socket, head, (ws) => {
          console.log("[voice-ws] WS upgrade complete, calling attachVoiceSocket")
          attachVoiceSocket(ws, payload.userId)
        })
      }).catch((err) => {
        console.log("[voice-ws] JWT verification error:", err?.message || err)
        socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n")
        socket.destroy()
      })
      return
    }

    console.log("[voice-ws] no JWT handler — refusing voice session upgrade")
    socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n")
    socket.destroy()
  })
}
