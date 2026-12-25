import type { RealtimeVoiceEngine } from "./realtime-voice"

/** The default engine with its own voice. Not "", which select boxes show as nothing chosen. */
export const DEFAULT_CONVERSATION_VOICE = "default"

/** Deepgram's English voices offered for voice conversations. The server accepts any other Aura-2 voice too. */
const DEEPGRAM_VOICES = [
  "aura-2-thalia-en",
  "aura-2-andromeda-en",
  "aura-2-helena-en",
  "aura-2-apollo-en",
  "aura-2-arcas-en",
  "aura-2-aries-en",
  "aura-2-asteria-en",
  "aura-2-athena-en",
  "aura-2-atlas-en",
  "aura-asteria-en",
  "aura-luna-en",
  "aura-stella-en",
  "aura-athena-en",
  "aura-hera-en",
  "aura-orion-en",
  "aura-arcas-en",
  "aura-perseus-en",
  "aura-angus-en",
  "aura-orpheus-en",
  "aura-helios-en",
  "aura-zeus-en",
]

/** "aura-2-thalia-en" → "Deepgram Aura-2 – Thalia". Names only, so the same in every language. */
function voiceLabel(voice: string): string {
  const parts = voice.split("-")
  const name = parts[parts.length - 2]
  return `Deepgram ${voice.startsWith("aura-2-") ? "Aura-2" : "Aura"} – ${name[0].toUpperCase()}${name.slice(1)}`
}

export const conversationVoiceOptions = DEEPGRAM_VOICES.map((value) => ({ value, label: voiceLabel(value) }))

/** A saved choice, or the default if it is not one on offer. */
export function normalizeConversationVoice(value: unknown): string {
  return typeof value === "string" && DEEPGRAM_VOICES.includes(value) ? value : DEFAULT_CONVERSATION_VOICE
}

/** The engine that speaks with the chosen voice, and the voice to ask it for. */
export function conversationVoiceRequest(choice: string): { engine: RealtimeVoiceEngine; voice?: string } {
  const voice = normalizeConversationVoice(choice)
  return voice === DEFAULT_CONVERSATION_VOICE ? { engine: "ultron" } : { engine: "deepgram", voice }
}
