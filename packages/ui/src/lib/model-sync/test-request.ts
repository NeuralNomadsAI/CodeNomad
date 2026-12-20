/**
 * The request the server sends when it tests a model, as shown in the
 * test-details dialog. Mirrors `testModel` in the server tester: Ollama is
 * tested on its own /api/generate endpoint, and every other provider routes
 * by API format (OpenCode serves each model on one API).
 */

import type { SyncedModelRow } from "./filter-models"

export const TEST_PROMPT = "Say 'OK' if you can receive this message."
export const TEST_TIMEOUT_MS = 15000
/** Room for a short "OK" even from models that think for a few tokens first. */
export const TEST_MAX_TOKENS = 64

export function testRequestFor(model: Pick<SyncedModelRow, "modelId" | "apiFormat" | "providerId">): Record<string, unknown> {
  const format = model.apiFormat || "chat-completions"
  const base = { method: "POST", prompt: TEST_PROMPT, timeoutMs: TEST_TIMEOUT_MS }
  // Google Gemini uses the Generative Language API, not OpenAI chat/completions.
  if (model.providerId === "google") {
    return {
      endpoint: `/v1beta/models/${model.modelId}:generateContent`,
      host: "https://generativelanguage.googleapis.com",
      ...base,
      body: {
        contents: [{ parts: [{ text: TEST_PROMPT }] }],
        generationConfig: { maxOutputTokens: TEST_MAX_TOKENS, temperature: 0 },
      },
      note: "API key is passed as a query parameter. Some newer Gemini Flash models can hang on generateContent; the tester reports that separately from auth or quota errors.",
    }
  }
  // Ollama is not OpenAI-shaped: the tester posts to /api/generate, never /chat/completions.
  if (model.providerId === "ollama") {
    return {
      endpoint: "/api/generate",
      ...base,
      body: { model: model.modelId, prompt: TEST_PROMPT, stream: false, think: false, options: { num_predict: TEST_MAX_TOKENS, temperature: 0 } },
      note: "Reasoning models that reject the think flag are retried once without it; a model that refuses to generate is checked on the embed endpoints.",
    }
  }
  switch (format) {
    case "messages":
      return {
        endpoint: "/messages",
        ...base,
        body: { model: model.modelId, max_tokens: TEST_MAX_TOKENS, messages: [{ role: "user", content: TEST_PROMPT }] },
      }
    case "responses":
      return {
        endpoint: "/responses",
        ...base,
        body: { model: model.modelId, input: TEST_PROMPT, max_output_tokens: TEST_MAX_TOKENS },
      }
    case "chat-completions":
      return {
        endpoint: "/chat/completions",
        ...base,
        body: { model: model.modelId, messages: [{ role: "user", content: TEST_PROMPT }], max_tokens: TEST_MAX_TOKENS, temperature: 0 },
        note: "Models that require a tools array are retried once with a minimal tools definition, so tool-call-only models can answer.",
      }
    default:
      return { api: format, note: `No request is sent: the "${format}" API is not tested yet, so this model stays unverified.` }
  }
}
