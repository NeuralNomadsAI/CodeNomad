import assert from "node:assert/strict"
import { mkdtempSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { before, describe, it } from "node:test"

// tester imports the service, which reads ~/.config/codenomad and opencode.json
// on load; keep it away from the real ones.
const home = mkdtempSync(join(tmpdir(), "model-sync-tester-"))
process.env.HOME = home
process.env.XDG_DATA_HOME = join(home, "data")
process.chdir(home)

let tester: typeof import("./tester")
before(async () => {
  tester = await import("./tester")
})

describe("classifyError", () => {
  // Real messages from a batch run with no keys configured.
  const cases: Array<[string, string]> = [
    ["No cookie auth credentials found", "unknown"],
    ["x-api-key header is required", "unknown"],
    ["API key not valid. Please pass a valid API key.", "unknown"],
    ["HTTP 401: Unauthorized", "unknown"],
    ["The operation was aborted.", "unknown"],
    ["Unable to connect. Is the computer able to access the url?", "unknown"],
    ["HTTP 429: Too Many Requests", "unknown"],
    ["HTTP 503: Service Unavailable", "unknown"],
    ["HTTP 402: Payment Required", "insufficient_funds"],
    ["usage credits auto reload payment failed, update your payment method", "insufficient_funds"],
    ["HTTP 410: Gone", "error"],
    ["HTTP 404: Not Found", "error"],
  ]
  for (const [message, status] of cases) {
    it(`${message} -> ${status}`, () => {
      assert.equal(tester.classifyError(new Error(message)).status, status)
    })
  }

  it("labels timeouts and auth failures so the UI can tell them apart", () => {
    assert.match(tester.classifyError(new Error("The operation was aborted.")).details, /^Timeout/)
    assert.match(tester.classifyError(new Error("No cookie auth credentials found")).details, /^Authentication error/)
  })
})

describe("testModel without a key", () => {
  it("returns 'unknown' with a hint, without calling the provider", async () => {
    for (const name of ["OPENROUTER_API_KEY"]) delete process.env[name]
    const realFetch = globalThis.fetch
    let called = false
    globalThis.fetch = (async () => {
      called = true
      throw new Error("should not be called")
    }) as typeof fetch
    try {
      const result = await tester.testModel({ providerId: "openrouter", modelId: "openai/gpt-5" })
      assert.equal(called, false)
      assert.equal(result.status, "unknown")
      assert.match(result.errorDetails ?? "", /^No API key: set OPENROUTER_API_KEY/)
    } finally {
      globalThis.fetch = realFetch
    }
  })

  it("attaches recommendations with a docs link to the no-key result", async () => {
    for (const name of ["OPENROUTER_API_KEY"]) delete process.env[name]
    const result = await tester.testModel({ providerId: "openrouter", modelId: "openai/gpt-5" })
    const recs = result.recommendations ?? []
    assert.ok(recs.length > 0, "expected at least one recommendation")
    assert.ok(
      recs.some((r) => r.includes("https://openrouter.ai/settings/keys")),
      "expected the OpenRouter keys link",
    )
    assert.ok(
      recs.some((r) => r.includes("opencode auth login")),
      "expected the opencode auth login hint",
    )
  })
})

describe("unsupported classification", () => {
  const cases: Array<[string, boolean]> = [
    ["Model not found: HTTP 404: Not Found", true],
    ["Model retired: HTTP 410: Gone", true],
    ["Batch-only model, not usable for chat: cannot be used with the chat/completions endpoint", true],
    ["Blocked by your provider privacy settings: guardrail policy", true],
    ["Needs your own provider key (BYOK): BYOK required", true],
    ["Timeout: The operation was aborted.", false],
    ["Authentication error: HTTP 401: Unauthorized", false],
    ["Rate limited: HTTP 429: Too Many Requests", false],
    ["Insufficient funds: HTTP 402: Payment Required", false],
    ["Server error: HTTP 503: Service Unavailable", false],
    ["Network error: fetch failed", false],
  ]
  for (const [details, unsupported] of cases) {
    it(`${details.slice(0, 40)}... -> unsupported=${unsupported}`, () => {
      const result = tester.classifyError(new Error(details))
      assert.equal(result.unsupported ?? false, unsupported)
    })
  }
})

describe("buildRecommendations", () => {
  it("gives key-class results a console link and the env/config hints", () => {
    const recs = tester.buildRecommendations("openrouter", "unknown", "No API key: set OPENROUTER_API_KEY, add provider.openrouter.options.apiKey to opencode.json, or run `opencode auth login`")
    assert.ok(recs.some((r) => r.includes("https://openrouter.ai/settings/keys")))
    assert.ok(recs.some((r) => r.includes("OPENROUTER_API_KEY")))
  })

  it("gives insufficient_funds a billing link", () => {
    const recs = tester.buildRecommendations("anthropic", "insufficient_funds", "Insufficient credits: HTTP 402")
    assert.ok(recs.some((r) => r.includes("https://console.anthropic.com/settings/keys")))
  })

  it("explains OpenCode free-tier limit separately from Console credits", () => {
    const msg =
      "Usage limit reached (OpenCode free tier): Free usage limit reached. subscribe to OpenCode Go"
    const recs = tester.buildRecommendations("opencode", "insufficient_funds", msg)
    assert.ok(recs.some((r) => r.includes("separate allowance")))
    assert.ok(!recs.some((r) => r === "The provider account has no usable credits or quota. Top up or switch to a key with access to this model."))
  })

  it("gives batch-only/BYOK/privacy/not-found results a removal explanation", () => {
    assert.ok(
      tester.buildRecommendations("openrouter", "error", "Batch-only model, not usable for chat: x").some((r) => r.toLowerCase().includes("batch")),
    )
    assert.ok(
      tester.buildRecommendations("openrouter", "error", "Needs your own provider key (BYOK): x").some((r) => r.toLowerCase().includes("byok")),
    )
    assert.ok(
      tester.buildRecommendations("openrouter", "error", "Blocked by your provider privacy settings: x").some((r) => r.toLowerCase().includes("privacy")),
    )
    assert.ok(
      tester.buildRecommendations("openrouter", "error", "Model not found: x").some((r) => r.toLowerCase().includes("removed")),
    )
  })

  it("falls back to a generic troubleshooting link for unknown providers", () => {
    const recs = tester.buildRecommendations("some-new-provider", "unknown", "Timeout: x")
    assert.ok(recs.length > 0)
  })
})

describe("classifyError: period limits and desktop-only models", () => {
  const limits = [
    "You have reached your daily limit for this model",
    "Monthly usage limit exceeded. Resets on the 1st.",
    "Free tier daily quota exhausted",
    "Rate limit: 50 requests per day exceeded for this model",
    "You've hit your monthly allowance",
  ]
  for (const message of limits) {
    it(`period limit: ${message}`, () => {
      const result = tester.classifyError(new Error(message))
      assert.equal(result.status, "insufficient_funds")
      assert.match(result.details, /^Usage limit reached \((daily|weekly|monthly)\): /)
      assert.equal(result.unsupported, undefined, "a reached limit is temporary: never auto-removed")
    })
  }

  it("names the period in the details prefix", () => {
    assert.match(tester.classifyError(new Error("daily limit reached")).details, /^Usage limit reached \(daily\)/)
    assert.match(tester.classifyError(new Error("monthly quota exceeded")).details, /^Usage limit reached \(monthly\)/)
  })

  const desktop = [
    "This credential is only authorized for use with Claude Code and cannot be used for other API requests.",
    "This model is only available in the desktop app",
    "Requires the official desktop client",
    "Model not available via the API",
  ]
  for (const message of desktop) {
    it(`desktop only: ${message}`, () => {
      const result = tester.classifyError(new Error(message))
      assert.equal(result.status, "error")
      assert.match(result.details, /^Desktop app only: /)
      assert.equal(result.unsupported, undefined, "kept visible so the user can choose to remove it")
    })
  }

  it("leaves a bare quota / rate limit / 404 on their existing classes", () => {
    assert.equal(tester.classifyError(new Error("quota exceeded")).status, "insufficient_funds")
    assert.doesNotMatch(tester.classifyError(new Error("quota exceeded")).details, /^Usage limit/)
    assert.match(tester.classifyError(new Error("HTTP 429: Too Many Requests")).details, /^Rate limited/)
    assert.match(tester.classifyError(new Error("model_not_found")).details, /^Model not found/)
  })

  it("treats provider-side high demand as unverified, not a model error", () => {
    const result = tester.classifyError(
      new Error("This model is currently experiencing high demand. Spikes in demand are usually temporary. Please try again later."),
    )
    assert.equal(result.status, "unknown")
    assert.match(result.details, /^Server error/)
    assert.equal(result.unsupported, undefined)
  })

  it("treats a downed upstream endpoint as unverified, not a model error", () => {
    // OpenCode answered "Upstream request failed: Endpoint is unavailable." for
    // a live model. That is a transient server condition: the model stays in the
    // list and is never auto-removed just because one endpoint is down.
    for (const message of [
      "Upstream request failed: Endpoint is unavailable.",
      "Endpoint is unavailable.",
    ]) {
      const result = tester.classifyError(new Error(message))
      assert.equal(result.status, "unknown")
      assert.match(result.details, /^Server error: /)
      assert.equal(result.unsupported, undefined)
    }
    // The version-group "no endpoints" answer is still a model-level error.
    const group = tester.classifyError(new Error("No endpoints available for version group ~latest"))
    assert.equal(group.status, "error")
  })

  it("buildRecommendations explains both new classes", () => {
    const limit = tester.classifyError(new Error("daily limit reached"))
    assert.match(tester.buildRecommendations("openai", limit.status, limit.details).join(" "), /used up/)
    const desktop = tester.classifyError(new Error("only available in the desktop app"))
    assert.match(tester.buildRecommendations("openai", desktop.status, desktop.details).join(" "), /desktop app/)
  })
})
