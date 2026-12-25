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
 * @module deepgram-realtime
 */
import { AudioBuffer, PreSessionAudioManager } from "./audio-buffer"
import { callLLMWithFallback } from "./deepgram-realtime-llm"
import type { ChatMessage } from "./deepgram-realtime-llm"
import { sessions, voiceGreetingPlayedForChatSession } from "./deepgram-realtime-state"
import type { ConversationMessage, DeepgramSession, MessageRole } from "./deepgram-realtime-state"
import { DEFAULT_VOICE, STARGUARD_BASE, WORKSPACE_ROOT } from "./deepgram-realtime-config"
import { createDeepgramSTTConnection, createDeepgramTTSConnection, isDeepgramEnabled } from "./deepgram-speech"
import type { DeepgramVoiceId } from "./deepgram-speech"
import { TOOL_TIMEOUT_MS, executeTool } from "./deepgram-realtime-exec"
import { onVoiceSessionEnd } from "./voice-session-end"
import type { VoiceSessionEndReason } from "./voice-session-end"
import { bridge } from "../../../server/routes/nomadworks-bridge"
import { buildGreeting, buildSystemPrompt } from "./deepgram-realtime-prompts"
import { createMessage, findMessagesBySession } from "../../../lib/tokidapp-queries"
import { detectHandover } from "./deepgram-realtime-handover"
import { meterVoiceTurn } from "../../../lib/ai-usage"
import { openVoiceAgentSession } from "./voice-session-start"
import { sanitizeAsrText, sanitizeSpeechText } from "./speech-sanitize"
import { tools } from "./deepgram-realtime-tools"

export type { DeepgramSession } from "./deepgram-realtime-state"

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
      const dbMessages = await findMessagesBySession(sessionId)
      previousMessages = dbMessages
        .filter(m => m.role === "user" || m.role === "assistant")
        .slice(-50) // Last 50 messages for LLM context
        .map(m => ({ role: m.role, content: m.content }))
      console.log(`[deepgram-realtime] Loaded ${previousMessages.length} previous messages for session ${sessionId}`)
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

// ── LLM Processing Pipeline ────────────────────────────────────

/**
 * Process a user message through the full LLM pipeline:
 * 1. Build conversation context
 * 2. Call LLM with fallback chain
 * 3. Parse tool calls if any
 * 4. Execute tools and feed results back
 * 5. Synthesize final response via TTS
 */
async function processUserMessage(
  session: DeepgramSession,
  userText: string,
  onAudioDelta: (base64: string) => void,
  onTextDelta: (text: string) => void,
  onError: (error: string) => void,
  onResponseDone?: () => void,
): Promise<void> {
  if (session.responseInProgress) {
    // Callers have already added the message to the conversation; answer it after this reply.
    console.log("[deepgram-realtime] Response already in progress for session:", session.sessionId)
    session.unansweredText = `${session.unansweredText ?? ""} ${userText}`.trim()
    return
  }

  session.responseInProgress = true
  const turn = Symbol("turn")
  session.currentTurn = turn
  let turnStart = session.conversation.length

  try {
    // Inject any pending text injections into context
    while (session.pendingTextInjections.length > 0) {
      const injection = session.pendingTextInjections.shift()!
      session.conversation.push({
        role: "user",
        content: injection,
        timestamp: Date.now(),
      })
    }

    turnStart = session.conversation.length

    // Check for handover request
    const handover = detectHandover(userText)
    if (handover.isHandover && handover.targetAgent) {
      console.log("[deepgram-realtime] Handover detected to:", handover.targetAgent)
      const handoverResult = await handleHandover(session, handover.targetAgent)
      session.conversation.push({
        role: "assistant",
        content: handoverResult,
        timestamp: Date.now(),
      })
      session.transcript.push(`[assistant] ${sanitizeSpeechText(handoverResult)}`)
      onTextDelta(handoverResult)
      session.tts.speak(handoverResult)
      session.tts.flush()
      session.responseInProgress = false
      onResponseDone?.()
      return
    }

    // Build messages for LLM (include only recent context to avoid token limits)
    const maxContextMessages = 30
    const recentConversation = session.conversation.slice(-maxContextMessages)
    const llmMessages: ChatMessage[] = recentConversation.map((m) => ({
      role: m.role,
      content: m.content,
    }))

    // Call LLM with fallback
    const llmResponse = await callLLMWithFallback(llmMessages, tools)
    session.llmCallCount++
    session.lastModelUsed = llmResponse.model

    // Model comes off the response, not the session — the fallback chain may
    // have landed on a different provider than the previous turn did.
    // No requestId — deliberately. See resolveRequestId in lib/ai-usage: a
    // fetch reply has no redelivery path, and this chain's primary provider
    // numbers responses `chatcmpl-<0..999>`, which as a key would collide
    // within tens of turns and read as "already recorded".
    meterVoiceTurn({
      ctx: session,
      modelId: llmResponse.model,
      provider: "deepgram",
      usage: llmResponse.usage,
      promptText: llmMessages.map((m) => m.content).join("\n"),
      completionText: llmResponse.content,
    })

    // Process tool calls if any
    if (llmResponse.toolCalls.length > 0) {
      // Add assistant message with tool calls to conversation
      const assistantContent = llmResponse.content || ""
      if (assistantContent) {
        session.conversation.push({
          role: "assistant",
          content: assistantContent,
          timestamp: Date.now(),
        })

        // Persist assistant response to DB (fire-and-forget)
        if (session.chatSessionId) {
          const msgId = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`
          createMessage({ id: msgId, sessionId: session.chatSessionId!, role: "assistant", content: assistantContent }).catch((err) => {
            console.error("[deepgram-realtime] Failed to persist assistant response:", err.message)
          })
        }

        session.transcript.push(`[assistant] ${sanitizeSpeechText(assistantContent)}`)
        onTextDelta(assistantContent)
      }

      // Execute each tool call
      for (const toolCall of llmResponse.toolCalls) {
        console.log("[deepgram-realtime] Tool call:", toolCall.name)

        const toolResult = await Promise.race([
          executeTool(toolCall.name, toolCall.arguments, {
            workspaceRoot: WORKSPACE_ROOT,
            starguardBase: STARGUARD_BASE,
            sessionId: session.sessionId,
            sendFn: (msg: string) => session.sendToClient?.(msg),
          }),
          new Promise<string>((resolve) =>
            setTimeout(
              () => resolve(JSON.stringify({
                error: true,
                type: "timeout",
                message: `Tool "${toolCall.name}" timed out after ${TOOL_TIMEOUT_MS / 1000}s.`,
              })),
              TOOL_TIMEOUT_MS,
            ),
          ),
        ])

        // Add tool result to conversation context
        session.conversation.push({
          role: "assistant" as MessageRole,
          content: `[Tool Result: ${toolCall.name}]\n${toolResult.slice(0, 2000)}`,
          timestamp: Date.now(),
        })

        // Persist tool result to DB (fire-and-forget)
        if (session.chatSessionId) {
          const msgId = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`
          createMessage({ id: msgId, sessionId: session.chatSessionId!, role: "tool", content: `[Tool Result: ${toolCall.name}]\n${toolResult.slice(0, 500)}` }).catch((err) => {
            console.error("[deepgram-realtime] Failed to persist tool result:", err.message)
          })
        }

        // Send tool result to client for UI rendering
        try {
          const parsedResult = JSON.parse(toolResult)
          if (parsedResult.type === "builder" && parsedResult.content) {
            session.sendToClient?.(JSON.stringify({
              type: "tool_result",
              id: toolCall.id,
              tool: toolCall.name,
              status: "complete",
              summary: parsedResult.title || "Generated UI",
              uiResource: {
                type: "builder",
                content: JSON.stringify(parsedResult.content),
                title: parsedResult.title,
              },
            }))
          } else if (parsedResult.type === "generate_file_result") {
            session.sendToClient?.(JSON.stringify({
              type: "tool_result",
              id: toolCall.id,
              tool: toolCall.name,
              status: "complete",
              summary: `Generated file: ${parsedResult.fileName}`,
              generatedFiles: [{
                url: parsedResult.url,
                fileName: parsedResult.fileName,
                fileSize: parsedResult.fileSize || 0,
                mimeType: parsedResult.mimeType || "text/plain",
              }],
            }))
          }
        } catch {
          // Not a structured result — continue
        }
      }

      // After tool execution, call LLM again to generate final response
      const followUpMessages: ChatMessage[] = session.conversation.slice(-maxContextMessages).map((m) => ({
        role: m.role as "system" | "user" | "assistant",
        content: m.content,
      }))

      const followUpResponse = await callLLMWithFallback(followUpMessages, tools)
      session.llmCallCount++

      // The post-tool synthesis is a second billable generation, not part of the first.
      meterVoiceTurn({
        ctx: session,
        modelId: followUpResponse.model,
        provider: "deepgram",
        eventType: "TOOL_CALL",
        usage: followUpResponse.usage,
        promptText: followUpMessages.map((m) => m.content).join("\n"),
        completionText: followUpResponse.content,
      })

      if (followUpResponse.content) {
        session.conversation.push({
          role: "assistant",
          content: followUpResponse.content,
          timestamp: Date.now(),
        })
        session.transcript.push(`[assistant] ${sanitizeSpeechText(followUpResponse.content)}`)
        onTextDelta(followUpResponse.content)

        // Synthesize speech
        session.tts.speak(followUpResponse.content)
        session.tts.flush()
      }
    } else if (llmResponse.content) {
      // No tool calls — just text response
      session.conversation.push({
        role: "assistant",
        content: llmResponse.content,
        timestamp: Date.now(),
      })

      // Persist assistant response to DB (fire-and-forget)
      if (session.chatSessionId) {
        const msgId = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`
        createMessage({ id: msgId, sessionId: session.chatSessionId!, role: "assistant", content: llmResponse.content }).catch((err) => {
          console.error("[deepgram-realtime] Failed to persist assistant text response:", err.message)
        })
      }

      session.transcript.push(`[assistant] ${sanitizeSpeechText(llmResponse.content)}`)
      onTextDelta(llmResponse.content)

      // Synthesize speech
      session.tts.speak(llmResponse.content)
      session.tts.flush()
    }
  } catch (err) {
    const errorMsg = `Error processing message: ${(err as Error).message}`
    console.error("[deepgram-realtime]", errorMsg)
    onError(errorMsg)

    // Try to speak the error
    try {
      session.tts.speak("I encountered an error processing that. Please try again.")
      session.tts.flush()
    } catch { /* non-critical */ }
  } finally {
    onResponseDone?.()
    if (session.currentTurn === turn) {
      session.responseInProgress = false
      // Speech that arrived during the reply comes after it, or the LLM would see it as answered
      const added = session.conversation.splice(turnStart)
      session.conversation.push(...added.filter((m) => m.role !== "user"), ...added.filter((m) => m.role === "user"))

      const next = session.unansweredText
      session.unansweredText = undefined
      if (next && sessions.get(session.sessionId) === session) {
        void processUserMessage(session, next, onAudioDelta, onTextDelta, onError, onResponseDone)
      }
    }
  }
}

// ── Agent Handover ─────────────────────────────────────────────

/**
 * Handle agent handover request. Creates a NomadWorks task and preserves
 * conversation context for the target agent.
 */
async function handleHandover(
  session: DeepgramSession,
  targetAgent: string,
): Promise<string> {
  console.log("[deepgram-realtime] Handing over to agent:", targetAgent)

  // Build context from conversation
  const conversationSummary = session.conversation
    .filter((m) => m.role !== "system")
    .map((m) => `${m.role}: ${m.content}`)
    .join("\n")
    .slice(-2000)

  // Create NomadWorks task for the handover
  try {
    const result = await bridge.createTaskFile({
      intent: `Voice handover from Deepgram session ${session.sessionId} to ${targetAgent}`,
      agentType: targetAgent.toLowerCase().replace(/\s+/g, "_"),
      context: {
        conversationHistory: conversationSummary,
        source: "deepgram-voice-handover",
        sessionId: session.sessionId,
      },
      complexity: "standard",
      sessionId: session.sessionId,
    })

    return `I've handed this conversation over to the ${targetAgent}. ` +
      `They have the full conversation context. ` +
      `Task ${result.taskId} has been created. ` +
      `Is there anything else you'd like me to help with while they work?`
  } catch (err) {
    console.error("[deepgram-realtime] Handover failed:", err)
    return `I tried to hand over to the ${targetAgent}, but encountered an issue. ` +
      `Let me continue helping you directly. What do you need?`
  }
}

// ── Session Management ─────────────────────────────────────────

export function getDeepgramSession(sessionId: string): DeepgramSession | undefined {
  return sessions.get(sessionId)
}

function finishDeepgramSession(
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

// ── Pre-session Audio Manager (exported for WS handler) ────────

export const preSessionAudio = new PreSessionAudioManager(256)
