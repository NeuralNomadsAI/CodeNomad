import { GOOGLE_MODELS, type GoogleModelConfig } from "./google"

/**
 * Live model list for the direct Google provider:
 * `GET https://generativelanguage.googleapis.com/v1beta/models`.
 *
 * The live list is authoritative for what a key can address today. The static
 * `GOOGLE_MODELS` catalog only supplies prices, friendly names and capability
 * flags (the API reports none of them), and any static entry the API no longer
 * lists is dropped — a retired or never-released id (e.g. `gemini-1.5-*`,
 * `gemini-3.1-pro-preview`) otherwise sits in the picker and can only fail.
 *
 * Only models that accept `generateContent` and are plain Gemini chat models
 * are kept. TTS, image/video/audio generation, embedding, robotics and
 * computer-use variants, and the floating `*-latest` aliases (duplicates of a
 * pinned id) are dropped.
 */

const GOOGLE_MODELS_URL = "https://generativelanguage.googleapis.com/v1beta/models"
const LIST_TIMEOUT_MS = 10_000
const MAX_PAGES = 5

const NON_CHAT_ID = /tts|image|imagen|banana|veo|lyria|embedding|aqa|live|native-audio|transcribe|robotics|computer-use|omni|-latest$|-customtools$/i

export interface GoogleLiveResult {
  /** Chat models the key can address right now, or null when the fetch failed. */
  models: GoogleModelConfig[] | null
  /** Human-readable failure reason, or null on success. Never thrown. */
  error: string | null
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" ? (value as Record<string, unknown>) : {}
}

function positiveInt(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? value : fallback
}

/** Capabilities for a model the static catalog has never heard of. */
function deriveCapabilities(id: string): GoogleModelConfig["capabilities"] {
  return {
    tools: true,
    image: true,
    video: true,
    audio: true,
    reasoning: !/^gemini-(1\.|2\.0)/.test(id),
    cloud: true,
  }
}

/** Pure: turn one `/models` page into the chat models it lists, merged over the static catalog. */
export function parseGoogleLiveModels(body: unknown): GoogleModelConfig[] {
  const raw = record(body).models
  if (!Array.isArray(raw)) return []

  const known = new Map(GOOGLE_MODELS.map((model) => [model.id, model]))
  const out: GoogleModelConfig[] = []
  const seen = new Set<string>()

  for (const entry of raw) {
    const item = record(entry)
    const id = typeof item.name === "string" ? item.name.replace(/^models\//, "") : ""
    if (!id || seen.has(id) || !id.startsWith("gemini-") || NON_CHAT_ID.test(id)) continue
    const methods = Array.isArray(item.supportedGenerationMethods) ? item.supportedGenerationMethods : []
    if (!methods.includes("generateContent")) continue
    seen.add(id)

    const base = known.get(id)
    const displayName = typeof item.displayName === "string" && item.displayName ? item.displayName : id
    out.push({
      id,
      name: base?.name ?? displayName,
      contextLength: positiveInt(item.inputTokenLimit, base?.contextLength ?? 1_048_576),
      maxOutputTokens: positiveInt(item.outputTokenLimit, base?.maxOutputTokens ?? 65_536),
      // The API publishes no prices; 0 means "unknown" for models outside the catalog.
      inputCostPerToken: base?.inputCostPerToken ?? 0,
      outputCostPerToken: base?.outputCostPerToken ?? 0,
      capabilities: base?.capabilities ?? deriveCapabilities(id),
    })
  }
  return out
}

/** Live list from the Google API (paginated). Never throws. */
export async function fetchGoogleLiveModels(apiKey: string | undefined): Promise<GoogleLiveResult> {
  if (!apiKey) return { models: null, error: "Google: no API key — using the built-in model list" }

  const raw: unknown[] = []
  try {
    let pageToken: string | undefined
    for (let page = 0; page < MAX_PAGES; page++) {
      const url = new URL(GOOGLE_MODELS_URL)
      url.searchParams.set("pageSize", "1000")
      if (pageToken) url.searchParams.set("pageToken", pageToken)
      const response = await fetch(url, {
        headers: { "x-goog-api-key": apiKey },
        signal: AbortSignal.timeout(LIST_TIMEOUT_MS),
      })
      if (!response.ok) {
        return { models: null, error: `Google: live model list failed (HTTP ${response.status}) — using the built-in model list` }
      }
      const body = record(await response.json().catch(() => null))
      if (Array.isArray(body.models)) raw.push(...body.models)
      pageToken = typeof body.nextPageToken === "string" && body.nextPageToken ? body.nextPageToken : undefined
      if (!pageToken) break
    }
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error)
    return { models: null, error: `Google: live model list unreachable (${message}) — using the built-in model list` }
  }

  const models = parseGoogleLiveModels({ models: raw })
  if (models.length === 0) {
    return { models: null, error: "Google: the live list had no Gemini chat models — using the built-in model list" }
  }
  return { models, error: null }
}
