import { AudioBuffer } from "./audio-buffer"
import type { DeepgramSTTConnection, DeepgramTTSConnection, DeepgramVoiceId } from "./deepgram-speech"

/** System message role for conversation context. */
export type MessageRole = "system" | "user" | "assistant"

export interface ConversationMessage {
  role: MessageRole
  content: string
  timestamp: number
}

export interface DeepgramSession {
  /** Unique session identifier (e.g. "voice_<userId>"). */
  sessionId: string
  /** Timestamp when the session was created. */
  createdAt: number
  /** Whether the session is currently active. */
  connected: boolean
  /** Deepgram STT connection. */
  stt: DeepgramSTTConnection
  /** Deepgram TTS connection. */
  tts: DeepgramTTSConnection
  /** Audio buffer for incoming STT audio. */
  audioBuffer: AudioBuffer
  /** Full conversation history for LLM context. */
  conversation: ConversationMessage[]
  /** Transcript lines for post-session wiki update. */
  transcript: string[]
  /** TTS voice. */
  voice: DeepgramVoiceId
  /** Whether a response is currently being generated. */
  responseInProgress: boolean
  /** Pending text injections from voice-chat union. */
  pendingTextInjections: string[]
  /** What the user said while a reply was being generated, answered right after it. */
  unansweredText?: string
  /** Identifies the newest turn, so an interrupted older one cannot end it. */
  currentTurn?: symbol
  /** Total LLM calls made in this session. */
  llmCallCount: number
  /** Which LLM provider was last used. */
  lastModelUsed: string
  /** Send a message to the frontend client WebSocket. */
  sendToClient?: (msg: string) => void
  /** StarWorld / chat-html DB session ID. */
  chatSessionId?: string
  /** Optional enriched instructions appended to system prompt. */
  enrichedInstructions?: string
  /** TokiDAPPAgentSession row opened at connect, closed at teardown. */
  agentSessionId?: string
  /**
   * Pending silence-commit timer for the STT utterance buffer.
   * Lives on the session so `finishDeepgramSession` can cancel it —
   * otherwise a timer can fire after teardown and commit a dead utterance.
   */
  silenceTimer?: ReturnType<typeof setTimeout> | null
}

export const sessions = new Map<string, DeepgramSession>()

/** TokiDAPP chat sessions that already received the opening voice greeting. */
export const voiceGreetingPlayedForChatSession = new Set<string>()

// ── System Prompt Builder ──────────────────────────────────────
