/**
 * Status / error-type facets and row selection for the Model Sync table.
 */

import assert from "node:assert/strict"
import { describe, it } from "node:test"

import { ERROR_TYPES, errorTypeCounts, errorTypeOf, statusCounts, statusFacetOf } from "./error-type"
import { providerGroups, rowKey, type SyncedModelRow } from "./filter-models"
import { EMPTY_SELECTION, pruneSelection, selectedRows, selectionState, toggleKey, toggleRows } from "./selection"

const CAPS = { tools: false, image: false, video: false, reasoning: false, audio: false, cloud: false }

function row(
  modelId: string,
  status: string,
  errorDetails?: string,
  providerId = "p1",
  freeTier?: boolean,
): SyncedModelRow {
  return {
    providerId,
    providerName: providerId.toUpperCase(),
    modelId,
    modelName: modelId,
    contextWindow: "8K",
    capabilities: CAPS,
    status,
    type: "config",
    lastTested: status === "unknown" && !errorDetails ? null : 1,
    errorDetails,
    freeTier,
  }
}

const ROWS: SyncedModelRow[] = [
  row("ok", "available"),
  row("nokey", "unknown", "No API key: set X_API_KEY"),
  row("auth", "unknown", "Authentication error: HTTP 401"),
  row("slow", "unknown", "Timeout: The operation was aborted."),
  row("limited", "unknown", "Rate limited: HTTP 429"),
  row("5xx", "unknown", "Server error: HTTP 503"),
  row("net", "unknown", "Network error: fetch failed"),
  row("broke", "unknown", "Weird thing happened"),
  row("billing", "insufficient_funds", "Payment required"),
  row("gone", "error", "Model not found: nope"),
  row("batch", "error", "Batch-only model, not usable for chat: x"),
  row("priv", "error", "Blocked by your provider privacy settings: x"),
  row("byok", "error", "Needs your own provider key (BYOK): x"),
  row("retired", "error", "Model retired: 410"),
  row("plain-error", "error"),
  row("daily", "insufficient_funds", "Usage limit reached (daily): You have reached your daily limit"),
  row("monthly", "insufficient_funds", "Usage limit reached (monthly): Monthly usage limit exceeded"),
  row("desk", "error", "Desktop app only: only authorized for use with Claude Code"),
  row("fresh", "unknown"),
  row("busy", "testing"),
  row("free-hit", "insufficient_funds", "Usage limit reached (OpenCode free tier): Free usage limit", "opencode", true),
  row("free-idle", "unknown", undefined, "opencode", true),
]

const ids = (groups: ReturnType<typeof providerGroups>) => groups.flatMap((g) => g.models.map((m) => m.modelId))

describe("errorTypeOf", () => {
  it("maps each server errorDetails prefix to its type", () => {
    const byId = new Map(ROWS.map((r) => [r.modelId, errorTypeOf(r)]))
    assert.equal(byId.get("nokey"), "no_key")
    assert.equal(byId.get("auth"), "auth")
    assert.equal(byId.get("slow"), "timeout")
    assert.equal(byId.get("limited"), "rate_limited")
    assert.equal(byId.get("5xx"), "server")
    assert.equal(byId.get("net"), "network")
    assert.equal(byId.get("broke"), "other")
    assert.equal(byId.get("billing"), "billing")
    assert.equal(byId.get("gone"), "not_found")
    assert.equal(byId.get("retired"), "not_found")
    assert.equal(byId.get("batch"), "batch_only")
    assert.equal(byId.get("priv"), "privacy")
    assert.equal(byId.get("byok"), "byok")
    assert.equal(byId.get("plain-error"), "other")
  })

  it("identifies reached daily/monthly limits (not billing) and desktop-only models", () => {
    const byId = new Map(ROWS.map((r) => [r.modelId, errorTypeOf(r)]))
    assert.equal(byId.get("daily"), "usage_limit")
    assert.equal(byId.get("monthly"), "usage_limit")
    assert.equal(byId.get("desk"), "desktop_only")
    assert.equal(byId.get("billing"), "billing", "plain insufficient_funds stays billing")
  })

  it("maps OpenCode free-tier limit and untested freeTier catalog rows to free_tier", () => {
    const byId = new Map(ROWS.map((r) => [r.modelId, errorTypeOf(r)]))
    assert.equal(byId.get("free-hit"), "free_tier")
    assert.equal(byId.get("free-idle"), "free_tier")
    assert.equal(statusFacetOf(ROWS.find((r) => r.modelId === "free-hit")!), "free_tier")
    assert.equal(statusFacetOf(ROWS.find((r) => r.modelId === "free-idle")!), "free_tier")
    assert.equal(
      errorTypeOf(row("paid-limit", "insufficient_funds", "Usage limit reached (daily): x")),
      "usage_limit",
      "generic Usage limit reached stays usage_limit",
    )
  })

  it("the error-type facet isolates limit-reached, free-tier, and desktop-only rows", () => {
    assert.deepEqual(ids(providerGroups(ROWS, { errorTypes: ["usage_limit"] })).sort(), ["daily", "monthly"])
    assert.deepEqual(ids(providerGroups(ROWS, { errorTypes: ["free_tier"] })).sort(), ["free-hit", "free-idle"])
    assert.deepEqual(ids(providerGroups(ROWS, { errorTypes: ["desktop_only"] })), ["desk"])
    assert.deepEqual(ids(providerGroups(ROWS, { errorTypes: ["usage_limit", "desktop_only"] })).sort(), ["daily", "desk", "monthly"])
  })

  it("is null for healthy, in-flight and never-tested rows", () => {
    assert.equal(errorTypeOf(row("ok", "available")), null)
    assert.equal(errorTypeOf(row("busy", "testing")), null)
    assert.equal(errorTypeOf(row("fresh", "unknown")), null)
  })

  it("never returns a type outside ERROR_TYPES", () => {
    for (const r of ROWS) {
      const type = errorTypeOf(r)
      assert.ok(type === null || (ERROR_TYPES as readonly string[]).includes(type))
    }
  })
})

describe("facet counts", () => {
  it("counts statuses in canonical order and omits absent ones", () => {
    const counts = statusCounts([row("a", "error"), row("b", "available"), row("c", "error")])
    assert.deepEqual(counts, [
      { value: "available", count: 1 },
      { value: "error", count: 2 },
    ])
  })

  it("counts free_tier status facet ahead of insufficient_funds", () => {
    const counts = statusCounts([
      row("paid", "insufficient_funds", "Payment required"),
      row("idle", "unknown", undefined, "opencode", true),
      row("hit", "insufficient_funds", "Usage limit reached (OpenCode free tier): x", "opencode", true),
      row("ok", "available"),
    ])
    assert.deepEqual(counts, [
      { value: "available", count: 1 },
      { value: "free_tier", count: 2 },
      { value: "insufficient_funds", count: 1 },
    ])
  })

  it("counts error types in canonical order and skips rows without one", () => {
    const counts = errorTypeCounts([
      row("a", "available"),
      row("b", "unknown", "Timeout: x"),
      row("c", "unknown", "No API key"),
      row("d", "unknown", undefined, "opencode", true),
      row("e", "insufficient_funds", "Usage limit reached (OpenCode free tier): x"),
    ])
    assert.deepEqual(counts, [
      { value: "no_key", count: 1 },
      { value: "free_tier", count: 2 },
      { value: "timeout", count: 1 },
    ])
  })
})

describe("providerGroups status + error-type facets", () => {
  it("no facets selected → no restriction", () => {
    assert.equal(ids(providerGroups(ROWS, { statuses: [], errorTypes: [] })).length, ROWS.length)
  })

  it("status facet is OR within the facet", () => {
    const result = ids(providerGroups(ROWS, { statuses: ["available", "testing"] }))
    assert.deepEqual(result.sort(), ["busy", "ok"])
  })

  it("status facet free_tier matches exhausted and untested free-tier rows", () => {
    assert.deepEqual(ids(providerGroups(ROWS, { statuses: ["free_tier"] })).sort(), ["free-hit", "free-idle"])
  })

  it("error-type facet is OR within the facet and excludes rows without an error", () => {
    const result = ids(providerGroups(ROWS, { errorTypes: ["timeout", "rate_limited"] }))
    assert.deepEqual(result.sort(), ["limited", "slow"])
  })

  it("status AND error-type narrow each other", () => {
    const result = ids(providerGroups(ROWS, { statuses: ["error"], errorTypes: ["not_found", "privacy", "timeout"] }))
    assert.deepEqual(result.sort(), ["gone", "priv", "retired"])
  })

  it("composes with free-text search", () => {
    const result = ids(providerGroups(ROWS, { search: "retired", statuses: ["error"] }))
    assert.deepEqual(result, ["retired"])
  })
})

describe("selection helpers", () => {
  const a = row("a", "available")
  const b = row("b", "available")
  const c = row("c", "error", undefined, "p2")
  const keyA = rowKey(a.providerId, a.modelId)

  it("toggleKey adds then removes without mutating the input", () => {
    const one = toggleKey(EMPTY_SELECTION, keyA)
    assert.ok(one.has(keyA))
    assert.equal(EMPTY_SELECTION.size, 0)
    assert.equal(toggleKey(one, keyA).size, 0)
  })

  it("selectionState reports none / some / all", () => {
    assert.equal(selectionState(EMPTY_SELECTION, [a, b]), "none")
    assert.equal(selectionState(toggleKey(EMPTY_SELECTION, keyA), [a, b]), "some")
    assert.equal(selectionState(toggleRows(EMPTY_SELECTION, [a, b]), [a, b]), "all")
    assert.equal(selectionState(toggleRows(EMPTY_SELECTION, [a, b]), []), "none")
  })

  it("toggleRows selects all, then deselects all when already all selected", () => {
    const all = toggleRows(EMPTY_SELECTION, [a, b])
    assert.equal(all.size, 2)
    assert.equal(toggleRows(all, [a, b]).size, 0)
    // partial → fills in the rest
    assert.equal(toggleRows(toggleKey(EMPTY_SELECTION, keyA), [a, b]).size, 2)
  })

  it("toggleRows only touches the given (visible) rows", () => {
    const withC = toggleKey(EMPTY_SELECTION, rowKey(c.providerId, c.modelId))
    const next = toggleRows(withC, [a, b])
    assert.equal(next.size, 3)
    assert.equal(toggleRows(next, [a, b]).size, 1)
  })

  it("pruneSelection drops keys with no row and keeps identity when nothing changes", () => {
    const sel = toggleRows(EMPTY_SELECTION, [a, b, c])
    assert.equal(pruneSelection(sel, [a, b, c]), sel)
    const pruned = pruneSelection(sel, [a, c])
    assert.equal(pruned.size, 2)
    assert.ok(!pruned.has(rowKey(b.providerId, b.modelId)))
  })

  it("selectedRows returns the selected rows in table order", () => {
    const sel = toggleRows(EMPTY_SELECTION, [c, a])
    assert.deepEqual(selectedRows(sel, [a, b, c]).map((r) => r.modelId), ["a", "c"])
  })
})
