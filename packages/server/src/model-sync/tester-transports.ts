import { describeVerdict, extractReply, judgeAcknowledgment, type ReplyFormat } from "./reply-check"
import { classifyError, isGoneResponse } from "./tester-classify"
import { DEFAULT_TIMEOUT, TEST_MAX_TOKENS, TEST_PROMPT, providerHeaders } from "./tester-constants"
import { buildRecommendations } from "./tester-recommendations"
import type { ModelTestResult, TestModelOptions } from "./tester-types"

/**
 * Turn a successful (HTTP 200) response into the test result. The model is
 * "available" only when its reply acknowledges the prompt; an empty reply is
 * unverified (could be a token budget spent on reasoning) and a reply that
 * ignores the prompt is a failure. Neither is `unsupported`, so a later test
 * can still pass.
 */
export async function acknowledgmentResult(
  options: Pick<TestModelOptions, "providerId" | "modelId">,
  latencyMs: number,
  format: ReplyFormat,
  response: Response,
): Promise<ModelTestResult> {
  const { providerId, modelId } = options
  const verdict = judgeAcknowledgment(extractReply(format, await response.json().catch(() => null)))
  if (verdict.kind === "acknowledged") {
    return { providerId, modelId, status: "available", latencyMs, testedAt: Date.now(), acknowledged: true }
  }
  const status = verdict.kind === "empty" ? "unknown" : "error"
  const details = describeVerdict(verdict)
  return {
    providerId,
    modelId,
    status,
    latencyMs,
    errorDetails: details,
    recommendations: buildRecommendations(providerId, status, details),
    testedAt: Date.now(),
  }
}

/** An alternate request for OpenAI-style endpoints that are not /chat/completions. */
export interface OpenAIStyleRequest {
  path: string
  body: Record<string, unknown>
}

/**
 * Tool-call-only models (OpenRouter: "The toolcall model requires a non-empty
 * 'tools' array; it can only respond with a tool choice") refuse the plain
 * test prompt. They are not broken — the tester must send a tool for them to
 * answer at all, so on this error the chat-completions test retries once with
 * a minimal tool; the tool call it answers with is the acknowledgment.
 */
const TOOLS_REQUIRED = /requires a non-empty ['"]tools['"] array|can only respond with a tool choice/i

const TEST_TOOLS = [
  {
    type: "function",
    function: {
      name: "acknowledge",
      description: "Call this tool to acknowledge the test prompt.",
      parameters: { type: "object", properties: { acknowledged: { type: "boolean", description: "Set to true to acknowledge." } } },
    },
  },
]

/**
 * Some models reject the probe's `temperature: 0` outright — "This model
 * accepts 'temperature' only with the value 1" — which says nothing about
 * whether the model works. Retry once without the field so the provider applies
 * its own default instead of reporting a false failure.
 */
const TEMPERATURE_REJECTED = /temperature/i
const TEMPERATURE_INVALID = /invalid|only with|must be|out of range|accepts|not supported|between/i

function withoutTemperature(body: Record<string, unknown>): Record<string, unknown> {
  const { temperature, ...rest } = body as Record<string, unknown> & { temperature?: unknown }
  return rest
}

/**
 * Read an error response's JSON body without trusting it: a gateway may answer
 * with an empty body or the literal `null`, and in Bun `response.json()`
 * resolves to null for both. Accessing `.error` on that would throw a TypeError
 * instead of being classified, so this always returns an object.
 */
async function readJsonObject(response: Response): Promise<Record<string, any>> {
  const value = await response.json().catch(() => null)
  return value !== null && typeof value === "object" ? (value as Record<string, any>) : {}
}

/** The provider's own message, falling back to the HTTP status line. */
async function errorMessageOf(response: Response): Promise<string> {
  const data = await readJsonObject(response)
  const message = data.error?.message ?? data.message
  return typeof message === "string" && message ? message : `HTTP ${response.status}: ${response.statusText}`
}

export async function testModelViaOpenAICompatible(options: TestModelOptions, request?: OpenAIStyleRequest): Promise<ModelTestResult> {
  const { providerId, modelId, apiKey, baseUrl, timeoutMs = DEFAULT_TIMEOUT } = options
  const startTime = Date.now()
  const path = request?.path ?? "/chat/completions"
  const body = request?.body ?? {
    model: modelId,
    messages: [{ role: "user", content: TEST_PROMPT }],
    max_tokens: TEST_MAX_TOKENS,
    temperature: 0,
  }

  const send = (payload: Record<string, unknown>) => {
    const controller = new AbortController()
    const timeoutId = setTimeout(() => controller.abort(), timeoutMs)
    return fetch(`${baseUrl}${path}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(apiKey ? { "Authorization": `Bearer ${apiKey}` } : {}),
        ...providerHeaders(providerId),
      },
      body: JSON.stringify(payload),
      signal: controller.signal,
    }).finally(() => clearTimeout(timeoutId))
  }

  try {
    let response = await send(body)
    const latencyMs = Date.now() - startTime

    if (!response.ok) {
      let payload = body
      let errorMessage = await errorMessageOf(response)

      // Tools-required retry (default chat body only; the /responses shape differs).
      if (!request && TOOLS_REQUIRED.test(errorMessage)) {
        payload = { ...payload, tools: TEST_TOOLS }
        const retried = await send(payload)
        if (retried.ok) {
          return acknowledgmentResult(options, Date.now() - startTime, "chat-completions", retried)
        }
        // Still refused: classify what the provider said to the proper request.
        response = retried
        errorMessage = await errorMessageOf(retried)
      }

      // Temperature-rejected retry: a model that only accepts one temperature
      // (e.g. "accepts 'temperature' only with the value 1") still works — retry
      // without the field so the provider applies its own default.
      if (!request && TEMPERATURE_REJECTED.test(errorMessage) && TEMPERATURE_INVALID.test(errorMessage)) {
        payload = withoutTemperature(payload)
        const retried = await send(payload)
        if (retried.ok) {
          return acknowledgmentResult(options, Date.now() - startTime, "chat-completions", retried)
        }
        response = retried
        errorMessage = await errorMessageOf(retried)
      }

      const { status, details, unsupported } = classifyError(new Error(errorMessage))
      const gone = isGoneResponse(response.status, String(errorMessage))
      const result: ModelTestResult = {
        providerId,
        modelId,
        status,
        latencyMs,
        errorDetails: details,
        testedAt: Date.now(),
        gone,
        ...(unsupported ? { unsupported: true } : {}),
      }
      if (status !== "available") result.recommendations = buildRecommendations(providerId, status, details, response.status)
      return result
    }

    // A 200 only means the endpoint answered: the reply must acknowledge the prompt.
    return acknowledgmentResult(options, latencyMs, request?.path === "/responses" ? "responses" : "chat-completions", response)
  } catch (error) {
    const latencyMs = Date.now() - startTime
    const { status, details, unsupported } = classifyError(error)
    const result: ModelTestResult = {
      providerId,
      modelId,
      status,
      latencyMs,
      errorDetails: details,
      testedAt: Date.now(),
      ...(unsupported ? { unsupported: true } : {}),
    }
    if (status !== "available") result.recommendations = buildRecommendations(providerId, status, details, undefined)
    return result
  }
}

export async function testModelViaAnthropic(options: TestModelOptions): Promise<ModelTestResult> {
  const { providerId, modelId, apiKey, baseUrl = "https://api.anthropic.com/v1", timeoutMs = DEFAULT_TIMEOUT } = options
  const startTime = Date.now()
  
  try {
    const controller = new AbortController()
    const timeoutId = setTimeout(() => controller.abort(), timeoutMs)
    
    const response = await fetch(`${baseUrl}/messages`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "x-api-key": apiKey || "",
        // OpenCode Go accepts bearer auth on /messages; Anthropic ignores it
        ...(apiKey && providerId !== "anthropic" ? { Authorization: `Bearer ${apiKey}` } : {}),
        "anthropic-version": "2023-06-01",
        ...providerHeaders(providerId),
      },
      body: JSON.stringify({
        model: modelId,
        max_tokens: TEST_MAX_TOKENS,
        messages: [{ role: "user", content: TEST_PROMPT }],
      }),
      signal: controller.signal,
    })
    
    clearTimeout(timeoutId)
    const latencyMs = Date.now() - startTime
    
    if (!response.ok) {
      const errorData = await readJsonObject(response)
      const errorMessage = errorData.error?.message || `HTTP ${response.status}: ${response.statusText}`
      const { status, details, unsupported } = classifyError(new Error(errorMessage))
      const gone = isGoneResponse(response.status, String(errorMessage))
      const result: ModelTestResult = {
        providerId,
        modelId,
        status,
        latencyMs,
        errorDetails: details,
        testedAt: Date.now(),
        gone,
        ...(unsupported ? { unsupported: true } : {}),
      }
      if (status !== "available") result.recommendations = buildRecommendations(providerId, status, details, response.status)
      return result
    }

    return acknowledgmentResult(options, latencyMs, "messages", response)
  } catch (error) {
    const latencyMs = Date.now() - startTime
    const { status, details, unsupported } = classifyError(error)
    const result: ModelTestResult = {
      providerId,
      modelId,
      status,
      latencyMs,
      errorDetails: details,
      testedAt: Date.now(),
      ...(unsupported ? { unsupported: true } : {}),
    }
    if (status !== "available") result.recommendations = buildRecommendations(providerId, status, details, undefined)
    return result
  }
}

/** True when the model is listed and accepts tokenization, but generateContent never answered. */
async function googleGenerateHung(modelId: string, apiKey: string | undefined): Promise<boolean> {
  if (!apiKey) return false
  const controller = new AbortController()
  const timeoutId = setTimeout(() => controller.abort(), 5_000)
  try {
    const response = await fetch(
      `https://generativelanguage.googleapis.com/v1beta/models/${modelId}:countTokens?key=${apiKey}`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ contents: [{ parts: [{ text: TEST_PROMPT }] }] }),
        signal: controller.signal,
      },
    )
    return response.ok
  } catch {
    return false
  } finally {
    clearTimeout(timeoutId)
  }
}

export async function testModelViaGoogle(options: TestModelOptions): Promise<ModelTestResult> {
  const { providerId, modelId, apiKey, timeoutMs = DEFAULT_TIMEOUT } = options
  const startTime = Date.now()
  
  try {
    const controller = new AbortController()
    const timeoutId = setTimeout(() => controller.abort(), timeoutMs)
    
    const response = await fetch(`https://generativelanguage.googleapis.com/v1beta/models/${modelId}:generateContent?key=${apiKey}`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        contents: [{ parts: [{ text: TEST_PROMPT }] }],
        generationConfig: { maxOutputTokens: TEST_MAX_TOKENS, temperature: 0 },
      }),
      signal: controller.signal,
    })
    
    clearTimeout(timeoutId)
    const latencyMs = Date.now() - startTime
    
    if (!response.ok) {
      const errorData = await readJsonObject(response)
      const errorMessage = errorData.error?.message || `HTTP ${response.status}: ${response.statusText}`
      const { status, details, unsupported } = classifyError(new Error(errorMessage))
      const gone = isGoneResponse(response.status, String(errorMessage))
      const result: ModelTestResult = {
        providerId,
        modelId,
        status,
        latencyMs,
        errorDetails: details,
        testedAt: Date.now(),
        gone,
        ...(unsupported ? { unsupported: true } : {}),
      }
      if (status !== "available") result.recommendations = buildRecommendations(providerId, status, details, response.status)
      return result
    }

    return acknowledgmentResult(options, latencyMs, "google", response)
  } catch (error) {
    const latencyMs = Date.now() - startTime
    let { status, details, unsupported } = classifyError(error)
    if (
      status === "unknown" &&
      details.toLowerCase().startsWith("timeout") &&
      (await googleGenerateHung(modelId, apiKey))
    ) {
      details = `Timeout: generateContent did not respond within ${timeoutMs}ms (countTokens succeeded — model is listed but generation hung)`
    }
    const result: ModelTestResult = {
      providerId,
      modelId,
      status,
      latencyMs,
      errorDetails: details,
      testedAt: Date.now(),
      ...(unsupported ? { unsupported: true } : {}),
    }
    if (status !== "available") result.recommendations = buildRecommendations(providerId, status, details, undefined)
    return result
  }
}
