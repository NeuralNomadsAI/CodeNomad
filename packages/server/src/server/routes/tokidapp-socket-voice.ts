/** Voice session control and microphone audio from the TokiDAPP socket. */
import { parseVoiceEngine, parseVoiceLocale, REALTIME_ENABLED } from "./tokidapp-shared"
import { getActiveVoiceEngine, setActiveVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { WebSocket } from "ws"
import { clearAudioBuffer, commitAudioBuffer, hasEnoughInputAudio, resetInputAudio } from "../../plugins/tokidapp/concierge/openai-realtime"
import { startDeepgramVoiceSession, startLocalVoiceSession, startNomadWorksPMAVoiceSession, startUltronVoiceSession, startVoiceRealtimeSession, teardownAllVoiceEngines } from "./tokidapp-voice-engines"
import { createOrnithSession } from "../../plugins/tokidapp/concierge/ornith-realtime"
import { getDeepgramSession, preSessionAudio as deepgramPreSessionAudio } from "../../plugins/tokidapp/concierge/deepgram-realtime"
import { finishVoiceInput, interruptVoiceResponse, routeVoiceAudio } from "./voice-input-routing"
import type { SocketContext } from "./socket-workspace-messages"

/** Handles `msg` if it controls the voice session or carries its audio; otherwise does nothing. */
export async function handleVoiceMessage(ctx: SocketContext, msg: any): Promise<void> {
  const { sessionId, socketRef } = ctx

  if (msg.type === "voice_start") {
    const engine = parseVoiceEngine(msg.engine)
    console.log("[tokidapp-ws] voice_start received, engine:", engine, "REALTIME_ENABLED:", REALTIME_ENABLED)
    setActiveVoiceEngine(sessionId, engine)

    if (engine === "ultron") {
      await startUltronVoiceSession(
        sessionId,
        msg.voice,
        socketRef,
        typeof msg.tokidappSessionId === "string"
          ? msg.tokidappSessionId
          : ctx.dbSessionId ?? undefined,
        {
          locale: parseVoiceLocale(msg.locale),
          interpret: Boolean(msg.interpret),
        },
      )
    } else if (engine === "deepgram") {
      startDeepgramVoiceSession(
        sessionId,
        msg.voice,
        socketRef,
        typeof msg.tokidappSessionId === "string"
          ? msg.tokidappSessionId
          : ctx.dbSessionId ?? undefined,
      )
    } else if (engine === "local") {
      startLocalVoiceSession(
        sessionId,
        msg.voice,
        socketRef,
        typeof msg.tokidappSessionId === "string"
          ? msg.tokidappSessionId
          : ctx.dbSessionId ?? undefined,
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

        socketRef.send(JSON.stringify({
          type: "voice_ready",
          voice: msg.voice || "ornith-default",
          engine: "ornith",
          sessionId,
          locale: parseVoiceLocale(msg.locale),
          interpret: Boolean(msg.interpret),
        }))
      } catch (err: any) {
        console.error("[tokidapp-ws] Failed to start ornith voice session:", err?.message)
        socketRef.send(JSON.stringify({
          type: "error",
          content: `Failed to start ornith voice session: ${err?.message}`,
          engine: "ornith",
        }))
      }
    } else if (engine === "nomadworks-pma") {
      // NomadWorks PMA composite voice adapter (OpenAI or Grok/xAI)
      await startNomadWorksPMAVoiceSession(
        sessionId,
        msg.voice,
        socketRef,
        typeof msg.tokidappSessionId === "string"
          ? msg.tokidappSessionId
          : ctx.dbSessionId ?? undefined,
        {
          locale: parseVoiceLocale(msg.locale),
          interpret: Boolean(msg.interpret),
        },
      )
    } else {
      if (REALTIME_ENABLED) {
        startVoiceRealtimeSession(
          sessionId,
          msg.voice,
          socketRef,
          typeof msg.tokidappSessionId === "string"
            ? msg.tokidappSessionId
            : ctx.dbSessionId ?? undefined,
          typeof msg.agentId === "string" ? msg.agentId : undefined,
          msg.locale,
        )
      } else {
        console.log("[tokidapp-ws] REALTIME_ENABLED is false — falling back to local voice")
        setActiveVoiceEngine(sessionId, "local")
        startLocalVoiceSession(
          sessionId,
          msg.voice || "local",
          socketRef,
          typeof msg.tokidappSessionId === "string"
            ? msg.tokidappSessionId
            : ctx.dbSessionId ?? undefined,
          {
            fallbackFrom: "openai",
            notice: "OPENAI_API_KEY missing — using local Whisper + Piper + Ollama",
          },
        )
      }
    }
    return
  }

  if (msg.type === "voice_interrupt") {
    interruptVoiceResponse(sessionId)
    clearAudioBuffer(sessionId)
    socketRef.send(JSON.stringify({ type: "voice_interrupted" }))
    return
  }

  if (msg.type === "voice_reset") {
    clearAudioBuffer(sessionId)
    return
  }

  if (msg.type === "voice_stop") {
    if (getActiveVoiceEngine(sessionId) === "deepgram") {
      const dgSession = getDeepgramSession(sessionId)
      if (dgSession?.connected) {
        const pending = deepgramPreSessionAudio.drain(sessionId)
        for (const chunk of pending) {
          (dgSession as any).sendAudio?.(chunk)
        }
      }
      socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
    } else if (["ultron", "local"].includes(getActiveVoiceEngine(sessionId))) {
      // Flush STT buffer + commit any pending utterance before ack
      try {
        finishVoiceInput(sessionId)
      } catch {
        /* non-critical */
      }
      socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
    } else if (getActiveVoiceEngine(sessionId) === "ornith") {
      // Ornith: VAD-based auto-commit, just acknowledge
      socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
    } else {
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
    teardownAllVoiceEngines(sessionId, "complete")
    clearAudioBuffer(sessionId)
    socketRef.send(JSON.stringify({ type: "voice_disconnected" }))
    return
  }

  if (msg.type === "audio" && msg.data) {
    routeVoiceAudio(sessionId, msg.data)
  }
}
