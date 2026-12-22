/**
 * "OpenUltron (Local Voice)" speech provider — SCR-2026-12-20-001 (D-2).
 *
 *   STT: POST {baseUrl}/v1/speech/transcribe — multipart `file` + optional `language`
 *        form field → {text, language, confidence, duration_seconds}.
 *   TTS: POST {baseUrl}/v1/speech/synthesize — JSON {text, voice_id?, speed?}
 *        → WAV bytes (audio/wav, headers X-Voice-Id / X-Sample-Rate).
 *
 * Targets the OpenUltron server (`ultron serve`, default http://127.0.0.1:8000) from the
 * openultron-voice checkout. This is DISTINCT from the "ultron" provider above/elsewhere,
 * which targets the Kiri sidecar on :9978 and requires an API key; loopback OpenUltron
 * needs no key (AC-7) — OPENJARVIS_API_KEY is forwarded as Bearer when set.
 *
 * Honesty constraints (SCR R-1/R-2, AC-5): Ultron TTS is WAV-only with no streaming
 * endpoint, so capabilities report ttsFormats ["wav"] and supportsStreamingTts false.
 * Ultron refuses TTS text beyond 5000 characters (api_routes.py _MAX_TTS_CHARS), so
 * longer text is refused clearly instead of burning a round trip.
 *
 * @module openultron-speech-provider
 */

import { Readable } from "node:stream"
import type { SpeechCapabilitiesResponse, SpeechSynthesisResponse, SpeechTranscriptionResponse } from "../../api-types"
import type { Logger } from "../../logger"
import type {
  NormalizedSpeechSettings,
  SpeechProvider,
  SpeechSynthesisStreamResponse,
  SynthesizeSpeechInput,
  TranscribeAudioInput,
} from "../service"
import { resolveUltronVoice } from "../ultron-defaults"

/** Default OpenUltron server on this Mac (openultron-voice `ultron serve`). */
export const OPENULTRON_DEFAULT_BASE_URL = "http://127.0.0.1:8000"

/** Ultron's TTS text limit (openultron-voice src/ultron/server/api_routes.py _MAX_TTS_CHARS). */
const MAX_TTS_CHARS = 5000

/** Timeout for speech requests; transcription of long clips can be slow on first call. */
const REQUEST_TIMEOUT_MS = 120_000

export interface NormalizedOpenUltronSettings {
  baseUrl?: string
  voiceId?: string
  speed?: number
  sttLanguage?: string
}

interface Options {
  settings: NormalizedSpeechSettings
  logger: Logger
}

const trim = (value: unknown) => (typeof value === "string" && value.trim() ? value.trim() : undefined)

/** Normalize the saved speech.openultron block; nullish fields mean "not set". */
export function normalizeOpenUltron(raw: Record<string, unknown> | undefined): NormalizedOpenUltronSettings {
  const v = raw ?? {}
  const speed = typeof v.speed === "number" && v.speed >= 0.25 && v.speed <= 4 ? v.speed : undefined
  return {
    baseUrl: trim(v.baseUrl),
    voiceId: trim(v.voiceId),
    speed,
    sttLanguage: trim(v.sttLanguage),
  }
}

/** Saved base URL, else OPENULTRON_BASE_URL, else the loopback default (AC-3). */
export function resolveOpenUltronBaseUrl(openultron?: NormalizedOpenUltronSettings): string {
  const raw = openultron?.baseUrl || process.env.OPENULTRON_BASE_URL?.trim() || OPENULTRON_DEFAULT_BASE_URL
  return raw.replace(/\/+$/, "")
}

/** Loopback needs no key; forward OPENJARVIS_API_KEY as Bearer when it is set (AC-7). */
function openUltronAuthHeaders(): Record<string, string> {
  const key = process.env.OPENJARVIS_API_KEY?.trim()
  return key ? { Authorization: `Bearer ${key}` } : {}
}

/** Ultron detects the audio format from the upload's filename extension. */
function extensionForMime(mimeType: string): string {
  const normalized = mimeType.toLowerCase()
  if (normalized.includes("webm")) return "webm"
  if (normalized.includes("ogg")) return "ogg"
  if (normalized.includes("wav")) return "wav"
  if (normalized.includes("mpeg") || normalized.includes("mp3")) return "mp3"
  if (normalized.includes("mp4") || normalized.includes("aac") || normalized.includes("m4a")) return "m4a"
  return "wav"
}

export class OpenUltronSpeechProvider implements SpeechProvider {
  constructor(private readonly options: Options) {}

  getCapabilities(): SpeechCapabilitiesResponse {
    return {
      available: true,
      // The loopback server needs no key; an unreachable server surfaces as a clear
      // error on first use (AC-6), never a silent fallback to another provider.
      configured: true,
      provider: "openultron",
      supportsStt: true,
      supportsTts: true,
      // Ultron exposes no streaming TTS endpoint (SCR R-2 / AC-5) — report it truthfully.
      supportsStreamingTts: false,
      baseUrl: resolveOpenUltronBaseUrl(this.options.settings.openultron),
      sttModel: "faster-whisper",
      ttsModel: "kokoro",
      ttsVoice: resolveUltronVoice(this.options.settings.openultron?.voiceId),
      // Ultron synthesizes WAV only (SCR R-1) — map the requested format honestly.
      ttsFormats: ["wav"],
      streamingTtsFormats: [],
    }
  }

  async transcribe(input: TranscribeAudioInput): Promise<SpeechTranscriptionResponse> {
    const startedAt = Date.now()
    const buffer = Buffer.from(input.audioBase64, "base64")
    const baseUrl = resolveOpenUltronBaseUrl(this.options.settings.openultron)
    const language = input.language?.trim() || this.options.settings.openultron?.sttLanguage
    const extension = extensionForMime(input.mimeType)
    const filename = input.filename?.trim() || `utterance.${extension}`

    this.options.logger.info(
      { mimeType: input.mimeType, bytes: buffer.byteLength, language, baseUrl },
      "speech.transcribe.openultron",
    )

    const form = new FormData()
    form.append("file", new Blob([new Uint8Array(buffer)], { type: input.mimeType }), filename)
    if (language) form.append("language", language)

    const response = await this.request(`${baseUrl}/v1/speech/transcribe`, { method: "POST", body: form })
    const body = (await response.json().catch(() => ({}))) as Record<string, unknown>

    return {
      text: typeof body.text === "string" ? body.text : "",
      language: typeof body.language === "string" ? body.language : language,
      durationMs:
        typeof body.duration_seconds === "number" && Number.isFinite(body.duration_seconds)
          ? Math.round(body.duration_seconds * 1000)
          : Date.now() - startedAt,
    }
  }

  async synthesize(input: SynthesizeSpeechInput): Promise<SpeechSynthesisResponse> {
    const { wav } = await this.requestWav(input)
    return {
      audioBase64: wav.toString("base64"),
      mimeType: "audio/wav",
    }
  }

  async synthesizeStream(input: SynthesizeSpeechInput): Promise<SpeechSynthesisStreamResponse> {
    // Ultron has no streaming TTS (AC-5): buffer the full WAV and emit it as one chunk.
    const { wav, mimeType } = await this.requestWav(input)
    return {
      stream: Readable.from([wav]),
      mimeType,
    }
  }

  private async requestWav(input: SynthesizeSpeechInput): Promise<{ wav: Buffer; mimeType: string }> {
    const text = input.text.trim()
    if (!text) {
      throw new Error("Speech synthesis failed: OpenUltron received empty text")
    }
    if (text.length > MAX_TTS_CHARS) {
      // Matches the route's /too long to speak/ → 413 mapping; Ultron would refuse anyway.
      throw new Error(`Text too long to speak: OpenUltron accepts at most ${MAX_TTS_CHARS} characters`)
    }

    const baseUrl = resolveOpenUltronBaseUrl(this.options.settings.openultron)
    const openultron = this.options.settings.openultron
    const speed = openultron?.speed
    const body: Record<string, unknown> = { text, voice_id: resolveUltronVoice(openultron?.voiceId) }
    if (speed !== undefined) body.speed = speed

    // R-1: Ultron only produces WAV; a non-wav requested format is reported honestly.
    const requested = input.format ?? this.options.settings.ttsFormat
    if (requested !== "wav") {
      this.options.logger.info({ requested, format: "wav" }, "openultron tts is WAV-only; returning WAV")
    }

    this.options.logger.info(
      { voice: body.voice_id, speed, textLength: text.length, baseUrl },
      "speech.synthesize.openultron",
    )

    const response = await this.request(`${baseUrl}/v1/speech/synthesize`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    })
    const wav = Buffer.from(await response.arrayBuffer())
    const mimeType = response.headers.get("content-type") || "audio/wav"
    return { wav, mimeType }
  }

  /**
   * fetch wrapper: a connection failure means the OpenUltron server is unreachable —
   * raise a clear error the route maps to 503 (AC-6), never fall back silently.
   */
  private async request(url: string, init: RequestInit): Promise<Response> {
    let response: Response
    try {
      response = await fetch(url, {
        ...init,
        headers: { ...openUltronAuthHeaders(), ...(init.headers as Record<string, string> | undefined) },
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      })
    } catch (error) {
      const detail = error instanceof Error ? error.message : String(error)
      throw new Error(`OpenUltron server unreachable at ${url}: ${detail}`)
    }

    if (!response.ok) {
      const detail = (await response.text().catch(() => "")).slice(0, 240)
      throw new Error(`OpenUltron speech request failed (${response.status}): ${detail || response.statusText}`)
    }
    return response
  }
}