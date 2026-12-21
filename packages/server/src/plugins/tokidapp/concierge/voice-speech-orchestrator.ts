/**
 * Unified Voice Session Orchestrator — thin routing layer.
 *
 * Dispatches voice sessions to the correct backend based on engine selection:
 *   engine: 'openai'   → existing OpenAI Realtime path (no changes)
 *   engine: 'local'    → whisper-stt + local-tts (Piper, or VoxCPM2 for `voxcpm-*` voices) + Ollama LLM
 *   engine: 'deepgram' → deepgram-realtime.ts
 *   engine: 'ornith'   → ornith-realtime.ts (31B-dense)
 *
 * Provides a unified VoiceSession interface across all engines, and a shared
 * LLM fallback chain (Ollama primary → Ollama fast → GPT-4o mini) for the
 * local and deepgram engines.
 *
 * @module voice-speech-orchestrator
 */
import type { CreateVoiceSessionParams, VoiceEngine, VoiceSession } from "./voice-speech-orchestrator-types"
import { LOG_PREFIX } from "./voice-speech-orchestrator-llm"
import { VOICE_PMA_LLM_PROVIDER, XAI_API_KEY, createNomadWorksPmaSession } from "./nomadworks-pma-realtime"
import type { VoiceSessionEndReason } from "./voice-session-end"
import { createDeepgramAdapter, createOpenAISession, createOrnithAdapter } from "./voice-speech-orchestrator-adapters"
import { createLocalSession, localEndReasons } from "./voice-speech-orchestrator-local"
import { createUltronSession, ultronEndReasons } from "./voice-speech-orchestrator-ultron"
import { resolveUltronConfig } from "./ultron-client"

export { buildProviderChain, callLLMWithFallback, preSessionAudio } from "./voice-speech-orchestrator-llm"
export type { BuildProviderChainOptions } from "./voice-speech-orchestrator-llm"
export type { CreateVoiceSessionParams, StatusCallback, VoiceEngine, VoiceSession, VoiceSessionStatus } from "./voice-speech-orchestrator-types"

/**
 * Create a unified VoiceSession for the specified engine.
 *
 * Routes to the correct backend:
 *   - 'openai'   → existing OpenAI Realtime WebSocket path
 *   - 'local'    → whisper-stt + local-tts + Ollama LLM
 *   - 'deepgram' → Deepgram STT → LLM → Deepgram TTS
 *   - 'ornith'   → Ornith 31B-dense path
 *
 * Returns a VoiceSession with a consistent interface regardless of engine.
 *
 * @param params - Session configuration including engine selection
 * @returns A VoiceSession handle
 */
export async function createVoiceSession(
  params: CreateVoiceSessionParams,
): Promise<VoiceSession> {
  const { engine, sessionId } = params

  console.log(`${LOG_PREFIX} Creating session: engine=${engine}, sessionId=${sessionId}`)

  switch (engine) {
    case "ultron":
      return createUltronSession(params)

    case "openai":
      return createOpenAISession(params)

    case "local":
      return createLocalSession(params)

    case "deepgram":
      return await createDeepgramAdapter(params)

    case "ornith":
      return createOrnithAdapter(params)

    case "nomadworks-pma":
      return createNomadWorksPmaSession(params)

    default: {
      const _exhaustive: never = engine
      throw new Error(`${LOG_PREFIX} Unknown engine: ${String(_exhaustive)}`)
    }
  }
}

// ── Session Management ─────────────────────────────────────────────────

/** Active unified sessions indexed by sessionId. */
const activeSessions = new Map<string, VoiceSession>()

/**
 * Create a voice session and register it in the active sessions map.
 * Prevents duplicate sessions for the same sessionId.
 */
export async function createAndRegisterVoiceSession(
  params: CreateVoiceSessionParams,
): Promise<VoiceSession> {
  // Destroy any existing session with the same ID
  const existing = activeSessions.get(params.sessionId)
  if (existing) {
    console.warn(
      `${LOG_PREFIX} Replacing existing session: ${params.sessionId} (engine: ${existing.engine})`
    )
    existing.destroy()
  }

  const session = await createVoiceSession(params)
  activeSessions.set(params.sessionId, session)
  return session
}

/**
 * Get an active session by ID.
 */
export function getVoiceSession(sessionId: string): VoiceSession | undefined {
  return activeSessions.get(sessionId)
}

/**
 * Destroy a session and remove it from the active sessions map.
 */
export function endVoiceSession(
  sessionId: string,
  reason: VoiceSessionEndReason = "complete",
): void {
  localEndReasons.set(sessionId, reason)
  ultronEndReasons.set(sessionId, reason)
  try {
    const session = activeSessions.get(sessionId)
    if (session) {
      session.destroy()
      activeSessions.delete(sessionId)
    }
  } finally {
    localEndReasons.delete(sessionId)
    ultronEndReasons.delete(sessionId)
  }
}

/**
 * Get the count of active sessions.
 */
export function getActiveVoiceSessionCount(): number {
  let count = 0
  for (const session of Array.from(activeSessions.values())) {
    if (session.connected) count++
  }
  return count
}

/**
 * Check if a session exists and is connected.
 */
export function hasActiveVoiceSession(sessionId: string): boolean {
  const session = activeSessions.get(sessionId)
  return !!session?.connected
}

// ── Engine Capability Check ────────────────────────────────────────────

/**
 * Check if a specific engine is available (API keys configured, services reachable).
 */
export function isEngineAvailable(engine: VoiceEngine): boolean {
  switch (engine) {
    case "ultron":
      return (
        process.env.ULTRON_VOICE_ENABLED?.trim() !== "false" &&
        Boolean(resolveUltronConfig().apiKey)
      )
    case "openai":
      return !!process.env.OPENAI_API_KEY
    case "deepgram":
      return (
        process.env.DEEPGRAM_ENABLED?.trim() === "true" &&
        !!process.env.DEEPGRAM_API_KEY
      )
    case "ornith":
      return (
        process.env.ORNITH_ENABLED?.trim() === "true" ||
        !!process.env.ORNITH_MODEL_ENDPOINT?.trim()
      )
    case "local":
      // Local engines don't require API keys — they use on-device models.
      // Availability depends on the Python processes being installed.
      return true
    case "nomadworks-pma":
      // Composite adapter — available when the configured provider has credentials.
      return VOICE_PMA_LLM_PROVIDER === "grok" ? !!XAI_API_KEY : true
    default:
      return false
  }
}

/**
 * Get the list of available engines based on current configuration.
 */
export function getAvailableEngines(): VoiceEngine[] {
  const engines: VoiceEngine[] = []
  if (isEngineAvailable("ultron")) engines.push("ultron")
  if (isEngineAvailable("openai")) engines.push("openai")
  if (isEngineAvailable("deepgram")) engines.push("deepgram")
  if (isEngineAvailable("ornith")) engines.push("ornith")
  if (isEngineAvailable("local")) engines.push("local")
  return engines
}
