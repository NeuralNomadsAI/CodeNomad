/**
 * Zero-price / free-allowance tagging for Model Sync (cloud only).
 */

import assert from "node:assert/strict"
import { describe, it } from "node:test"

import { annotateFreeTier, isFreeTierModel, isLocalNoBillProvider } from "./free-tier"

describe("isLocalNoBillProvider", () => {
  it("matches local runtimes and ollama-* clones but not ollama-cloud", () => {
    assert.equal(isLocalNoBillProvider("ollama"), true)
    assert.equal(isLocalNoBillProvider("OLLAMA"), true)
    assert.equal(isLocalNoBillProvider("ornith"), true)
    assert.equal(isLocalNoBillProvider("mlx-deepseek"), true)
    assert.equal(isLocalNoBillProvider("lmstudio"), true)
    assert.equal(isLocalNoBillProvider("ollama-local"), true)
    assert.equal(isLocalNoBillProvider("ollama-cloud"), false)
    assert.equal(isLocalNoBillProvider("opencode"), false)
  })
})

describe("isFreeTierModel", () => {
  it("tags OpenCode *-free and big-pickle", () => {
    assert.equal(isFreeTierModel({ providerId: "opencode", id: "deepseek-v4.1-flash-free" }), true)
    assert.equal(isFreeTierModel({ providerId: "opencode", id: "big-pickle" }), true)
    assert.equal(isFreeTierModel({ providerId: "opencode", id: "opencode/big-pickle" }), true)
  })

  it("tags explicit zero input+output cost on cloud providers", () => {
    assert.equal(
      isFreeTierModel({ providerId: "opencode", id: "zero-cost-model", cost: { input: 0, output: 0 } }),
      true,
    )
    assert.equal(
      isFreeTierModel({ providerId: "opencode", id: "paid-model", cost: { input: 1, output: 0 } }),
      false,
    )
  })

  it("does not tag local 0/0 providers as freeTier", () => {
    assert.equal(
      isFreeTierModel({ providerId: "ollama", id: "qwen3.6:latest", cost: { input: 0, output: 0 } }),
      false,
    )
    assert.equal(
      isFreeTierModel({ providerId: "ornith", id: "ornith-31b-dense:latest", cost: { input: 0, output: 0 } }),
      false,
    )
  })

  it("requires both cost legs finite for cost-only detection", () => {
    assert.equal(isFreeTierModel({ providerId: "opencode", id: "partial", cost: { input: 0 } }), false)
    assert.equal(isFreeTierModel({ providerId: "opencode", id: "nocost" }), false)
  })
})

describe("annotateFreeTier", () => {
  it("stamps freeTier on every model", () => {
    const out = annotateFreeTier([
      { providerId: "opencode", id: "big-pickle" },
      { providerId: "ollama", id: "qwen3.6:latest", cost: { input: 0, output: 0 } },
      { providerId: "opencode", id: "claude-sonnet-4", cost: { input: 3, output: 15 } },
    ])
    assert.deepEqual(
      out.map((m) => ({ id: m.id, freeTier: m.freeTier })),
      [
        { id: "big-pickle", freeTier: true },
        { id: "qwen3.6:latest", freeTier: false },
        { id: "claude-sonnet-4", freeTier: false },
      ],
    )
  })
})
