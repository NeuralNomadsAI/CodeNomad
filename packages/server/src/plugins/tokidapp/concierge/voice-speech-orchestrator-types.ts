import type { LocalEngineDeps } from "./local-tts-router"
import type { ResolvedUsage } from "../../../lib/ai-usage"

/** Supported voice engine backends. */
// ── Engine Types ─────────────────────────────────────────────

export type VoiceEngine =
  | "ultron"
  | "openai"
  | "local"
  | "deepgram"
  | "ornith"
  | "nomadworks-pma"

/** Session lifecycle states. */
export type VoiceSessionStatus =
  | "connecting"
  | "connected"
  | "processing"
  | "speaking"
  | "idle"
  | "error"

/** Lifecycle status callback. */
export type StatusCallback = (status: VoiceSessionStatus) => void

// ── Unified VoiceSession Interface ─────────────────────────────────────

/**
 * Unified interface across all voice engines. Callers interact with this
 * regardless of the underlying backend.
 */
export interface VoiceSession {
  /** Which engine this session uses. */
  engine: VoiceEngine
  /** Unique session ID (typically "voice_<userId>"). */
  sessionId: string
  /** Whether the session is currently active. */
  connected: boolean

  /** Send an audio chunk to the session (base64-encoded PCM or raw). */
  sendAudio(chunk: string): void
  /** Synthesize text to speech and stream audio back. */
  speak(text: string): void
  /** Stop the current TTS playback. */
  stop(): void
  /**
   * The user has stopped talking: answer what was heard, without waiting for
   * the end-of-speech silence or cutting off a reply. Engines without it use stop().
   */
  finishInput?(): void
  /** Tear down the session and release resources. */
  destroy(): void

  // ── Event Callbacks ────────────────────────────────────────────

  /** Fires when user speech is transcribed (partial or final). */
  onTranscript: (text: string, isFinal: boolean) => void
  /** Fires when the assistant generates a text response. */
  onResponse: (text: string) => void
  /** Fires with base64-encoded audio chunks for playback. */
  onAudio: (base64Chunk: string) => void
  /** Fires when a voice command is recognized. */
  onCommand: (command: string, confidence: number) => void
  /** Fires on session lifecycle status changes. */
  onStatus: (callback: StatusCallback) => void
  /** Fires on errors. */
  onError: (error: Error) => void
}

// ── Create Session Parameters ──────────────────────────────────────────

/**
 * Parameters for createVoiceSession(). Engine-specific options are optional;
 * defaults are applied per-engine.
 */
export interface CreateVoiceSessionParams {
  /** Engine backend to use. */
  engine: VoiceEngine
  /** Unique session identifier. */
  sessionId: string
  /** User ID for safety tracking and session management. */
  userId?: string
  /** Enriched instructions (architecture digest, etc.). */
  enrichedInstructions?: string
  /** StarWorld / chat-html DB session ID for greeting dedup. */
  chatSessionId?: string
  /** Send messages to the frontend client WebSocket. */
  sendToClient?: (msg: string) => void

  // ── Engine-Specific Overrides (optional) ─────────────────────

  /** TTS voice (OpenAI / Deepgram / Piper profile id). */
  voice?: string
  /** Whisper server URL override (local engine). */
  whisperServerUrl?: string
  /** Piper voice / profile override (local engine). */
  localTtsVoice?: string
  /** Speech locale: en | id | auto. */
  locale?: "en" | "id" | "auto"
  /** Interpret mode: STT→EN for LLM, reply TTS in user language. */
  interpret?: boolean
  /**
   * Local-engine factories (Piper / VoxCPM2 / local STT). Defaults to the real ones;
   * tests inject fakes so they never replace a module with bun's process-wide `mock.module`.
   */
  localEngines?: Partial<LocalEngineDeps>
}

// ── LLM Fallback Chain (Shared) ───────────────────────────────────────

/**
 * LLM provider configuration for the fallback chain.
 * Used by both local and deepgram engines.
 */
export interface LLMProvider {
  name: string
  baseUrl: string
  model: string
  apiKey?: string
  timeoutMs: number
}

/** Chat message format for LLM calls. */
export interface ChatMessage {
  role: "system" | "user" | "assistant" | "tool"
  content: string
  tool_call_id?: string
  name?: string
}

/** Tool call in OpenAI function-calling format. */
export interface ToolCall {
  id: string
  name: string
  arguments: string
}

/** LLM response shape. */
export interface LLMResponse {
  content: string
  toolCalls: ToolCall[]
  model: string
  latencyMs: number
  /** Provider-reported token counts, when the provider reported any. */
  usage?: ResolvedUsage | null
}

// ── Environment Configuration ──────────────────────────────────────────
