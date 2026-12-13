/**
 * Client free-tier helpers (mirror server rules + untested facet).
 */

import assert from "node:assert/strict"
import { describe, it } from "node:test"

import { isFreeTierModel, isUntestedFreeTier } from "./free-tier"

describe("isFreeTierModel (UI)", () => {
  it("honors an explicit freeTier flag from sync", () => {
    assert.equal(
      isFreeTierModel({ providerId: "ollama", id: "anything", freeTier: true }),
      true,
    )
    assert.equal(
      isFreeTierModel({ providerId: "opencode", id: "big-pickle", freeTier: false }),
      false,
    )
  })

  it("falls back to id/cost rules when the flag is omitted", () => {
    assert.equal(isFreeTierModel({ providerId: "opencode", id: "nemotron-3-ultra-free" }), true)
    assert.equal(
      isFreeTierModel({ providerId: "ollama", id: "qwen3.6:latest", cost: { input: 0, output: 0 } }),
      false,
    )
  })
})

describe("isUntestedFreeTier", () => {
  it("is true only for never-tested free-tier catalog rows", () => {
    assert.equal(isUntestedFreeTier({ freeTier: true, status: "unknown" }), true)
    assert.equal(isUntestedFreeTier({ freeTier: true, status: "unknown", errorDetails: "  " }), true)
    assert.equal(
      isUntestedFreeTier({
        freeTier: true,
        status: "unknown",
        errorDetails: "Usage limit reached (OpenCode free tier): x",
      }),
      false,
    )
    assert.equal(isUntestedFreeTier({ freeTier: true, status: "insufficient_funds" }), false)
    assert.equal(isUntestedFreeTier({ freeTier: false, status: "unknown" }), false)
  })
})
