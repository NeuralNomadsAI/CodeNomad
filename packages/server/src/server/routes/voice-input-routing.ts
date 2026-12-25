/**
 * Routes a client's audio and barge-in to whichever voice engine is active.
 * Shared by the voice and TokiDAPP sockets so that neither can miss an engine.
 */
import { TERMINAL_VOICE_ENGINE, getActiveVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { getRealtimeSession, sendAudioChunk } from "../../plugins/tokidapp/concierge/openai-realtime"
import { getOrnithSession, handleOrnithMessage } from "../../plugins/tokidapp/concierge/ornith-realtime"
import { preSessionAudio as deepgramPreSessionAudio, getDeepgramSession } from "../../plugins/tokidapp/concierge/deepgram-realtime"
import { getVoiceSession } from "../../plugins/tokidapp/concierge/voice-speech-orchestrator"

export function routeVoiceAudio(sessionId: string, base64Chunk: string): void {
  const engine = getActiveVoiceEngine(sessionId)
  // Browser tier has no server session — nothing to route audio to.
  if (engine === TERMINAL_VOICE_ENGINE) return

  if (engine === "deepgram") {
    const session = getDeepgramSession(sessionId)
    if (session?.connected) (session as any).sendAudio?.(base64Chunk)
    // Queue in the pre-session buffer until the session is live
    else deepgramPreSessionAudio.enqueue(sessionId, base64Chunk)
  } else if (engine === "ultron" || engine === "local") {
    getVoiceSession(sessionId)?.sendAudio(base64Chunk)
  } else if (engine === "ornith") {
    const session = getOrnithSession(sessionId)
    if (session?.connected) {
      handleOrnithMessage(session, JSON.stringify({ type: "input_audio_buffer.append", audio: base64Chunk }))
    }
  } else {
    sendAudioChunk(sessionId, base64Chunk)
  }
}

/** The microphone was released: have the Ultron or local session answer what it has heard. */
export function finishVoiceInput(sessionId: string): void {
  const session = getVoiceSession(sessionId)
  if (session?.finishInput) session.finishInput()
  else session?.stop()
}

/** Barge-in: cancel the reply being generated or spoken so the user can interrupt. */
export function interruptVoiceResponse(sessionId: string): void {
  const engine = getActiveVoiceEngine(sessionId)

  if (engine === "deepgram") {
    const session = getDeepgramSession(sessionId)
    if (session?.connected && session.responseInProgress) session.responseInProgress = false
  } else if (engine === "ultron" || engine === "local") {
    const session = getVoiceSession(sessionId)
    if (session?.connected) session.stop()
  } else if (engine === "ornith") {
    const session = getOrnithSession(sessionId)
    if (session?.connected && session.responseInProgress) {
      session.responseInProgress = false
      session.pendingResponseQueue.shift()?.()
    }
  } else {
    const session = getRealtimeSession(sessionId)
    if (session?.connected && session.responseInProgress) {
      session.ws.send(JSON.stringify({ type: "response.cancel" }))
      session.responseInProgress = false
      session.pendingResponseQueue.shift()?.()
    }
  }
}
