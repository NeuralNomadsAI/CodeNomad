/**
 * Model tester facade. `testModel` routes a model to its provider transport and
 * `testModelsBatch` runs them provider by provider; the pieces live in:
 *
 *  - tester-types.ts / tester-constants.ts: result shape, prompt and limits
 *  - tester-classify.ts: error text -> status classification
 *  - tester-recommendations.ts: user-facing remediation steps
 *  - tester-provider-settings.ts: API keys, base URLs and API format resolution
 *  - tester-transports.ts / tester-ollama.ts: the per-API test requests
 */
import { keyRejections } from "./key-rejections"
import { isKeyRejection } from "./tester-classify"
import { TEST_PROMPT, TEST_MAX_TOKENS } from "./tester-constants"
import { testModelViaOllama } from "./tester-ollama"
import { PROVIDER_KEY_ENV, resolveApiFormat, resolveApiKey, resolveBaseUrl, resolveMessagesBaseUrl } from "./tester-provider-settings"
import { buildRecommendations } from "./tester-recommendations"
import { testModelViaAnthropic, testModelViaGoogle, testModelViaOpenAICompatible } from "./tester-transports"
import type { ModelTestResult, TestModelOptions } from "./tester-types"

export type { ModelTestResult, TestModelOptions } from "./tester-types"
export { TEST_REQUEST_BODY } from "./tester-constants"
export { buildRecommendations } from "./tester-recommendations"
export { classifyError, isGoneResponse, isKeyRejection } from "./tester-classify"
export { resolveApiFormat } from "./tester-provider-settings"

/** Test a model on the endpoint its API format names. */
function testModelViaApiFormat(options: TestModelOptions, apiFormat: string): Promise<ModelTestResult> {
  switch (apiFormat) {
    case "chat-completions":
      return testModelViaOpenAICompatible(options)
    case "messages":
      // OpenCode's Anthropic models live on a sibling base, not the OpenAI path.
      return testModelViaAnthropic({ ...options, baseUrl: resolveMessagesBaseUrl(options.providerId, options.baseUrl) })
    case "responses":
      // max_output_tokens has a floor of 16 on the Responses API.
      return testModelViaOpenAICompatible(options, {
        path: "/responses",
        body: { model: options.modelId, input: TEST_PROMPT, max_output_tokens: TEST_MAX_TOKENS },
      })
    default: {
      // e.g. Gemini "interactions"/"generate-content": no probe for it yet. Say
      // so rather than send a request that can only fail and mislabel the model.
      const details = `Not verified: the "${apiFormat}" API is not supported by the model tester yet`
      return Promise.resolve({
        providerId: options.providerId,
        modelId: options.modelId,
        status: "unknown",
        latencyMs: 0,
        errorDetails: details,
        recommendations: buildRecommendations(options.providerId, "unknown", details),
        testedAt: Date.now(),
      })
    }
  }
}

export async function testModel(rawOptions: TestModelOptions): Promise<ModelTestResult> {
  const options: TestModelOptions = {
    ...rawOptions,
    apiKey: resolveApiKey(rawOptions.providerId, rawOptions.apiKey),
  }
  const { providerId } = options

  // No key for a cloud provider: say so instead of sending a request that can only fail.
  if (!options.apiKey && PROVIDER_KEY_ENV[providerId]) {
    const details =
      `No API key: set ${PROVIDER_KEY_ENV[providerId].join(" or ")}, ` +
      `add provider.${providerId}.options.apiKey to opencode.json, or run \`opencode auth login\``
    return {
      providerId,
      modelId: options.modelId,
      status: "unknown",
      latencyMs: 0,
      errorDetails: details,
      recommendations: buildRecommendations(providerId, "unknown", details),
      testedAt: Date.now(),
    }
  }
  
  // This exact key was already rejected by the provider: sending more requests
  // can only fail, and the models say nothing about their own availability.
  // Skip until the key changes (the store drops the entry when it sees a new key).
  if (options.apiKey && PROVIDER_KEY_ENV[providerId]) {
    const rejection = keyRejections.find(providerId, options.apiKey)
    if (rejection) {
      const details =
        `Authentication error: API key rejected on ${new Date(rejection.rejectedAt).toISOString()} ` +
        `(${rejection.reason}); not retested until the key is changed`
      return {
        providerId,
        modelId: options.modelId,
        status: "unknown",
        latencyMs: 0,
        errorDetails: details,
        recommendations: buildRecommendations(providerId, "unknown", details),
        testedAt: Date.now(),
        skipped: true,
        keyRejected: true,
      }
    }
  }

  // Set testing status immediately
  const testingResult: ModelTestResult = {
    providerId,
    modelId: options.modelId,
    status: "testing",
    latencyMs: 0,
    testedAt: Date.now(),
  }
  
  try {
    let result: ModelTestResult
    
    switch (providerId) {
      case "openrouter":
      case "openai":
      case "nvidia":
      case "nous":
      case "opencode-go":
      case "opencode":
      case "longcat":
      case "openrouter-fallback":
      case "ornith":
      case "mlx":
      case "mlx-deepseek": {
        const baseUrl = resolveBaseUrl(providerId, options.baseUrl)
        result = await testModelViaApiFormat({ ...options, baseUrl }, resolveApiFormat(providerId, options.modelId))
        break
      }
      case "anthropic":
        result = await testModelViaAnthropic(options)
        break
      case "google":
        result = await testModelViaGoogle(options)
        break
      case "ollama":
        result = await testModelViaOllama(options)
        break
      default: {
        // No tester for this provider (yet): the model is unverified, not broken.
        // "error" would hide it from the picker for a limitation of this tool.
        const details = `Not verified: the model tester does not support provider "${providerId}" yet`
        return {
          providerId,
          modelId: options.modelId,
          status: "unknown",
          latencyMs: 0,
          errorDetails: details,
          recommendations: buildRecommendations(providerId, "unknown", details),
          testedAt: Date.now(),
        }
      }
    }

    if (options.apiKey && PROVIDER_KEY_ENV[providerId] && result.status === "unknown" && isKeyRejection(result.errorDetails)) {
      keyRejections.record(providerId, options.apiKey, result.errorDetails!.replace(/^authentication error:\s*/i, "").slice(0, 160))
      result.keyRejected = true
    }

    return result
  } catch (error) {
    return {
      providerId,
      modelId: options.modelId,
      status: "error",
      latencyMs: Date.now() - testingResult.testedAt,
      errorDetails: error instanceof Error ? error.message : String(error),
      testedAt: Date.now(),
    }
  }
}

/**
 * Batch test, one provider at a time.
 *
 * Providers run strictly in sequence (first-seen order) so a rate limit, a
 * rejected key or a slow local server on one provider cannot disturb another.
 * Within a provider up to `concurrency` models run together, except Ollama,
 * which loads one local model at a time (several at once make them all time
 * out). Once a provider rejects its key, `testModel` skips that provider's
 * remaining models without sending anything. Results come back in input order.
 */
export async function testModelsBatch(
  options: TestModelOptions[],
  concurrency = 3,
  onProviderDone?: (providerId: string, results: ModelTestResult[]) => void,
): Promise<ModelTestResult[]> {
  const results: ModelTestResult[] = new Array(options.length)
  const byProvider = new Map<string, number[]>()
  options.forEach((option, index) => {
    const indexes = byProvider.get(option.providerId)
    if (indexes) indexes.push(index)
    else byProvider.set(option.providerId, [index])
  })

  for (const [providerId, indexes] of byProvider) {
    const queue = [...indexes]
    const lanes = providerId === "ollama" ? 1 : Math.min(Math.max(1, concurrency), queue.length)
    await Promise.all(
      Array.from({ length: lanes }, async () => {
        for (let index = queue.shift(); index !== undefined; index = queue.shift()) {
          results[index] = await testModel(options[index])
        }
      }),
    )
    onProviderDone?.(providerId, indexes.map((index) => results[index]))
  }

  return results
}
