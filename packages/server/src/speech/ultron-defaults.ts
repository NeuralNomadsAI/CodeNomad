/**
 * Parameters Ultron (Kiri sidecar, :9978) actually supports for speech.
 *
 * STT is faster-whisper; TTS is Kokoro and returns WAV only (no streaming). Voice ids are
 * Kokoro ids (`<lang><gender>_<name>`, e.g. `bm_george`); ids from other providers
 * (`marin`, `aura-*`, VoxCPM voices) are not valid there.
 */
export const ULTRON_SPEECH_DEFAULTS = {
  baseUrl: "http://127.0.0.1:9978",
  sttModel: "faster-whisper",
  ttsModel: "kokoro",
  ttsVoice: "bm_george",
  ttsFormat: "wav",
} as const

const KOKORO_VOICE_ID = /^[a-z]{2}_[a-z0-9]+$/

export function isKokoroVoice(value: string | undefined): value is string {
  return Boolean(value && KOKORO_VOICE_ID.test(value.trim()))
}

/** A saved voice if Kokoro can use it, otherwise the Ultron default. */
export function resolveUltronVoice(value: string | undefined): string {
  return isKokoroVoice(value) ? value.trim() : ULTRON_SPEECH_DEFAULTS.ttsVoice
}
