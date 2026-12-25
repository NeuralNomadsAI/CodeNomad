/**
 * Deepgram Voice Session Manager — parallel to openai-realtime.ts.
 *
 * Architecture:
 *   Browser Audio → Deepgram Live STT (Nova-3) → Text transcription
 *     → LLM Orchestrator (Ollama primary → Ollama fast → Cloud GPT-4o mini)
 *     → Tool Execution (same registry as OpenAI path)
 *     → Deepgram Aura-2 TTS → Audio back to browser
 *
 * Key differences from OpenAI Realtime path:
 *   - STT, LLM, and TTS are separate services (not a single WS)
 *   - LLM uses OpenAI-compatible chat/completions API (Ollama or cloud)
 *   - Tool calls are parsed from LLM text output (no native function calling in Ollama)
 *   - Audio buffering uses the shared AudioBuffer class
 *
 * Uses the `ws` npm package (not Bun native WebSocket) because Bun's native
 * WebSocket silently drops custom `Authorization` headers.
 *
 * This file creates sessions. Replies are in deepgram-realtime-turn.ts, and
 * session lookup and teardown in deepgram-realtime-lifecycle.ts.
 *
 * @module deepgram-realtime
 */
import { AudioBuffer, PreSessionAudioManager } from "./audio-buffer"
import { sessions, voiceGreetingPlayedForChatSession } from "./deepgram-realtime-state"
import type { ConversationMessage, DeepgramSession } from "./deepgram-realtime-state"
import { DEFAULT_VOICE } from "./deepgram-realtime-config"
import { createDeepgramSTTConnection, createDeepgramTTSConnection, isDeepgramEnabled } from "./deepgram-speech"
import type { DeepgramVoiceId } from "./deepgram-speech"
import type { VoiceSessionEndReason } from "./voice-session-end"
import { buildGreeting, buildSystemPrompt } from "./deepgram-realtime-prompts"
import { createMessage, findMessagesBySession } from "../../../lib/tokidapp-queries"
import { finishDeepgramSession } from "./deepgram-realtime-lifecycle"
import { processUserMessage } from "./deepgram-realtime-turn"
import { openVoiceAgentSession } from "./voice-session-start"
import { sanitizeAsrText, sanitizeSpeechText } from "./speech-sanitize"

export type { DeepgramSession } from "./deepgram-realtime-state"
export {
  endDeepgramSession,
  getActiveDeepgramSessionCount,
  getDeepgramSession,
  hasActiveDeepgramSession,
} from "./deepgram-realtime-lifecycle"

// knowledge-cache is used by the caller to build enrichedInstructions — no direct import needed here

// ── Environment Configuration ───────────────────────────────────

export interface CreateDeepgramSessionParams {
  /** Session ID (typically "voice_<userId>"). */
  sessionId: string
  /** Callback for TTS audio deltas (base64 PCM chunks). */
  onAudioDelta: (base64: string) => void
  /** Callback for text deltas (assistant text or user transcript). */
  onTextDelta: (text: string) => void
  /** Callback for errors. */
  onError: (error: string) => void
  /** Callback when session is ready for audio input. */
  onReady?: () => void
  /** Callback for user speech transcript (ASR output). */
  onUserTranscript?: (text: string) => void
  /** Callback when a response generation is complete. */
  onResponseDone?: () => void
  /** TTS voice override. */
  voice?: DeepgramVoiceId
  /** User ID for safety tracking. */
  userId?: string
  /** Enriched instructions (architecture digest, etc.). */
  enrichedInstructions?: string
  /** StarWorld chat session ID for greeting dedup. */
  chatSessionId?: string
  /** Send messages to the frontend client WebSocket. */
  sendToClient?: (msg: string) => void
}

/**
 * Create a new Deepgram voice session.
 *
 * Initializes STT + TTS connections via S1 modules, sets up the LLM
 * orchestrator with fallback chain, and returns a session handle.
 *
 * @param params - Session configuration
 * @returns DeepgramSession handle with sendAudio(), sendMessage(), destroy()
 */
export async function createDeepgramSession(
  params: CreateDeepgramSessionParams,
): Promise<DeepgramSession> {
  const {
    sessionId,
    onAudioDelta,
    onTextDelta,
    onError,
    onReady,
    onUserTranscript,
    onResponseDone,
    voice = DEFAULT_VOICE,
    userId,
    enrichedInstructions,
    chatSessionId,
    sendToClient,
  } = params

  if (!isDeepgramEnabled()) {
    const msg = "Deepgram is not enabled. Set DEEPGRAM_ENABLED=true and DEEPGRAM_API_KEY in .env."
    console.error("[deepgram-realtime]", msg)
    onError(msg)
    // Return a stub session that never connects
    const stubSTT = createDeepgramSTTConnection({})
    const stubTTS = createDeepgramTTSConnection(voice)
    const session: DeepgramSession = {
      sessionId,
      connected: false,
      stt: stubSTT,
      tts: stubTTS,
      audioBuffer: new AudioBuffer({ label: `dg-stub-${sessionId}` }),
      conversation: [],
      transcript: [],
      voice,
      responseInProgress: false,
      pendingTextInjections: [],
      llmCallCount: 0,
      lastModelUsed: "none",
      createdAt: Date.now(),
    }
    return session
  }

  // Build system prompt
  const systemPrompt = buildSystemPrompt(enrichedInstructions)

  // Initialize conversation with system message
  // Load previous conversation for cross-session continuity
  let previousMessages: Array<{ role: string; content: string }> = []
  if (chatSessionId) {
    try {
      const dbMessages = await findMessagesBySession(chatSessionId)
      previousMessages = dbMessages
        .map(m => ({ role: m.role.toLowerCase(), content: m.content })) // stored as "USER"
        .filter(m => m.role === "user" || m.role === "assistant")
        .slice(-50) // Last 50 messages for LLM context
      console.log(`[deepgram-realtime] Loaded ${previousMessages.length} previous messages for chat session ${chatSessionId}`)
    } catch (err) {
      console.error("[deepgram-realtime] Failed to load previous messages:", err)
    }
  }

  // Initialize conversation with system message + previous context
  const conversation: ConversationMessage[] = [
    { role: "system", content: systemPrompt, timestamp: Date.now() },
    ...previousMessages.map(m => ({
      role: m.role as "user" | "assistant",
      content: m.content,
      timestamp: Date.now(), // Approximate timestamp for historical messages
    })),
  ]

  // Create audio buffer
  const audioBuffer = new AudioBuffer({
    label: `dg-stt-${sessionId}`,
    minBytes: 4800, // 100ms minimum
  })

  // Track whether greeting has been sent for this chat session
  const greetKey = (chatSessionId || "").trim() || sessionId

  // Create Deepgram STT connection
  let pendingDeepgramUtterance = ""
  const DEEPGRAM_SILENCE_TIMEOUT_MS = 4000

  /** Record a final transcript once, as it arrives: client, transcript, LLM context and DB. */
  function recordUserSpeech(text: string) {
    onUserTranscript?.(text)
    session.transcript.push(`[user] ${text}`)
    session.conversation.push({ role: "user", content: text, timestamp: Date.now() })

    // Persist user message to DB (fire-and-forget)
    if (session.chatSessionId) {
      const msgId = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`
      createMessage({ id: msgId, sessionId: session.chatSessionId, role: "user", content: text }).catch((err) => {
        console.error("[deepgram-realtime] Failed to persist user transcript:", err.message)
      })
    }
  }

  /** Answer everything said since the last pause. The speech itself is already recorded. */
  function commitDeepgramUtterance() {
    const utterance = pendingDeepgramUtterance
    pendingDeepgramUtterance = ""
    if (!utterance) return

    console.log("[deepgram-realtime] Silence-committed transcript:", utterance.slice(0, 120))
    processUserMessage(session, utterance, onAudioDelta, onTextDelta, onError, onResponseDone)
  }

  function resetDeepgramSilenceTimer() {
    if (session.silenceTimer != null) {
      clearTimeout(session.silenceTimer)
      session.silenceTimer = null
    }
    session.silenceTimer = setTimeout(() => {
      session.silenceTimer = null
      if (pendingDeepgramUtterance.trim()) {
        console.log(`[deepgram-realtime] Silence timeout (${DEEPGRAM_SILENCE_TIMEOUT_MS}ms), committing pending utterance`)
        commitDeepgramUtterance()
      }
    }, DEEPGRAM_SILENCE_TIMEOUT_MS)
  }

  const stt = createDeepgramSTTConnection({
    onTranscript: (text, isFinal) => {
      if (!isFinal) return // Only process final transcripts

      const sanitized = sanitizeAsrText(text)
      if (!sanitized.trim()) return

      // Deepgram finalizes long speech in segments; the pause ends the utterance, not the segment
      pendingDeepgramUtterance = `${pendingDeepgramUtterance} ${sanitized}`.trim()
      resetDeepgramSilenceTimer()

      console.log("[deepgram-realtime] User transcript:", sanitized.slice(0, 120))
      recordUserSpeech(sanitized)

      // Do NOT process through LLM yet — wait for silence timeout
    },
    onUtteranceEnd: () => {
      console.log("[deepgram-realtime] Utterance end for session:", sessionId)
      // Start/restart silence countdown; commit after 4s of no new speech
      resetDeepgramSilenceTimer()
    },
    onError: (err) => {
      console.error("[deepgram-realtime] STT error:", err.message)
      onError(`STT error: ${err.message}`)
    },
    onClose: (code) => {
      console.log("[deepgram-realtime] STT closed, code:", code)
      if (code !== 1000) {
        // Abnormal close — try to reconnect
        console.warn("[deepgram-realtime] STT abnormal close, session may need recreation")
      }
    },
  })

  // Create Deepgram TTS connection
  const tts = createDeepgramTTSConnection(voice, {
    onAudio: (base64Chunk) => {
      onAudioDelta(base64Chunk)
    },
    onFlushed: () => {
      // Audio flush complete
    },
    onError: (err) => {
      console.error("[deepgram-realtime] TTS error:", err.message)
      onError(`TTS error: ${err.message}`)
    },
    onClose: (code) => {
      console.log("[deepgram-realtime] TTS closed, code:", code)
    },
  })

  // Build session object
  const session: DeepgramSession = {
    sessionId,
    connected: true,
    stt,
    tts,
    audioBuffer,
    conversation,
    transcript: [],
    voice,
    responseInProgress: false,
    pendingTextInjections: [],
    llmCallCount: 0,
    lastModelUsed: "none",
    sendToClient,
    chatSessionId,
    enrichedInstructions,
    createdAt: Date.now(),
  }

  sessions.set(sessionId, session)
  console.log("[deepgram-realtime] Session created:", sessionId, "voice:", voice)

  // Open the accounting row alongside the session. Fire-and-forget.
  // model stays null: this engine resolves its LLM per turn through a fallback
  // chain, so there is no single model to name at connect.
  void openVoiceAgentSession({
    chatSessionId,
    engine: "deepgram",
  }).then((agentSessionId) => {
    if (agentSessionId) session.agentSessionId = agentSessionId
  })

  // Play greeting
  if (!voiceGreetingPlayedForChatSession.has(greetKey)) {
    voiceGreetingPlayedForChatSession.add(greetKey)

    const greetingText = buildGreeting(enrichedInstructions, chatSessionId)
    // Add greeting to conversation and synthesize via TTS
    session.conversation.push({
      role: "assistant",
      content: greetingText,
      timestamp: Date.now(),
    })
    session.transcript.push(`[assistant] ${sanitizeSpeechText(greetingText)}`)

    // Send greeting text to client
    onTextDelta(greetingText)
    // Synthesize greeting audio
    tts.speak(greetingText)
    tts.flush()

    // Signal ready after greeting audio is sent
    setTimeout(() => onReady?.(), 200)
  } else {
    // No greeting needed — signal ready immediately
    onReady?.()
  }

  // Expose session methods via the object
  const sessionWithMethods = session as DeepgramSession & {
    sendAudio: (base64Chunk: string) => void
    sendMessage: (text: string) => void
    destroy: () => void
    injectText: (text: string) => void
  }

  /**
   * Send an audio chunk to Deepgram STT for transcription.
   */
  sessionWithMethods.sendAudio = (base64Chunk: string) => {
    if (!session.connected) {
      console.warn("[deepgram-realtime] sendAudio dropped — session not connected")
      return
    }
    audioBuffer.addChunk(base64Chunk)
    stt.sendAudio(base64Chunk)
  }

  /**
   * Send a text message directly to the LLM (voice-chat union).
   * Bypasses STT — text is injected as a user message.
   */
  sessionWithMethods.sendMessage = (text: string) => {
    if (!session.connected) {
      console.warn("[deepgram-realtime] sendMessage dropped — session not connected")
      return
    }

    const sanitized = text.trim()
    if (!sanitized) return

    console.log("[deepgram-realtime] Text injection:", sanitized.slice(0, 120))

    // Add to conversation context
    session.conversation.push({
      role: "user",
      content: sanitized,
      timestamp: Date.now(),
    })
    session.transcript.push(`[user:text] ${sanitized}`)

    // Process through LLM
    processUserMessage(session, sanitized, onAudioDelta, onTextDelta, onError, onResponseDone)
  }

  /**
   * Inject text into the conversation context without triggering LLM processing.
   * Used for text typed during voice sessions that should be visible in context
   * but not immediately responded to.
   */
  sessionWithMethods.injectText = (text: string) => {
    const sanitized = text.trim()
    if (!sanitized) return
    session.pendingTextInjections.push(sanitized)
  }

  /**
   * Destroy the session — close STT/TTS connections, clean up state.
   */
  sessionWithMethods.destroy = (reason: VoiceSessionEndReason = "complete") => {
    finishDeepgramSession(sessionId, reason, userId)
  }

  return sessionWithMethods as DeepgramSession
}

// ── Pre-session Audio Manager (exported for WS handler) ────────

export const preSessionAudio = new PreSessionAudioManager(256)
