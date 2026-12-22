/**
 * Speech parameters Ultron (Kiri sidecar, :9978) supports. Mirrors
 * packages/server/src/speech/ultron-defaults.ts: STT is faster-whisper, TTS is Kokoro,
 * output is WAV and buffered (Ultron does not stream audio).
 */
export const ULTRON_SPEECH_DEFAULTS = {
  baseUrl: "http://127.0.0.1:9978",
  sttModel: "faster-whisper",
  ttsModel: "kokoro",
  ttsVoice: "bm_george",
  ttsFormat: "wav",
  playbackMode: "buffered",
} as const

const KOKORO_VOICE_ID = /^[a-z]{2}_[a-z0-9]+$/

/** A voice if Kokoro can use it, otherwise the Ultron default. */
export function resolveUltronVoice(value: string | undefined): string {
  const voice = value?.trim()
  return voice && KOKORO_VOICE_ID.test(voice) ? voice : ULTRON_SPEECH_DEFAULTS.ttsVoice
}

/**
 * OpenUltron (SCR-2026-12-20-001): the openultron-voice `ultron serve` server on loopback.
 * Distinct from the Kiri sidecar above — no API key is needed on loopback, and the base URL
 * is overridable via the settings field or OPENULTRON_BASE_URL.
 */
export const OPENULTRON_SPEECH_DEFAULTS = {
  baseUrl: "http://127.0.0.1:8000",
  sttModel: "faster-whisper",
  ttsModel: "kokoro",
  ttsVoice: "bm_george",
  ttsFormat: "wav",
  playbackMode: "buffered",
} as const
