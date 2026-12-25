/** Looking up, counting and ending Deepgram voice sessions. */
import { sessions } from "./deepgram-realtime-state"
import type { DeepgramSession } from "./deepgram-realtime-state"
import { onVoiceSessionEnd } from "./voice-session-end"
import type { VoiceSessionEndReason } from "./voice-session-end"

export function getDeepgramSession(sessionId: string): DeepgramSession | undefined {
  return sessions.get(sessionId)
}

export function finishDeepgramSession(
  sessionId: string,
  reason: VoiceSessionEndReason = "complete",
  userId?: string,
): void {
  const session = sessions.get(sessionId)
  if (!session) return

  onVoiceSessionEnd({
    sessionId,
    engine: "deepgram",
    transcript: session.transcript,
    chatSessionId: session.chatSessionId,
    userId,
    agentSessionId: session.agentSessionId,
    durationMs: Date.now() - session.createdAt,
    reason,
  })

  session.connected = false
  if (session.silenceTimer != null) {
    clearTimeout(session.silenceTimer)
    session.silenceTimer = null
  }
  try {
    session.stt.close()
  } catch {
    /* ignore */
  }
  try {
    session.tts.close()
  } catch {
    /* ignore */
  }
  session.audioBuffer.reset()
  sessions.delete(sessionId)
}

export function endDeepgramSession(
  sessionId: string,
  reason: VoiceSessionEndReason = "complete",
): void {
  const session = sessions.get(sessionId) as
    | (DeepgramSession & { destroy?: (r?: VoiceSessionEndReason) => void })
    | undefined
  if (session?.destroy) {
    session.destroy(reason)
    return
  }
  finishDeepgramSession(sessionId, reason)
}

export function hasActiveDeepgramSession(sessionId: string): boolean {
  const session = sessions.get(sessionId)
  return !!session?.connected
}

/** Get count of active Deepgram sessions. */
export function getActiveDeepgramSessionCount(): number {
  let count = 0
  for (const session of sessions.values()) {
    if (session.connected) count++
  }
  return count
}
