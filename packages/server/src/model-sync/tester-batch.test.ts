import assert from "node:assert/strict"
import { mkdtempSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { after, before, beforeEach, describe, it } from "node:test"

// State files live under HOME; keep them away from the real ones. Set before
// the dynamic imports below.
const home = mkdtempSync(join(tmpdir(), "model-sync-tester-batch-"))
process.env.HOME = home
process.env.XDG_DATA_HOME = join(home, "data")
process.env.CODENOMAD_MODELS_CATALOG = join(home, "no-such-catalog.json")
delete process.env.OPENCODE_API_KEY
delete process.env.OPENCODE_GO_API_KEY
delete process.env.OPENAI_API_KEY
process.chdir(home)

let tester: typeof import("./tester")
let service: typeof import("./service")
let mapping: typeof import("./available-models")
let rejections: typeof import("./key-rejections")

const realFetch = globalThis.fetch
let requests: Array<{ url: string; model: string; auth: string | null; tools: boolean }> = []
/** model id → what the stubbed provider answers; default is a 200. */
let answers = new Map<string, { status: number; message: string }>()
/** model id → the text it replies with on a 200 (default "OK"). */
let replies = new Map<string, string>()
/** model id → the tools-required error it answers a tool-less request with; a retried request gets a tool call. */
let toolCallers = new Map<string, string>()

before(async () => {
  tester = await import("./tester")
  service = await import("./service")
  mapping = await import("./available-models")
  rejections = await import("./key-rejections")
  globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(String(init.body)) : {}
    const auth = new Headers(init?.headers).get("authorization")
    requests.push({ url: String(input), model: body.model, auth, tools: Array.isArray(body.tools) })
    const answer = answers.get(body.model)
    if (answer) return Response.json({ error: { message: answer.message } }, { status: answer.status })
    const toolCall = toolCallers.get(body.model)
    if (toolCall && !Array.isArray(body.tools)) return Response.json({ error: { message: toolCall } }, { status: 400 })
    if (toolCall) {
      return Response.json({
        choices: [
          {
            message: { content: null, tool_calls: [{ id: "call_1", type: "function", function: { name: "acknowledge", arguments: "{}" } }] },
            finish_reason: "tool_calls",
          },
        ],
      })
    }
    return Response.json({ choices: [{ message: { content: replies.get(body.model) ?? "OK" }, finish_reason: "stop" }] })
  }) as typeof fetch
})

after(() => {
  globalThis.fetch = realFetch
})

beforeEach(() => {
  requests = []
  answers = new Map()
  replies = new Map()
  toolCallers = new Map()
  for (const { providerId } of rejections.keyRejections.list()) rejections.keyRejections.clear(providerId)
})

describe("classifyError: model unavailable and key variants", () => {
  const classify = (message: string) => tester.classifyError(new Error(message))

  it("treats 'Model is unavailable' and not-supported variants as unsupported", () => {
    for (const message of [
      "Upstream request failed: Model is unavailable.",
      "The model `foo` is not supported",
      "Model foo is not available on this endpoint",
      "This model is no longer available",
      "Unsupported model: foo",
    ]) {
      const result = classify(message)
      assert.equal(result.status, "error", message)
      assert.equal(result.unsupported, true, message)
    }
  })

  it("does not blame the model for outages or request-shape errors", () => {
    assert.equal(classify("HTTP 503: Service Unavailable").unsupported, undefined)
    assert.equal(classify("HTTP 503: Service Unavailable").status, "unknown")
    assert.equal(classify("Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens'.").unsupported, undefined)
  })

  it("recognises a rejected key and an exhausted free allowance", () => {
    assert.equal(classify("Invalid credential").status, "unknown")
    assert.match(classify("Invalid credential").details, /^Authentication error/)
    const free = classify("Free usage limit reached. Free models work in OpenCode")
    assert.equal(free.status, "insufficient_funds")
    assert.match(free.details, /^Usage limit reached \(OpenCode free tier\): /)
  })

  it("isKeyRejection separates a wrong key from a missing key or a model-level 403", () => {
    assert.equal(tester.isKeyRejection("Authentication error: Invalid credential"), true)
    assert.equal(tester.isKeyRejection("Authentication error: Incorrect API key provided: sk-x"), true)
    assert.equal(tester.isKeyRejection("Authentication error: Missing API key."), false)
    assert.equal(tester.isKeyRejection("Authentication error: 403 forbidden for this model"), false)
    assert.equal(tester.isKeyRejection("Timeout: aborted"), false)
  })
})

describe("API key rejection", () => {
  const options = (modelId: string, apiKey = "sk-bad") => ({ providerId: "opencode-go", modelId, apiKey, timeoutMs: 2000 })

  it("is remembered and later tests send nothing until the key changes", async () => {
    answers.set("m1", { status: 401, message: "Invalid credential" })

    const first = await tester.testModel(options("m1"))
    assert.equal(first.status, "unknown")
    assert.equal(first.keyRejected, true)
    assert.equal(first.skipped, undefined)
    assert.equal(requests.length, 1)

    // Same key, other model: not sent, not retested.
    const second = await tester.testModel(options("m2"))
    assert.equal(requests.length, 1, "no request while the same key is rejected")
    assert.equal(second.skipped, true)
    assert.equal(second.keyRejected, true)
    assert.equal(second.status, "unknown")
    assert.match(second.errorDetails ?? "", /^Authentication error: API key rejected/)
    assert.match(second.errorDetails ?? "", /until the key is changed/)

    // A different key: the rejection no longer applies and testing resumes.
    const third = await tester.testModel(options("m2", "sk-new"))
    assert.equal(requests.length, 2)
    assert.equal(requests[1].auth, "Bearer sk-new")
    assert.equal(third.status, "available")
    assert.equal(rejections.keyRejections.list().length, 0, "stale rejection is dropped")
  })

  it("stores only a fingerprint of the key", () => {
    rejections.keyRejections.record("opencode-go", "sk-secret-value", "Invalid credential")
    const [entry] = rejections.keyRejections.list()
    assert.equal(entry.fingerprint, rejections.fingerprintKey("sk-secret-value"))
    assert.ok(!JSON.stringify(entry).includes("sk-secret-value"))
    assert.equal(rejections.keyRejections.find("opencode-go", "sk-other"), null)
  })

  it("is not triggered by a missing key (nothing is sent either)", async () => {
    const result = await tester.testModel({ providerId: "opencode-go", modelId: "m1", timeoutMs: 2000 })
    assert.equal(requests.length, 0)
    assert.match(result.errorDetails ?? "", /^No API key/)
    assert.equal(result.keyRejected, undefined)
  })
})

describe("unsupported providers", () => {
  it("are left unverified instead of being marked as an error", async () => {
    const result = await tester.testModel({ providerId: "groq", modelId: "llama", apiKey: "k" })
    assert.equal(result.status, "unknown")
    assert.match(result.errorDetails ?? "", /^Not verified/)
    assert.ok(!result.unsupported)
  })
})

describe("testModelsBatch: one provider at a time", () => {
  it("never interleaves providers and returns results in input order", async () => {
    const finished: string[] = []
    const input = [
      { providerId: "openai", modelId: "a1", apiKey: "k1" },
      { providerId: "opencode-go", modelId: "b1", apiKey: "k2" },
      { providerId: "openai", modelId: "a2", apiKey: "k1" },
      { providerId: "opencode-go", modelId: "b2", apiKey: "k2" },
      { providerId: "openai", modelId: "a3", apiKey: "k1" },
    ]
    const results = await tester.testModelsBatch(input, 2, (providerId) => finished.push(providerId))

    assert.deepEqual(finished, ["openai", "opencode-go"], "providers complete in first-seen order")
    assert.deepEqual(requests.map((r) => r.model).slice(0, 3).sort(), ["a1", "a2", "a3"], "all of openai before any opencode-go")
    assert.deepEqual(requests.map((r) => r.model).slice(3).sort(), ["b1", "b2"])
    assert.deepEqual(results.map((r) => r.modelId), ["a1", "b1", "a2", "b2", "a3"])
    assert.ok(results.every((r) => r.status === "available"))
  })

  it("stops sending to a provider after its key is rejected, then moves on", async () => {
    answers.set("a1", { status: 401, message: "Incorrect API key provided" })
    const input = [
      { providerId: "openai", modelId: "a1", apiKey: "bad" },
      { providerId: "openai", modelId: "a2", apiKey: "bad" },
      { providerId: "openai", modelId: "a3", apiKey: "bad" },
      { providerId: "opencode-go", modelId: "b1", apiKey: "good" },
    ]
    const results = await tester.testModelsBatch(input, 1)

    assert.deepEqual(requests.map((r) => r.model), ["a1", "b1"], "a2 and a3 were not sent")
    assert.deepEqual(results.map((r) => !!r.skipped), [false, true, true, false])
    assert.equal(results[3].status, "available")
  })
})

describe("available-only mapping", () => {
  it("lists only available models and drops 'Model is unavailable' ones from the cache for good", async () => {
    service.clearSyncCache()
    const live = {
      data: ["ok-1", "ok-2", "gone-1", "weird-1"].map((id) => ({
        id,
        name: id,
        type: "chat",
        recommended_api: "chat-completions",
        limit: { context: 128_000, output: 8_000 },
      })),
    }
    const syncFetch = globalThis.fetch
    globalThis.fetch = (async (input: unknown, init?: RequestInit) =>
      String(input).endsWith("/models") ? Response.json(live) : syncFetch(input as RequestInfo, init)) as typeof fetch
    try {
      await service.syncProviderModels("opencode-go", [])
    } finally {
      globalThis.fetch = syncFetch
    }

    answers.set("gone-1", { status: 502, message: "Upstream request failed: Model is unavailable." })
    answers.set("weird-1", { status: 500, message: "Internal server error" })
    const input = ["ok-1", "ok-2", "gone-1", "weird-1"].map((modelId) => ({
      providerId: "opencode-go",
      modelId,
      apiKey: "k",
      timeoutMs: 2000,
    }))
    const results = await tester.testModelsBatch(input)
    service.applyModelTestResults(results)

    const goneResult = results.find((r) => r.modelId === "gone-1")!
    assert.equal(goneResult.unsupported, true)
    assert.equal(goneResult.removed, true)

    const built = mapping.buildAvailableModelsMapping({
      results: service.getCachedSyncResults(),
      removed: service.getRemovedModels(),
      keyRejections: rejections.keyRejections.list(),
    })
    assert.deepEqual(built.map, { "opencode-go": ["ok-1", "ok-2"] })
    const go = built.providers.find((p) => p.providerId === "opencode-go")!
    assert.equal(go.counts.removed, 1)
    assert.equal(go.counts.notVerified, 1, "the 500 stays unverified, not available")
    assert.equal(go.keyRejection, undefined)

    // Re-running skips nothing it shouldn't: the removed model is no longer in the cache to test.
    assert.ok(!service.getCachedModelMap().has("opencode-go/gone-1"))
  })

  it("reports a rejected key and keeps that provider out of the map", () => {
    const built = mapping.buildAvailableModelsMapping({
      results: [
        { providerId: "openai", providerName: "OpenAI", models: [{ id: "gpt-x", name: "gpt-x", status: "unknown" }] },
      ],
      removed: [],
      keyRejections: [{ providerId: "openai", reason: "Incorrect API key", rejectedAt: 1 }],
      now: 5,
    })
    assert.deepEqual(built.map, {})
    assert.equal(built.providers[0].keyRejection?.reason, "Incorrect API key")
    assert.equal(built.providers[0].counts.notVerified, 1)
    assert.equal(built.generatedAt, 5)
  })

  it("keeps timeout and network-delay probes in the available map", () => {
    const built = mapping.buildAvailableModelsMapping({
      results: [
        {
          providerId: "ollama",
          providerName: "Ollama",
          models: [
            { id: "warm", name: "warm", status: "available" },
            {
              id: "cold",
              name: "cold",
              status: "unknown",
              errorDetails: "Timeout: The operation was aborted.",
            },
            {
              id: "net",
              name: "net",
              status: "unknown",
              errorDetails: "Network error: fetch failed",
            },
            {
              id: "empty",
              name: "empty",
              status: "unknown",
              errorDetails: "Not verified: the model returned an empty reply",
            },
          ],
        },
      ],
      removed: [],
      keyRejections: [],
      now: 9,
    })
    assert.deepEqual(built.map, { ollama: ["cold", "net", "warm"] })
    assert.equal(built.providers[0].counts.available, 3)
    assert.equal(built.providers[0].counts.notVerified, 1)
  })
})

describe("acknowledgment of the test prompt", () => {
  const test = (modelId: string) => tester.testModel({ providerId: "opencode-go", modelId, apiKey: "k", timeoutMs: 2000 })

  it("a 200 whose reply acknowledges the prompt is available and verified", async () => {
    replies.set("m", "OK")
    const result = await test("m")
    assert.equal(result.status, "available")
    assert.equal(result.acknowledged, true)
    replies.set("m2", "Okay, I can receive this message.")
    assert.equal((await test("m2")).acknowledged, true)
  })

  it("a 200 that ignores the prompt is a failure, not available, and stays retestable", async () => {
    replies.set("m", "I am a large language model trained by Example Corp.")
    const result = await test("m")
    assert.equal(result.status, "error")
    assert.equal(result.acknowledged, undefined)
    assert.match(result.errorDetails ?? "", /^No acknowledgment/)
    assert.ok(!result.unsupported, "never deleted for a wrong reply")
  })

  it("an empty reply is unverified, not available", async () => {
    replies.set("m", "")
    const result = await test("m")
    assert.equal(result.status, "unknown")
    assert.match(result.errorDetails ?? "", /empty reply/)
  })

  it("only an acknowledged test sets verifiedAt in the cache, and a later failure clears it", async () => {
    service.clearSyncCache()
    const live = { data: ["v-1"].map((id) => ({ id, name: id, type: "chat", recommended_api: "chat-completions", limit: { context: 1000, output: 100 } })) }
    const f = globalThis.fetch
    globalThis.fetch = (async (input: unknown, init?: RequestInit) =>
      String(input).endsWith("/models") ? Response.json(live) : f(input as RequestInfo, init)) as typeof fetch
    try {
      await service.syncProviderModels("opencode-go", [])
    } finally {
      globalThis.fetch = f
    }
    const cached = () => service.getCachedModelMap().get("opencode-go/v-1")!
    assert.equal(cached().verifiedAt, undefined)

    service.applyModelTestResults([await test("v-1")])
    assert.equal(cached().status, "available")
    assert.ok(cached().verifiedAt)

    replies.set("v-1", "no idea")
    service.applyModelTestResults([await test("v-1")])
    assert.equal(cached().verifiedAt, undefined)
  })

  it("a later timeout keeps a previously verified model available", async () => {
    service.clearSyncCache()
    const live = { data: ["v-slow"].map((id) => ({ id, name: id, type: "chat", recommended_api: "chat-completions", limit: { context: 1000, output: 100 } })) }
    const f = globalThis.fetch
    globalThis.fetch = (async (input: unknown, init?: RequestInit) =>
      String(input).endsWith("/models") ? Response.json(live) : f(input as RequestInfo, init)) as typeof fetch
    try {
      await service.syncProviderModels("opencode-go", [])
    } finally {
      globalThis.fetch = f
    }
    const cached = () => service.getCachedModelMap().get("opencode-go/v-slow")!
    service.applyModelTestResults([await test("v-slow")])
    const verifiedAt = cached().verifiedAt
    assert.ok(verifiedAt)

    service.applyModelTestResults([{
      providerId: "opencode-go",
      modelId: "v-slow",
      status: "unknown",
      errorDetails: "Timeout: The operation was aborted.",
      testedAt: Date.now(),
    }])
    assert.equal(cached().status, "available")
    assert.equal(cached().verifiedAt, verifiedAt)
    assert.equal(cached().errorDetails, undefined)
  })
})

describe("tool-call-only models", () => {
  const test = (modelId: string) => tester.testModel({ providerId: "openai", modelId, apiKey: "k", timeoutMs: 2000 })
  const TOOLS_REQUIRED = "The toolcall model requires a non-empty 'tools' array; it can only respond with a tool choice"

  it("retries once with a tools array and verifies the tool-call reply", async () => {
    toolCallers.set("scaledown/toolcall:free", TOOLS_REQUIRED)
    const result = await test("scaledown/toolcall:free")
    assert.equal(requests.length, 2, "the plain request is retried once with tools")
    assert.equal(requests[0].tools, false)
    assert.equal(requests[1].tools, true)
    assert.equal(result.status, "available")
    assert.equal(result.acknowledged, true)
  })

  it("does not retry models that answer the plain prompt", async () => {
    const result = await test("plain-model")
    assert.equal(requests.length, 1)
    assert.equal(result.status, "available")
  })

  it("classifies the retry's own error when tools do not help", async () => {
    const f = globalThis.fetch
    globalThis.fetch = (async (_input: unknown, init?: RequestInit) => {
      const body = init?.body ? JSON.parse(String(init.body)) : {}
      if (!Array.isArray(body.tools)) return Response.json({ error: { message: TOOLS_REQUIRED } }, { status: 400 })
      return Response.json({ error: { message: "HTTP 404: Not Found" } }, { status: 404 })
    }) as typeof fetch
    try {
      const result = await test("toolcall-gone")
      assert.equal(result.status, "error")
      assert.match(result.errorDetails ?? "", /^Model not found/)
      assert.equal(result.unsupported, true)
    } finally {
      globalThis.fetch = f
    }
  })
})

describe("version-group aliases with no endpoints", () => {
  const MESSAGE = "No endpoints available for any model in version group for ~latest alias"

  it("flags them as errors but keeps them in the list", () => {
    const result = tester.classifyError(new Error(MESSAGE))
    assert.equal(result.status, "error")
    assert.match(result.details, /^Model unavailable: no live endpoints/)
    assert.equal(result.unsupported, undefined, "possibly transient: never auto-removed")
  })

  it("explains the class in the recommendations", () => {
    const result = tester.classifyError(new Error(MESSAGE))
    assert.match(tester.buildRecommendations("openrouter", result.status, result.details).join(" "), /no live endpoints/)
  })
})
