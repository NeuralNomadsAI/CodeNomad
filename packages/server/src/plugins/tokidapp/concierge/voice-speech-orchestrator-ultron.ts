import { AudioBuffer } from "./audio-buffer"
import type { CreateVoiceSessionParams, StatusCallback, VoiceSession, VoiceSessionStatus } from "./voice-speech-orchestrator-types"
import { LOG_PREFIX } from "./voice-speech-orchestrator-llm"
import { detectSpeechLanguage, planVoiceLocales, translateSpeechText } from "./voice-translate"
import type { SpeechLang } from "./voice-translate"
import { VOICE_INSTRUCTIONS, isFillerTranscript, sanitizeAsrText, sanitizeSpeechText, stripThinkingContent } from "./speech-sanitize"
import { onVoiceSessionEnd as realOnVoiceSessionEnd } from "./voice-session-end"
import type { VoiceSessionEndReason } from "./voice-session-end"
import { meterVoiceTurn } from "../../../lib/ai-usage"
import { openVoiceAgentSession } from "./voice-session-start"
import {
  parseWavPcm16,
  pcm16ToWav,
  resolveUltronConfig,
  ultronChat,
  ultronHealth,
  ultronSynthesize,
  ultronTranscribe,
  type UltronChatMessage,
  type UltronConfig,
} from "./ultron-client"
import { createTo24kResampler, int16ToPcm16Bytes } from "./pcm-resample"
import { tools } from "./deepgram-realtime-tools"
import { executeTool, TOOL_TIMEOUT_MS } from "./deepgram-realtime-exec"
import { DEFAULT_VOICE, STARGUARD_BASE, WORKSPACE_ROOT } from "./deepgram-realtime-config"
import { destructiveVoiceRefusal, isDestructiveVoiceTool } from "./voice-tool-guard"

const INPUT_SAMPLE_RATE = 24000
const END_SILENCE_MS = 700
const MIN_SPEECH_MS = 250
const RMS_SPEECH_THRESHOLD = 450
const MAX_TOOL_ROUNDS = 6

function rmsPcm16Base64(b64: string): number {
  const buf = Buffer.from(b64, "base64")
  if (buf.length < 2) return 0
  let sum = 0
  const samples = buf.length >> 1
  for (let i = 0; i < samples; i++) {
    const s = buf.readInt16LE(i * 2)
    sum += s * s
  }
  return Math.sqrt(sum / samples)
}

function splitTtsSentences(text: string): string[] {
  const parts = text
    .split(/(?<=[.!?])\s+/)
    .map((s) => s.trim())
    .filter(Boolean)
  return parts.length > 0 ? parts : [text.trim()].filter(Boolean)
}

export function createUltronSession(params: CreateVoiceSessionParams): VoiceSession {
  const {
    sessionId,
    voice,
    enrichedInstructions,
    chatSessionId,
    locale = "en",
    interpret = false,
    sendToClient,
  } = params

  const onVoiceSessionEnd = params.localEngines?.onSessionEnd ?? realOnVoiceSessionEnd
  const ultronConfig: UltronConfig = resolveUltronConfig()
  const ttsVoice = voice && voice !== "ultron" ? voice : process.env.ULTRON_TTS_VOICE?.trim() || DEFAULT_VOICE
  const localePlan = planVoiceLocales({ locale, interpret })
  const createdAt = Date.now()

  let agentSessionId: string | undefined
  void openVoiceAgentSession({ chatSessionId, engine: "ultron" }).then((id) => {
    if (id) agentSessionId = id
  })

  let currentStatus: VoiceSessionStatus = "connecting"
  const statusCallbacks: StatusCallback[] = []
  let transcriptCb: (text: string, isFinal: boolean) => void = () => {}
  let responseCb: (text: string) => void = () => {}
  let audioCb: (base64Chunk: string) => void = () => {}
  let errorCb: (err: Error) => void = () => {}

  function emitStatus(status: VoiceSessionStatus) {
    currentStatus = status
    for (const cb of statusCallbacks) cb(status)
  }

  interface ConversationMessage {
    role: "system" | "user" | "assistant"
    content: string
    timestamp: number
  }
  const conversation: ConversationMessage[] = []
  const transcript: string[] = []
  let connected = false
  let responseInProgress = false
  let lastUserLang: SpeechLang = locale === "id" ? "id" : "en"
  let turnAbort: AbortController | null = null
  let ttsAbort: AbortController | null = null
  let sttAbort = new AbortController()
  /** Speech transcribed while another turn was running, answered right after it. */
  let unansweredText = ""

  const systemPrompt =
    (enrichedInstructions ? VOICE_INSTRUCTIONS + "\n\n" + enrichedInstructions : "You are Star World Assistant.") +
    "\n\n# Voice Behavior\n" +
    "- Keep responses concise and goal-oriented.\n" +
    "- Format when helpful:\n" +
    "  <response>...</response>\n"
  conversation.push({ role: "system", content: systemPrompt, timestamp: Date.now() })

  const audioBuffer = new AudioBuffer({ label: `ultron-${sessionId}` })
  let inSpeech = false
  let speechStartedAt = 0
  let silenceTimer: ReturnType<typeof setTimeout> | null = null

  function clearSilenceTimer() {
    if (silenceTimer !== null) {
      clearTimeout(silenceTimer)
      silenceTimer = null
    }
  }

  async function commitUtterance() {
    clearSilenceTimer()
    inSpeech = false
    if (!audioBuffer.hasMinimum()) {
      audioBuffer.reset()
      return
    }
    const chunks = audioBuffer.commit()
    const pcm = Buffer.concat(chunks.map((c) => Buffer.from(c, "base64")))
    audioBuffer.reset()
    if (pcm.length < INPUT_SAMPLE_RATE / 10) return

    emitStatus("processing")
    const signal = sttAbort.signal
    try {
      const wav = pcm16ToWav(pcm, INPUT_SAMPLE_RATE)
      const stt = await ultronTranscribe(wav, {
        language: localePlan.sttLanguage ?? undefined,
        signal,
        config: ultronConfig,
      })
      if (signal.aborted) return
      const sanitized = sanitizeAsrText(stt.text)
      if (!sanitized.trim() || isFillerTranscript(sanitized)) {
        if (!responseInProgress) emitStatus("idle")
        return
      }
      transcriptCb(sanitized, true)
      transcript.push(`[user] ${sanitized}`)
      if (responseInProgress) unansweredText = `${unansweredText} ${sanitized}`.trim()
      else await processUserTurn(sanitized)
    } catch (err) {
      if (signal.aborted) return
      errorCb(err instanceof Error ? err : new Error(String(err)))
    }
  }

  function scheduleEndOfSpeech() {
    clearSilenceTimer()
    silenceTimer = setTimeout(() => {
      silenceTimer = null
      if (inSpeech) void commitUtterance()
    }, END_SILENCE_MS)
  }

  async function speakSentences(text: string) {
    const sentences = splitTtsSentences(sanitizeSpeechText(text))
    ttsAbort?.abort()
    ttsAbort = new AbortController()
    const signal = ttsAbort.signal
    emitStatus("speaking")
    for (const sentence of sentences) {
      if (signal.aborted) break
      try {
        const { wav, sampleRate } = await ultronSynthesize(sentence, {
          voice: ttsVoice,
          signal,
          config: ultronConfig,
        })
        const { samples, sampleRate: wavRate } = parseWavPcm16(wav)
        const rate = sampleRate || wavRate
        const resampler = createTo24kResampler(rate)
        const out = resampler.push(samples)
        const tail = resampler.end()
        const merged = new Int16Array(out.length + tail.length)
        merged.set(out, 0)
        merged.set(tail, out.length)
        if (merged.length > 0) {
          audioCb(int16ToPcm16Bytes(merged).toString("base64"))
        }
      } catch (err) {
        if (signal.aborted) break
        console.error(`${LOG_PREFIX} Ultron TTS error:`, (err as Error).message)
      }
    }
    if (!signal.aborted) emitStatus("idle")
  }

  async function runToolLoop(initialMessages: UltronChatMessage[]): Promise<string> {
    let messages = initialMessages
    for (let round = 0; round < MAX_TOOL_ROUNDS; round++) {
      const result = await ultronChat(messages, tools, {
        stream: true,
        signal: turnAbort?.signal,
        config: ultronConfig,
        onDelta: (delta) => {
          sendToClient?.(JSON.stringify({ type: "stream", content: delta, engine: "ultron" }))
        },
      })

      // Every round is its own generation. Without reported usage the counts are estimated.
      meterVoiceTurn({
        ctx: { chatSessionId, userId: params.userId, agentSessionId },
        modelId: result.model || process.env.ULTRON_VOICE_MODEL?.trim() || "qwen3:8b",
        provider: "ultron",
        ...(round > 0 ? { eventType: "TOOL_CALL" as const } : {}),
        usage: result.usage,
        promptText: messages.map((m) => m.content ?? "").join("\n"),
        completionText: result.content,
      })

      if (result.toolCalls.length === 0) {
        return stripThinkingContent(result.content)
      }

      messages = [
        ...messages,
        {
          role: "assistant",
          content: result.content || null,
          tool_calls: result.toolCalls.map((tc) => ({
            id: tc.id,
            type: "function",
            function: { name: tc.name, arguments: tc.arguments },
          })),
        } as any,
      ]

      for (const tc of result.toolCalls) {
        if (isDestructiveVoiceTool(tc.name)) {
          const refusal = destructiveVoiceRefusal(tc.name)
          console.warn(`${LOG_PREFIX} ${refusal}`)
          messages.push({
            role: "tool",
            tool_call_id: tc.id,
            name: tc.name,
            content: refusal,
          })
          continue
        }
        let toolResult = ""
        try {
          toolResult = await Promise.race([
            executeTool(tc.name, tc.arguments, {
              workspaceRoot: WORKSPACE_ROOT,
              starguardBase: STARGUARD_BASE,
              sessionId,
              sendFn: sendToClient,
            }),
            new Promise<string>((_, reject) =>
              setTimeout(() => reject(new Error(`Tool ${tc.name} timed out`)), TOOL_TIMEOUT_MS),
            ),
          ])
        } catch (err) {
          toolResult = `Tool error: ${(err as Error).message}`
        }
        messages.push({
          role: "tool",
          tool_call_id: tc.id,
          name: tc.name,
          content: toolResult,
        })
        sendToClient?.(
          JSON.stringify({
            type: "tool_result",
            name: tc.name,
            result: toolResult.slice(0, 2000),
            engine: "ultron",
          }),
        )
      }
    }
    return ""
  }

  async function processUserTurn(userText: string) {
    if (responseInProgress) return
    responseInProgress = true
    turnAbort?.abort()
    turnAbort = new AbortController()
    const signal = turnAbort.signal
    emitStatus("processing")

    try {
      const detected = detectSpeechLanguage(userText)
      lastUserLang = locale === "auto" ? detected : locale === "id" ? "id" : "en"
      const plan = planVoiceLocales({ locale, interpret, detectedFromText: detected })

      let llmUserText = userText
      if (plan.llmLang !== plan.userLang || (interpret && detected !== "en")) {
        const fromLang = interpret ? detected : plan.userLang
        if (fromLang !== plan.llmLang) {
          llmUserText = await translateSpeechText(userText, fromLang, plan.llmLang)
        }
      }

      conversation.push({ role: "user", content: llmUserText, timestamp: Date.now() })
      const recent = conversation.slice(-30)
      const chatMessages: UltronChatMessage[] = recent.map((m) => ({
        role: m.role,
        content: m.content,
      }))

      const reply = await runToolLoop(chatMessages)
      if (signal.aborted || !reply.trim()) return

      conversation.push({ role: "assistant", content: reply, timestamp: Date.now() })
      let speakText = reply
      const ttsLang = interpret ? lastUserLang : plan.ttsLang
      if (ttsLang !== plan.llmLang) {
        speakText = await translateSpeechText(reply, plan.llmLang, ttsLang)
      }
      if (signal.aborted) return
      speakText = sanitizeSpeechText(speakText)
      transcript.push(`[assistant] ${speakText}`)
      responseCb(speakText)

      await speakSentences(speakText)
    } catch (err) {
      if (signal.aborted) return
      errorCb(err instanceof Error ? err : new Error(String(err)))
    } finally {
      responseInProgress = false
      if (currentStatus !== "speaking") emitStatus("idle")
      const next = unansweredText
      unansweredText = ""
      if (next) void processUserTurn(next)
    }
  }

  void ultronHealth(ultronConfig).then((ok) => {
    connected = ok
    emitStatus(ok ? "connected" : "error")
    if (!ok) {
      errorCb(new Error("Ultron sidecar unreachable at " + ultronConfig.baseUrl))
    }
  })

  const session: VoiceSession = {
    engine: "ultron",
    sessionId,
    get connected() {
      return connected
    },

    sendAudio(chunk: string) {
      if (responseInProgress) return
      audioBuffer.addChunk(chunk)
      const rms = rmsPcm16Base64(chunk)
      const now = Date.now()
      if (rms >= RMS_SPEECH_THRESHOLD) {
        if (!inSpeech) {
          inSpeech = true
          speechStartedAt = now
        }
        scheduleEndOfSpeech()
      } else if (inSpeech && now - speechStartedAt >= MIN_SPEECH_MS) {
        scheduleEndOfSpeech()
      }
    },

    speak(text: string) {
      if (!text.trim()) return
      void speakSentences(text)
    },

    finishInput() {
      if (inSpeech) void commitUtterance()
    },

    stop() {
      sttAbort.abort()
      sttAbort = new AbortController()
      unansweredText = ""
      turnAbort?.abort()
      ttsAbort?.abort()
      clearSilenceTimer()
      inSpeech = false
      audioBuffer.reset()
      emitStatus("idle")
    },

    destroy() {
      this.stop()
      onVoiceSessionEnd({
        sessionId,
        engine: "ultron",
        transcript,
        chatSessionId,
        userId: params.userId,
        agentSessionId,
        durationMs: Date.now() - createdAt,
        reason: ultronEndReasons.get(sessionId) ?? "complete",
      })
      connected = false
      emitStatus("error")
    },

    onTranscript: () => {},
    onResponse: () => {},
    onAudio: () => {},
    onCommand: () => {},
    onStatus: (cb: StatusCallback) => {
      statusCallbacks.push(cb)
      cb(currentStatus)
    },
    onError: () => {},
  }

  Object.defineProperty(session, "onTranscript", {
    get: () => transcriptCb,
    set: (cb: (text: string, isFinal: boolean) => void) => {
      transcriptCb = cb
    },
    enumerable: true,
    configurable: true,
  })
  Object.defineProperty(session, "onResponse", {
    get: () => responseCb,
    set: (cb: (text: string) => void) => {
      responseCb = cb
    },
    enumerable: true,
    configurable: true,
  })
  Object.defineProperty(session, "onAudio", {
    get: () => audioCb,
    set: (cb: (chunk: string) => void) => {
      audioCb = cb
    },
    enumerable: true,
    configurable: true,
  })
  Object.defineProperty(session, "onError", {
    get: () => errorCb,
    set: (cb: (err: Error) => void) => {
      errorCb = cb
    },
    enumerable: true,
    configurable: true,
  })

  return session
}

export const ultronEndReasons = new Map<string, VoiceSessionEndReason>()