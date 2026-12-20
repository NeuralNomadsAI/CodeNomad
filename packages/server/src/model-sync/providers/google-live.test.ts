import { describe, it } from "node:test"
import assert from "node:assert/strict"
import { parseGoogleLiveModels } from "./google-live"

const entry = (name: string, methods: string[] = ["generateContent"], extra: Record<string, unknown> = {}) => ({
  name: `models/${name}`,
  displayName: name,
  supportedGenerationMethods: methods,
  inputTokenLimit: 1_000_000,
  outputTokenLimit: 8192,
  ...extra,
})

describe("parseGoogleLiveModels", () => {
  const models = parseGoogleLiveModels({
    models: [
      entry("gemini-3.6-flash"),
      entry("gemini-4-argon"),
      entry("gemini-3.1-flash-tts-preview"),
      entry("gemini-3.1-flash-image"),
      entry("gemini-nano-banana-3"),
      entry("gemini-3.5-transcribe"),
      entry("gemini-flash-latest"),
      entry("gemini-embedding-001", ["embedContent"]),
      entry("gemini-3.7-flash", ["countTokens"]),
      entry("gemma-3-27b-it"),
      entry("gemini-4-argon"),
    ],
  })
  const ids = models.map((m) => m.id)

  it("keeps only Gemini chat models that accept generateContent", () => {
    assert.deepEqual(ids, ["gemini-3.6-flash", "gemini-4-argon"])
  })

  it("keeps catalog prices and names, but takes limits from the API", () => {
    const flash = models.find((m) => m.id === "gemini-3.6-flash")!
    assert.equal(flash.name, "Gemini 3.6 Flash (video)")
    assert.ok(flash.inputCostPerToken > 0)
    assert.equal(flash.contextLength, 1_000_000)
    assert.equal(flash.maxOutputTokens, 8192)
  })

  it("derives capabilities and zero price for models the catalog does not know", () => {
    const argon = models.find((m) => m.id === "gemini-4-argon")!
    assert.equal(argon.inputCostPerToken, 0)
    assert.equal(argon.capabilities.tools, true)
    assert.equal(argon.capabilities.reasoning, true)
  })

  it("returns nothing for a malformed body", () => {
    assert.deepEqual(parseGoogleLiveModels(null), [])
    assert.deepEqual(parseGoogleLiveModels({ models: "x" }), [])
  })
})
