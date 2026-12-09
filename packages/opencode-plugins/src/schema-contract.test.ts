import assert from "node:assert/strict"
import { test } from "node:test"
import { Effect, Schema } from "effect"
import { contractSchema, isIsoDateTimeWithOffset, passthroughStruct, safeInt } from "./schema-contract"
import { MemoryContextSchema, MemoryOperationSchema } from "./memory/api"
import { pluginVersionsSchema } from "./opencode/plugin-package-versions-contract"
import { historyRankedPageSchema } from "./opencode/session-pruning/history-ranked-contract"
import { outlineLayoutEntrySchema } from "./opencode/session-pruning/navigation-contract"
import { pruneRequestSchema } from "./opencode/session-pruning/contract"

test("contractSchema rejects excess properties while passthroughStruct preserves nested extra keys", () => {
  const schema = contractSchema(Schema.Struct({
    id: Schema.String,
    meta: passthroughStruct({ created: Schema.Finite }),
    tags: Schema.Array(Schema.String).pipe(Schema.withDecodingDefault(Effect.sync(() => [] as string[]))),
  }))
  const first = schema.parse({ id: "a", meta: { created: 1, extra: "keep" } })
  const second = schema.parse({ id: "b", meta: { created: 2 } })
  assert.equal(first.meta.extra, "keep")
  first.tags.push("x")
  assert.deepEqual(second.tags, [])
  assert.equal(schema.safeParse({ id: "a", meta: { created: 1 }, extraOuter: true }).success, false)
  assert.equal("issues" in schema["~standard"].validate({ id: "a", meta: { created: 1 }, extraOuter: true }), true)
  const syncValid = schema["~standard"].validate({ id: "a", meta: { created: 1 }, tags: undefined })
  assert.equal(syncValid instanceof Promise, false)
  assert.equal("value" in syncValid && Array.isArray((syncValid.value as { tags: string[] }).tags), true)
  assert.equal(schema.safeParse({ id: "a", meta: { created: Number.NaN } }).success, false)
})

test("safeInt and isIsoDateTimeWithOffset enforce strict numeric and RFC 3339 calendar bounds", () => {
  const intSchema = contractSchema(safeInt)
  assert.equal(intSchema.safeParse(0).success, true)
  assert.equal(intSchema.safeParse(Number.MAX_SAFE_INTEGER).success, true)
  for (const bad of [1.5, Number.NaN, Number.POSITIVE_INFINITY, Number.MAX_SAFE_INTEGER + 1]) {
    assert.equal(intSchema.safeParse(bad).success, false)
  }
  for (const valid of ["0001-01-01T00:00:00Z", "0000-02-29T00:00:00Z", "2026-01-02T03:04:05Z", "2024-02-29T23:59:59.123+02:00", "2026-12-31T00:00:00-05:30"]) {
    assert.equal(isIsoDateTimeWithOffset(valid), true, valid)
  }
  for (const invalid of ["0001-02-29T00:00:00Z", "2026-02-29T00:00:00Z", "2026-01-02T03:04:05", "2026-01-02T24:00:00Z", "2026-01-02T03:04:05+25:00", "2026-01-02T03:04:05z"]) {
    assert.equal(isIsoDateTimeWithOffset(invalid), false, invalid)
  }
})

test("migrated contract schemas enforce strictness, uniqueness, defaults, and refinements", () => {
  assert.equal(MemoryOperationSchema.safeParse({ action: "list", scope: "global" }).success, true)
  assert.equal(MemoryOperationSchema.safeParse({ action: "list", scope: "global", extra: 1 }).success, false)
  assert.equal(MemoryContextSchema.safeParse({ workspaceId: "ws-1" }).success, true)
  assert.equal(MemoryContextSchema.safeParse({ workspaceId: "ws-1", extra: 1 }).success, false)
  assert.equal(pluginVersionsSchema.safeParse([{ target: "github:a/b", revision: "a".repeat(40), version: "1.0.0" }]).success, true)
  assert.equal(pluginVersionsSchema.safeParse([{ target: "github:a/b", revision: "a".repeat(40), version: " 1.0.0" }]).success, false)
  assert.equal(pruneRequestSchema.safeParse({ sessionID: "s", messageID: "m", revision: "a".repeat(64), indexes: [1, 1] }).success, false)
  assert.equal(outlineLayoutEntrySchema.safeParse({ id: "m", seq: 0, type: "assistant", tools: 0, reasoning: 0, layout: "T-T" }).success, false)
  assert.equal(outlineLayoutEntrySchema.safeParse({
    id: "m", seq: 0, type: "assistant", tools: 0, reasoning: 0, layout: "T-T",
    omitted: { reasoning: 0, text: 1, continues: false },
  }).success, true)
  const ranked = historyRankedPageSchema.parse({
    version: 1, status: "ranked", scanned: 1, candidates: 0, judged: 0, skipped: 0,
    matchedSessions: 0, capped: false, caps: [], hits: [], sessions: [],
  })
  assert.deepEqual(ranked.exclusions, [])
  assert.equal(ranked.cursor, null)
  assert.equal(ranked.prefilterBypassed, 0)
})
