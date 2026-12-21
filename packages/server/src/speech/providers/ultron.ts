import { Readable } from "node:stream"
import type { SpeechSynthesisResponse, SpeechTranscriptionResponse } from "../../api-types"
import type { Logger } from "../../logger"
import type { NormalizedSpeechSettings, SpeechSynthesisStreamResponse, SynthesizeSpeechInput, TranscribeAudioInput } from "../service"
import {
  pcm16ToWav,
  resolveUltronConfig,
  ultronHealth,
  ultronSynthesize,
  ultronTranscribe,
} from "../../plugins/tokidapp/concierge/ultron-client"
import { ULTRON_SPEECH_DEFAULTS, resolveUltronVoice } from "../ultron-defaults"

interface UltronSpeechProviderOptions {
  settings: NormalizedSpeechSettings
  logger: Logger
}

export class UltronSpeechProvider {
  constructor(private readonly options: UltronSpeechProviderOptions) {}

  getCapabilities() {
    const config = resolveUltronConfig()
    return {
      available: true,
      configured: Boolean(config.apiKey),
      provider: "ultron",
      supportsStt: true,
      supportsTts: true,
      supportsStreamingTts: false,
      baseUrl: config.baseUrl,
      sttModel: ULTRON_SPEECH_DEFAULTS.sttModel,
      ttsModel: ULTRON_SPEECH_DEFAULTS.ttsModel,
      ttsVoice: resolveUltronVoice(this.options.settings.ttsVoice),
      ttsFormats: ["wav"],
      streamingTtsFormats: [],
    }
  }

  async transcribe(input: TranscribeAudioInput): Promise<SpeechTranscriptionResponse> {
    const startedAt = Date.now()
    const buffer = Buffer.from(input.audioBase64, "base64")
    this.options.logger.info(
      { bytes: buffer.byteLength, language: input.language },
      "speech.transcribe.ultron",
    )
    const result = await ultronTranscribe(buffer, { language: input.language })
    return {
      text: result.text,
      language: result.language ?? input.language,
      durationMs:
        typeof result.duration_seconds === "number"
          ? Math.round(result.duration_seconds * 1000)
          : Date.now() - startedAt,
    }
  }

  async synthesize(input: SynthesizeSpeechInput): Promise<SpeechSynthesisResponse> {
    const { wav } = await ultronSynthesize(input.text, {
      voice: resolveUltronVoice(this.options.settings.ttsVoice),
    })
    return {
      audioBase64: wav.toString("base64"),
      mimeType: "audio/wav",
    }
  }

  async synthesizeStream(input: SynthesizeSpeechInput): Promise<SpeechSynthesisStreamResponse> {
    const { wav } = await ultronSynthesize(input.text, {
      voice: resolveUltronVoice(this.options.settings.ttsVoice),
    })
    return {
      stream: Readable.from(wav),
      mimeType: "audio/wav",
    }
  }

  /** Health probe for settings UI. */
  async status(): Promise<{ reachable: boolean }> {
    return { reachable: await ultronHealth() }
  }
}