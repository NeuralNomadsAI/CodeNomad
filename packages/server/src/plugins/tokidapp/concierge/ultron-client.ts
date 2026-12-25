/**
 * HTTP client for the Ultron sidecar (openultron-voice, default :9978).
 * CodeNomad calls this server-side on loopback only — keys never reach the browser.
 *
 * @module ultron-client
 */

import fs from "fs"
import os from "os"
import path from "path"
import { openAiUsage } from "../../../lib/ai-usage"
import type { ResolvedUsage } from "../../../lib/ai-usage"
import { loadSettingsEnv } from "../../../model-sync/tester-provider-settings"

const DEFAULT_BASE = "http://127.0.0.1:9978"
const DEFAULT_TIMEOUT_MS = 120_000

export interface UltronConfig {
  baseUrl: string
  apiKey?: string
  timeoutMs: number
}

export interface UltronTranscribeResult {
  text: string
  language?: string
  confidence?: number
  duration_seconds?: number
}

export interface UltronChatMessage {
  role: "system" | "user" | "assistant" | "tool"
  content?: string
  tool_call_id?: string
  name?: string
}

export interface UltronToolCall {
  id: string
  name: string
  arguments: string
}

export interface UltronChatResult {
  content: string
  toolCalls: UltronToolCall[]
  model?: string
  /** Token counts, when the sidecar reported any. */
  usage?: ResolvedUsage | null
}

function readEnvFileValue(file: string, name: string): string | undefined {
  try {
    const line = fs.readFileSync(file, "utf8").split(/\r?\n/).find((l) => l.startsWith(`${name}=`))
    const value = line?.slice(name.length + 1).trim().replace(/^(["'])(.*)\1$/, "$2")
    return value || undefined
  } catch {
    return undefined
  }
}

function discoverApiKey(env: NodeJS.ProcessEnv = process.env): string | undefined {
  const direct =
    env.ULTRON_API_KEY?.trim() ||
    env.OPENJARVIS_API_KEY?.trim()
  if (direct) return direct

  // The settings-page "environment variables" (config.yaml server.environmentVariables) only reach
  // spawned OpenCode instances, not process.env, so read them from the file.
  const fromSettings = settingsEnv()
  const settingsKey = fromSettings.ULTRON_API_KEY?.trim() || fromSettings.OPENJARVIS_API_KEY?.trim()
  if (settingsKey) return settingsKey

  const roots = [env.STARWORLD, env.CLI_WORKSPACE_ROOT, path.join(os.homedir(), "starworld")]
  for (const root of roots) {
    if (!root?.trim()) continue
    const base = root.trim()
    const fromEnv =
      readEnvFileValue(path.join(base, ".env.local"), "ULTRON_API_KEY") ??
      readEnvFileValue(path.join(base, ".env"), "ULTRON_API_KEY") ??
      readEnvFileValue(path.join(base, ".env.local"), "OPENJARVIS_API_KEY") ??
      readEnvFileValue(path.join(base, ".env"), "OPENJARVIS_API_KEY")
    if (fromEnv) return fromEnv
  }
  return undefined
}

function settingsEnv(): Record<string, string> {
  try {
    return loadSettingsEnv()
  } catch {
    return {}
  }
}

export function resolveUltronConfig(env: NodeJS.ProcessEnv = process.env): UltronConfig {
  const baseUrl = (env.ULTRON_API_BASE?.trim() || settingsEnv().ULTRON_API_BASE?.trim() || DEFAULT_BASE).replace(/\/+$/, "")
  return {
    baseUrl,
    apiKey: discoverApiKey(env),
    timeoutMs: Number.parseInt(env.ULTRON_TIMEOUT_MS || String(DEFAULT_TIMEOUT_MS), 10) || DEFAULT_TIMEOUT_MS,
  }
}

function authHeaders(config: UltronConfig): Record<string, string> {
  return config.apiKey ? { authorization: `Bearer ${config.apiKey}` } : {}
}

export async function ultronHealth(
  config: UltronConfig = resolveUltronConfig(),
  fetchImpl: typeof fetch = fetch,
): Promise<boolean> {
  try {
    const res = await fetchImpl(`${config.baseUrl}/health`, {
      signal: AbortSignal.timeout(5000),
      headers: authHeaders(config),
    })
    return res.ok
  } catch {
    return false
  }
}

export async function ultronTranscribe(
  wavBytes: Buffer,
  options?: {
    language?: string
    signal?: AbortSignal
    config?: UltronConfig
    fetchImpl?: typeof fetch
  },
): Promise<UltronTranscribeResult> {
  const config = options?.config ?? resolveUltronConfig()
  const fetchImpl = options?.fetchImpl ?? fetch
  const form = new FormData()
  form.append("file", new Blob([new Uint8Array(wavBytes)], { type: "audio/wav" }), "utterance.wav")

  const url = new URL(`${config.baseUrl}/v1/speech/transcribe`)
  if (options?.language) url.searchParams.set("language", options.language)

  const res = await fetchImpl(url.toString(), {
    method: "POST",
    headers: authHeaders(config),
    body: form,
    signal: options?.signal ?? AbortSignal.timeout(config.timeoutMs),
  })

  if (!res.ok) {
    const detail = await res.text().catch(() => "")
    throw new Error(`Ultron transcribe ${res.status}: ${detail.slice(0, 240)}`)
  }

  const data = (await res.json()) as Record<string, unknown>
  return {
    text: typeof data.text === "string" ? data.text : "",
    language: typeof data.language === "string" ? data.language : undefined,
    confidence: typeof data.confidence === "number" ? data.confidence : undefined,
    duration_seconds: typeof data.duration_seconds === "number" ? data.duration_seconds : undefined,
  }
}

export async function ultronChat(
  messages: UltronChatMessage[],
  tools: unknown[],
  options?: {
    model?: string
    stream?: boolean
    onDelta?: (text: string) => void
    signal?: AbortSignal
    config?: UltronConfig
  },
): Promise<UltronChatResult> {
  const config = options?.config ?? resolveUltronConfig()
  const model = options?.model?.trim() || process.env.ULTRON_VOICE_MODEL?.trim() || "qwen3:8b"
  const stream = options?.stream === true

  const body: Record<string, unknown> = {
    model,
    messages,
    stream,
    max_tokens: 2048,
  }
  if (tools.length > 0) {
    body.tools = tools
    body.tool_choice = "auto"
  }

  const res = await fetch(`${config.baseUrl}/v1/chat/completions`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      ...authHeaders(config),
    },
    body: JSON.stringify(body),
    signal: options?.signal ?? AbortSignal.timeout(config.timeoutMs),
  })

  if (!res.ok) {
    const detail = await res.text().catch(() => "")
    throw new Error(`Ultron chat ${res.status}: ${detail.slice(0, 240)}`)
  }

  if (!stream) {
    const data = (await res.json()) as any
    const choice = data.choices?.[0]
    const message = choice?.message ?? {}
    const toolCalls: UltronToolCall[] = []
    if (Array.isArray(message.tool_calls)) {
      for (const tc of message.tool_calls) {
        if (tc?.type === "function" && tc.function?.name) {
          toolCalls.push({
            id: tc.id || `call_${Date.now()}`,
            name: tc.function.name,
            arguments:
              typeof tc.function.arguments === "string"
                ? tc.function.arguments
                : JSON.stringify(tc.function.arguments ?? {}),
          })
        }
      }
    }
    return {
      content: typeof message.content === "string" ? message.content : "",
      toolCalls,
      model: typeof data.model === "string" ? data.model : model,
      usage: openAiUsage({ usage: data.usage }),
    }
  }

  if (!res.body) throw new Error("Ultron chat stream: empty body")

  let content = ""
  let usage: ResolvedUsage | null = null
  const toolCalls: UltronToolCall[] = []
  const toolArgBuffers = new Map<number, { id: string; name: string; args: string }>()
  const reader = res.body.getReader()
  const decoder = new TextDecoder()
  let buffer = ""

  while (true) {
    const { value, done } = await reader.read()
    if (done) break
    buffer += decoder.decode(value, { stream: true })
    const lines = buffer.split("\n")
    buffer = lines.pop() ?? ""
    for (const line of lines) {
      const trimmed = line.trim()
      if (!trimmed.startsWith("data:")) continue
      const payload = trimmed.slice(5).trim()
      if (payload === "[DONE]") continue
      let json: any
      try {
        json = JSON.parse(payload)
      } catch {
        continue
      }
      // Usage arrives on a last chunk that has no choices
      usage = openAiUsage({ usage: json.usage }) ?? usage
      const delta = json.choices?.[0]?.delta
      if (!delta) continue
      if (typeof delta.content === "string" && delta.content) {
        content += delta.content
        options?.onDelta?.(delta.content)
      }
      if (Array.isArray(delta.tool_calls)) {
        for (const tc of delta.tool_calls) {
          const idx = typeof tc.index === "number" ? tc.index : 0
          let entry = toolArgBuffers.get(idx)
          if (!entry) {
            entry = { id: tc.id || `call_${idx}`, name: "", args: "" }
            toolArgBuffers.set(idx, entry)
          }
          if (tc.id) entry.id = tc.id
          if (tc.function?.name) entry.name = tc.function.name
          if (typeof tc.function?.arguments === "string") entry.args += tc.function.arguments
        }
      }
    }
    if (options?.signal?.aborted) break
  }

  for (const entry of toolArgBuffers.values()) {
    if (entry.name) {
      toolCalls.push({ id: entry.id, name: entry.name, arguments: entry.args || "{}" })
    }
  }

  return { content, toolCalls, model, usage }
}

export interface UltronSynthResult {
  wav: Buffer
  sampleRate: number
  voiceId?: string
}

export async function ultronSynthesize(
  text: string,
  options?: { voice?: string; speed?: number; signal?: AbortSignal; config?: UltronConfig },
): Promise<UltronSynthResult> {
  const config = options?.config ?? resolveUltronConfig()
  const res = await fetch(`${config.baseUrl}/v1/speech/synthesize`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      ...authHeaders(config),
    },
    body: JSON.stringify({
      text,
      ...(options?.voice ? { voice_id: options.voice } : {}),
      ...(options?.speed ? { speed: options.speed } : {}),
    }),
    signal: options?.signal ?? AbortSignal.timeout(config.timeoutMs),
  })

  if (!res.ok) {
    const detail = await res.text().catch(() => "")
    throw new Error(`Ultron synthesize ${res.status}: ${detail.slice(0, 240)}`)
  }

  const sampleRate = Number.parseInt(res.headers.get("x-sample-rate") || "22050", 10) || 22050
  const voiceId = res.headers.get("x-voice-id") || undefined
  const wav = Buffer.from(await res.arrayBuffer())
  return { wav, sampleRate, voiceId }
}

/** Wrap mono PCM16 LE into a minimal WAV container. */
export function pcm16ToWav(pcm: Buffer, sampleRate = 24000): Buffer {
  const dataSize = pcm.length
  const header = Buffer.alloc(44)
  header.write("RIFF", 0)
  header.writeUInt32LE(36 + dataSize, 4)
  header.write("WAVE", 8)
  header.write("fmt ", 12)
  header.writeUInt32LE(16, 16)
  header.writeUInt16LE(1, 20)
  header.writeUInt16LE(1, 22)
  header.writeUInt32LE(sampleRate, 24)
  header.writeUInt32LE(sampleRate * 2, 28)
  header.writeUInt16LE(2, 32)
  header.writeUInt16LE(16, 34)
  header.write("data", 36)
  header.writeUInt32LE(dataSize, 40)
  return Buffer.concat([header, pcm])
}

/** Parse mono PCM16 WAV; returns samples and sample rate. */
export function parseWavPcm16(wav: Buffer): { samples: Int16Array; sampleRate: number } {
  if (wav.length < 44 || wav.toString("ascii", 0, 4) !== "RIFF") {
    throw new Error("Invalid WAV from Ultron TTS")
  }
  const sampleRate = wav.readUInt32LE(24)
  let offset = 12
  while (offset + 8 <= wav.length) {
    const id = wav.toString("ascii", offset, offset + 4)
    const size = wav.readUInt32LE(offset + 4)
    const dataStart = offset + 8
    if (id === "data") {
      const pcm = wav.subarray(dataStart, dataStart + size)
      const samples = new Int16Array(pcm.length >> 1)
      for (let i = 0; i < samples.length; i++) samples[i] = pcm.readInt16LE(i * 2)
      return { samples, sampleRate }
    }
    offset = dataStart + size + (size & 1)
  }
  throw new Error("WAV data chunk not found")
}