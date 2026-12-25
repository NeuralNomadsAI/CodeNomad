import { TERMINAL_VOICE_ENGINE, describeFallback, getNextFallbackEngine, getVoiceFallbackChain, isVoiceFallbackError, setActiveVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { REALTIME_ENABLED, type VoiceEngine } from "./tokidapp-shared"
import type { VoiceSessionEndReason } from "../../plugins/tokidapp/concierge/voice-session-end"
import { buildAgentPersonaInstructions } from "../../plugins/tokidapp/concierge/agent-personas"
import { buildVaultSessionContext } from "../../plugins/tokidapp/concierge/codebase-tools"
import { createAndRegisterVoiceSession, endVoiceSession as endOrchestratorVoiceSession, isEngineAvailable } from "../../plugins/tokidapp/concierge/voice-speech-orchestrator"
import { isDeepgramEnabled, resolveDeepgramVoice } from "../../plugins/tokidapp/concierge/deepgram-speech"
import { createDeepgramSession, endDeepgramSession, getDeepgramSession } from "../../plugins/tokidapp/concierge/deepgram-realtime"
import { createRealtimeSession, endVoiceSession, ensureSingleUserSession, getRealtimeSession, getRealtimeSessionVoice, resetInputAudio, resolveTranscriptionLanguage } from "../../plugins/tokidapp/concierge/openai-realtime"
import { defaultLocalTtsVoice } from "../../plugins/tokidapp/concierge/voxcpm-tts"
import { execSync } from "child_process"
import { getDigest as getWarmDigest } from "../../plugins/tokidapp/concierge/knowledge-cache"
import { normalizeRealtimeVoice } from "../../plugins/tokidapp/concierge/realtime-voices"
import { removeOrnithSession } from "../../plugins/tokidapp/concierge/ornith-realtime"

/** Build digest + session/workspace + Obsidian vault + WikiLint health for voice prompts. */
async function buildVoiceEnrichedInstructions(userId?: string): Promise<string> {
  const { digest, fetchedAt, isFresh, age } = await getWarmDigest().catch(() => ({
    digest: "",
    fetchedAt: new Date(0).toISOString(),
    isFresh: false,
    age: 0,
  }))
  console.log(
    `[voice-ws] warm digest: ${digest?.length || 0} chars, fetched ${fetchedAt}, age ${age}s, fresh=${isFresh}`,
  )

  const enrichedCtxParts: string[] = []

  try {
    const repoRoot = process.env.CLI_WORKSPACE_ROOT || process.cwd()
    const branch = execSync("git rev-parse --abbrev-ref HEAD 2>/dev/null", {
      cwd: repoRoot, encoding: "utf-8", maxBuffer: 1024 * 16,
    }).trim()
    const changed = execSync("git status --porcelain 2>/dev/null | head -15", {
      cwd: repoRoot, encoding: "utf-8", maxBuffer: 1024 * 16,
    }).trim()
    if (branch) enrichedCtxParts.push(`## Session Workspace State\n- Branch: ${branch}`)
    if (changed) {
      const fileCount = changed.split("\n").length
      enrichedCtxParts.push(`- Uncommitted files: ${fileCount}`)
    }
  } catch { /* non-git workspace */ }

  if (userId) enrichedCtxParts.push(`- User: ${userId}`)
  enrichedCtxParts.push(`- Cache age: ${age}s, fresh: ${isFresh}`)
  enrichedCtxParts.push(`- Knowledge snapshot: ${fetchedAt}`)

  // Obsidian vault path/access + inline WikiLint Health for this voice session
  try {
    const vaultBlock = await buildVaultSessionContext()
    if (vaultBlock) enrichedCtxParts.push(vaultBlock)
  } catch (err) {
    console.warn("[voice-ws] vault session context failed:", (err as Error).message)
    enrichedCtxParts.push(
      "## Obsidian Vault Context\n- Vault context unavailable this session — use wiki tools on demand.",
    )
  }

  const sessionContext = enrichedCtxParts.length > 0
    ? `\n\n## Session Context\n${enrichedCtxParts.join("\n")}`
    : ""

  return (digest || "") + sessionContext
}

/**
 * Engines already tried per session, so a descent never revisits a tier and
 * always terminates. Cleared when the socket closes.
 */
const voiceEngineAttempts = new Map<string, Set<VoiceEngine>>()

export function markEngineAttempted(sessionId: string, engine: VoiceEngine): void {
  const attempted = voiceEngineAttempts.get(sessionId) ?? new Set<VoiceEngine>()
  attempted.add(engine)
  voiceEngineAttempts.set(sessionId, attempted)
}

export function clearEngineAttempts(sessionId: string): void {
  voiceEngineAttempts.delete(sessionId)
}

/**
 * Tear down every server voice engine for this sessionId.
 * Each end* is a no-op when that engine has no session. Wiki/recording run
 * once via onVoiceSessionEnd (skipped when reason is `fallback`).
 */
export function teardownAllVoiceEngines(
  sessionId: string,
  reason: VoiceSessionEndReason = "socket-close",
): void {
  try {
    endVoiceSession(sessionId, reason)
  } catch {
    /* ignore */
  }
  try {
    endDeepgramSession(sessionId, reason)
  } catch {
    /* ignore */
  }
  try {
    removeOrnithSession(sessionId, reason)
  } catch {
    /* ignore */
  }
  try {
    endOrchestratorVoiceSession(sessionId, reason)
  } catch {
    /* ignore */
  }
}

/**
 * Drop one tier down the fallback chain after `from` failed.
 *
 * Replaces the previous one-shot OpenAI→local hop: each failure descends a
 * single step (openai → deepgram → local → browser), skipping engines that are
 * unconfigured or already tried, so a Deepgram outage after an OpenAI outage
 * still reaches local rather than dead-ending.
 *
 * Returns true if a lower tier was started or handed to the client.
 */
export function descendVoiceEngine(
  sessionId: string,
  from: VoiceEngine,
  socketRef: { send: (msg: string) => void },
  chatSessionId: string | undefined,
  reason: string,
  opts?: { voice?: unknown; locale?: "en" | "id" | "auto"; interpret?: boolean },
): boolean {
  markEngineAttempted(sessionId, from)

  const next = getNextFallbackEngine(from, {
    attempted: voiceEngineAttempts.get(sessionId),
    isAvailable: isEngineAvailable as (engine: VoiceEngine) => boolean,
  })

  if (!next) {
    console.error(
      `[voice-ws] fallback chain exhausted after ${from} (chain: ${getVoiceFallbackChain().join(" → ")})`,
    )
    socketRef.send(
      JSON.stringify({
        type: "error",
        content: `Voice unavailable — every engine in the fallback chain failed (last: ${from}).`,
        engine: from,
        fallbackExhausted: true,
      }),
    )
    return false
  }

  const notice = describeFallback(from, next, reason)
  console.warn(`[voice-ws] ${from} → ${next}: ${reason.slice(0, 160)}`)
  markEngineAttempted(sessionId, next)
  // Route mic audio to the tier we are about to start, not the one that failed.
  setActiveVoiceEngine(sessionId, next)

  // Tear down the failed engine before starting the next one.
  teardownAllVoiceEngines(sessionId, "fallback")

  // Tell the client which tier it is on now, before any audio arrives.
  socketRef.send(
    JSON.stringify({ type: "voice_fallback", from, to: next, reason, notice }),
  )
  socketRef.send(JSON.stringify({ type: "message", content: `⚠️ ${notice}`, engine: next }))

  if (next === TERMINAL_VOICE_ENGINE) {
    // Browser tier runs entirely client-side (Web Speech API) — no server session.
    socketRef.send(
      JSON.stringify({
        type: "voice_ready",
        voice: "browser-default",
        engine: TERMINAL_VOICE_ENGINE,
        clientSide: true,
      }),
    )
    return true
  }

  if (next === "ultron") {
    void startUltronVoiceSession(sessionId, opts?.voice, socketRef, chatSessionId, {
      fallbackFrom: from,
      notice,
      locale: opts?.locale,
      interpret: opts?.interpret,
    })
    return true
  }

  if (next === "openai") {
    if (REALTIME_ENABLED) {
      startVoiceRealtimeSession(
        sessionId,
        opts?.voice,
        socketRef,
        chatSessionId,
        undefined,
        opts?.locale,
      )
    } else {
      descendVoiceEngine(
        sessionId,
        "openai",
        socketRef,
        chatSessionId,
        "OPENAI_API_KEY missing",
        { voice: opts?.voice, locale: opts?.locale, interpret: opts?.interpret },
      )
    }
    return true
  }

  if (next === "deepgram") {
    void startDeepgramVoiceSession(sessionId, opts?.voice, socketRef, chatSessionId)
    return true
  }

  void startLocalVoiceSession(sessionId, opts?.voice ?? "local", socketRef, chatSessionId, {
    fallbackFrom: from,
    notice,
    locale: opts?.locale,
    interpret: opts?.interpret,
  })
  return true
}

/**
 * Ultron turn pipeline on loopback: STT → LLM (stream + tools) → TTS → PCM16 24 kHz.
 */
export async function startUltronVoiceSession(
  sessionId: string,
  requestedVoice: unknown,
  socketRef: { send: (msg: string) => void },
  chatSessionId?: string,
  opts?: {
    fallbackFrom?: VoiceEngine
    notice?: string
    locale?: "en" | "id" | "auto"
    interpret?: boolean
  },
): Promise<void> {
  try {
    ensureSingleUserSession(sessionId)
    endOrchestratorVoiceSession(sessionId)

    const userId = sessionId.startsWith("voice_") ? sessionId.slice(6) : sessionId
    const enrichedInstructions = await buildVoiceEnrichedInstructions(userId)
    const voice = typeof requestedVoice === "string" && requestedVoice !== "ultron" ? requestedVoice : undefined

    const session = await createAndRegisterVoiceSession({
      engine: "ultron",
      sessionId,
      voice,
      locale: opts?.locale || "en",
      interpret: Boolean(opts?.interpret),
      userId,
      enrichedInstructions,
      chatSessionId,
      sendToClient: (msg: string) => socketRef.send(msg),
    })

    session.onTranscript = (text, isFinal) => {
      if (isFinal) {
        socketRef.send(JSON.stringify({ type: "user_transcript", content: text, engine: "ultron" }))
      } else {
        socketRef.send(
          JSON.stringify({
            type: "transcript_partial",
            transcript: text,
            content: text,
            engine: "ultron",
          }),
        )
      }
    }
    session.onResponse = (text) => {
      socketRef.send(JSON.stringify({ type: "message", content: text, engine: "ultron" }))
    }
    session.onAudio = (base64Chunk) => {
      socketRef.send(JSON.stringify({ type: "audio", data: base64Chunk, engine: "ultron" }))
    }
    session.onError = (error) => {
      if (isVoiceFallbackError(error.message, "ultron")) {
        descendVoiceEngine(sessionId, "ultron", socketRef, chatSessionId, error.message, {
          voice: requestedVoice,
          locale: opts?.locale,
          interpret: opts?.interpret,
        })
        return
      }
      socketRef.send(JSON.stringify({ type: "error", content: error.message, engine: "ultron" }))
    }
    session.onStatus((status) => {
      socketRef.send(JSON.stringify({ type: "voice_status", status, engine: "ultron" }))
    })

    socketRef.send(
      JSON.stringify({
        type: "voice_ready",
        voice: voice || "ultron-default",
        engine: "ultron",
        sessionId,
        locale: opts?.locale || "en",
        interpret: Boolean(opts?.interpret),
        ...(opts?.fallbackFrom ? { fallbackFrom: opts.fallbackFrom } : {}),
        ...(opts?.notice ? { notice: opts.notice } : {}),
      }),
    )
  } catch (err: any) {
    console.error("[voice-ws] Failed to start Ultron voice session:", err?.message)
    if (
      descendVoiceEngine(
        sessionId,
        "ultron",
        socketRef,
        chatSessionId,
        err?.message || "ultron voice session failed to start",
        { voice: requestedVoice, locale: opts?.locale, interpret: opts?.interpret },
      )
    ) {
      return
    }
    socketRef.send(
      JSON.stringify({
        type: "error",
        content: `Failed to start Ultron voice session: ${err?.message}`,
        engine: "ultron",
      }),
    )
  }
}

/**
 * Start local (no-cloud) voice: whisper.cpp / faster-whisper STT + Piper TTS + Ollama.
 * Shared by explicit engine=local and OpenAI quota/connect auto-fallback.
 */
export async function startLocalVoiceSession(
  sessionId: string,
  requestedVoice: unknown,
  socketRef: { send: (msg: string) => void },
  chatSessionId?: string,
  opts?: {
    fallbackFrom?: VoiceEngine
    notice?: string
    locale?: "en" | "id" | "auto"
    interpret?: boolean
  },
): Promise<void> {
  try {
    ensureSingleUserSession(sessionId)
    endOrchestratorVoiceSession(sessionId)

    const voice =
      typeof requestedVoice === "string" && requestedVoice !== "local"
        ? requestedVoice
        : defaultLocalTtsVoice()

    const session = await createAndRegisterVoiceSession({
      engine: "local",
      sessionId,
      voice,
      localTtsVoice: voice,
      locale: opts?.locale || "en",
      interpret: Boolean(opts?.interpret),
      userId: sessionId.startsWith("voice_") ? sessionId.slice(6) : sessionId,
      enrichedInstructions: undefined,
      chatSessionId,
      sendToClient: (msg: string) => socketRef.send(msg),
    })

    session.onTranscript = (text, isFinal) => {
      // Align with OpenAI/Deepgram + chat-html (`user_transcript` + content)
      if (isFinal) {
        socketRef.send(
          JSON.stringify({
            type: "user_transcript",
            content: text,
            engine: "local",
          }),
        )
      } else {
        socketRef.send(
          JSON.stringify({
            type: "transcript_partial",
            transcript: text,
            content: text,
            engine: "local",
          }),
        )
      }
    }
    session.onResponse = (text) => {
      socketRef.send(
        JSON.stringify({
          type: "message",
          content: text,
          engine: "local",
        }),
      )
    }
    session.onAudio = (base64Chunk) => {
      socketRef.send(
        JSON.stringify({
          type: "audio",
          data: base64Chunk,
          engine: "local",
        }),
      )
    }
    session.onCommand = (command, confidence) => {
      socketRef.send(
        JSON.stringify({
          type: "command_match",
          command,
          confidence,
          engine: "local",
        }),
      )
    }
    session.onError = (error) => {
      if (isVoiceFallbackError(error.message, "local")) {
        descendVoiceEngine(sessionId, "local", socketRef, chatSessionId, error.message, {
          voice: requestedVoice,
          locale: opts?.locale,
          interpret: opts?.interpret,
        })
        return
      }
      socketRef.send(
        JSON.stringify({
          type: "error",
          content: error.message,
          engine: "local",
        }),
      )
    }
    session.onStatus((status) => {
      socketRef.send(
        JSON.stringify({
          type: "voice_status",
          status,
          engine: "local",
        }),
      )
    })

    socketRef.send(
      JSON.stringify({
        type: "voice_ready",
        voice,
        engine: "local",
        sessionId,
        locale: opts?.locale || "en",
        interpret: Boolean(opts?.interpret),
        ...(opts?.fallbackFrom ? { fallbackFrom: opts.fallbackFrom } : {}),
        ...(opts?.notice ? { notice: opts.notice } : {}),
      }),
    )
  } catch (err: any) {
    console.error("[voice-ws] Failed to start local voice session:", err?.message)
    // Local is the last server-side tier — descend to the browser rather than
    // leaving the client with no voice at all.
    if (
      descendVoiceEngine(
        sessionId,
        "local",
        socketRef,
        chatSessionId,
        err?.message || "local voice session failed to start",
        { voice: requestedVoice, locale: opts?.locale, interpret: opts?.interpret },
      )
    ) {
      return
    }
    socketRef.send(
      JSON.stringify({
        type: "error",
        content: `Failed to start local voice session: ${err?.message}`,
        engine: "local",
      }),
    )
  }
}

/**
 * Start a NomadWorks PMA composite voice session through the unified orchestrator.
 * The actual STT/LLM/TTS delegation is encapsulated in the `nomadworks-pma-realtime`
 * adapter; this helper only wires the WebSocket callbacks.
 */
export async function startNomadWorksPMAVoiceSession(
  sessionId: string,
  requestedVoice: unknown,
  socketRef: { send: (msg: string) => void },
  chatSessionId?: string,
  opts?: {
    locale?: "en" | "id" | "auto"
    interpret?: boolean
  },
): Promise<void> {
  // Voice validation is the adapter's responsibility; normalize here.
  const voice = typeof requestedVoice === "string" ? requestedVoice : undefined
  try {
    ensureSingleUserSession(sessionId)
    endOrchestratorVoiceSession(sessionId)

    const session = await createAndRegisterVoiceSession({
      engine: "nomadworks-pma",
      sessionId,
      voice,
      locale: opts?.locale || "en",
      interpret: Boolean(opts?.interpret),
      userId: sessionId.startsWith("voice_") ? sessionId.slice(6) : sessionId,
      enrichedInstructions: undefined,
      chatSessionId,
      sendToClient: (msg: string) => socketRef.send(msg),
    })

    session.onTranscript = (text, isFinal) => {
      if (isFinal) {
        socketRef.send(
          JSON.stringify({
            type: "user_transcript",
            content: text,
            engine: "nomadworks-pma",
          }),
        )
      } else {
        socketRef.send(
          JSON.stringify({
            type: "transcript_partial",
            transcript: text,
            content: text,
            engine: "nomadworks-pma",
          }),
        )
      }
    }
    session.onResponse = (text) => {
      socketRef.send(
        JSON.stringify({
          type: "message",
          content: text,
          engine: "nomadworks-pma",
        }),
      )
    }
    session.onAudio = (base64Chunk) => {
      socketRef.send(
        JSON.stringify({
          type: "audio",
          data: base64Chunk,
          engine: "nomadworks-pma",
        }),
      )
    }
    session.onError = (error) => {
      console.error("[voice-ws] NomadWorks PMA voice session error:", error.message)
      socketRef.send(
        JSON.stringify({
          type: "error",
          content: error.message,
          engine: "nomadworks-pma",
        }),
      )
    }
    session.onStatus((status) => {
      socketRef.send(
        JSON.stringify({
          type: "voice_status",
          status,
          engine: "nomadworks-pma",
        }),
      )
    })

    socketRef.send(
      JSON.stringify({
        type: "voice_ready",
        voice: voice || "marin",
        engine: "nomadworks-pma",
        sessionId,
        locale: opts?.locale || "en",
        interpret: Boolean(opts?.interpret),
      }),
    )
  } catch (err: any) {
    console.error("[voice-ws] Failed to start NomadWorks PMA voice session:", err?.message)
    socketRef.send(
      JSON.stringify({
        type: "error",
        content: `Failed to start nomadworks-pma voice session: ${err?.message}`,
        engine: "nomadworks-pma",
      }),
    )
  }
}

export async function startVoiceRealtimeSession(
  sessionId: string,
  requestedVoice: unknown,
  socketRef: { send: (msg: string) => void },
  chatSessionId?: string,
  agentId?: string,
  /** Client voice locale; `en` / `id` pin the transcription language. */
  locale?: unknown,
) {
  const voice = normalizeRealtimeVoice(requestedVoice)
  const existingVoice = getRealtimeSessionVoice(sessionId)
  console.log("[voice-ws] startVoiceRealtimeSession sessionId:", sessionId, "voice:", voice, "existingVoice:", existingVoice, "agentId:", agentId)
  if (existingVoice && existingVoice !== voice) {
    console.log("[voice-ws] voice changed, ending existing session")
    endVoiceSession(sessionId, "replace")
  }
  resetInputAudio(sessionId)
  const notifyReady = () => {
    console.log("[voice-ws] notifyReady — sending voice_ready to client")
    socketRef.send(JSON.stringify({ type: "voice_ready", voice, engine: "openai" }))
  }
  // Ensure only ONE Realtime session per user across voice WS and tokidapp WS
  ensureSingleUserSession(sessionId)

  // Extract userId from sessionId (format: "voice_${userId}")
  const userId = sessionId.startsWith("voice_") ? sessionId.slice(6) : undefined
  if (!getRealtimeSession(sessionId)) {
    console.log("[voice-ws] no existing session, creating new OpenAI Realtime session")

    const baseInstructions = await buildVoiceEnrichedInstructions(userId)

    // Inject agent persona instructions if an agent is selected
    const personaInstructions = buildAgentPersonaInstructions(agentId)

    // Combine: digest + session context + persona
    const enrichedInstructions = [baseInstructions, personaInstructions].filter(Boolean).join("\n\n")

    createRealtimeSession(
      sessionId,
      (audioBase64) => socketRef.send(JSON.stringify({ type: "audio", data: audioBase64 })),
      (textDelta) => socketRef.send(JSON.stringify({ type: "stream", delta: textDelta })),
      (error) => {
        console.log("[voice-ws] OpenAI Realtime error:", error)
        if (isVoiceFallbackError(error, "openai")) {
          if (descendVoiceEngine(sessionId, "openai", socketRef, chatSessionId, error, { voice })) {
            return
          }
          return
        }
        socketRef.send(JSON.stringify({ type: "error", content: error, engine: "openai" }))
      },
      notifyReady,
      (transcript) =>
        socketRef.send(JSON.stringify({ type: "user_transcript", content: transcript })),
      // onUserTranscriptDelta — stream partial transcription to client for real-time chat display
      (delta) =>
        socketRef.send(JSON.stringify({ type: "user_transcript_partial", delta })),
      // onResponseDone — tell the client to commit streaming text to a chat message
      // when the assistant finishes speaking, so transcripts appear in real-time.
      () => socketRef.send(JSON.stringify({ type: "voice_stream_complete" })),
      voice,
      userId,
      enrichedInstructions || undefined,
      chatSessionId,
      (msg: string) => socketRef.send(msg),
      resolveTranscriptionLanguage(locale),
    )
  } else {
    console.log("[voice-ws] existing session found, calling notifyReady directly")
    notifyReady()
  }
}

/** Start a Deepgram voice session (Nova-3 STT + Aura-2 TTS + Ollama LLM). */
export async function startDeepgramVoiceSession(
  sessionId: string,
  requestedVoice: unknown,
  socketRef: { send: (msg: string) => void },
  chatSessionId?: string,
) {
  console.log("[voice-ws] startDeepgramVoiceSession sessionId:", sessionId, "voice:", requestedVoice)

  // The voice is not passed on: it is one of Deepgram's, which the next engine does not have
  const descend = (reason: string) => descendVoiceEngine(sessionId, "deepgram", socketRef, chatSessionId, reason)
  if (!isDeepgramEnabled()) {
    descend("Deepgram is not enabled on this server")
    return
  }

  const existing = getDeepgramSession(sessionId)
  // Clients start again for every utterance; one that names no voice keeps the one it has
  const voice = (!requestedVoice && existing?.voice) || resolveDeepgramVoice(requestedVoice)

  const notifyReady = () => {
    console.log("[voice-ws] Deepgram session ready — sending voice_ready to client")
    socketRef.send(JSON.stringify({ type: "voice_ready", voice, engine: "deepgram" }))
  }

  // End any existing session for this user first
  ensureSingleUserSession(sessionId)

  // Check if an existing Deepgram session is already active
  if (existing?.connected && existing.voice !== voice) {
    console.log("[voice-ws] voice changed, ending existing Deepgram session")
    endDeepgramSession(sessionId, "replace")
  } else if (existing?.connected) {
    console.log("[voice-ws] existing Deepgram session found, calling notifyReady directly")
    notifyReady()
    return
  }

  // Extract userId from sessionId (format: "voice_${userId}")
  const userId = sessionId.startsWith("voice_") ? sessionId.slice(6) : undefined

  const enrichedInstructions = await buildVoiceEnrichedInstructions(userId)

  // Create Deepgram session
  await createDeepgramSession({
    sessionId,
    onAudioDelta: (audioBase64) => socketRef.send(JSON.stringify({ type: "audio", data: audioBase64 })),
    onTextDelta: (textDelta) => socketRef.send(JSON.stringify({ type: "stream", delta: textDelta })),
    onError: (error) => {
      console.log("[voice-ws] Deepgram error:", error)
      if (isVoiceFallbackError(error, "deepgram")) {
        descend(error)
        return
      }
      socketRef.send(JSON.stringify({ type: "error", content: error, engine: "deepgram" }))
    },
    onReady: notifyReady,
    onUserTranscript: (transcript) =>
      socketRef.send(JSON.stringify({ type: "user_transcript", content: transcript })),
    onResponseDone: () => socketRef.send(JSON.stringify({ type: "voice_stream_complete" })),
    voice,
    userId,
    enrichedInstructions: enrichedInstructions || undefined,
    chatSessionId,
    sendToClient: (msg: string) => socketRef.send(msg),
  })
}
