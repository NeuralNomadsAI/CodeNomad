import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { nonBlankTextSQL, ordinaryTextSQL } from "../outline-layout"
import { FILTER_MAX_SCAN, FILTER_SCAN_BATCH } from "./constants"

function addUsageFromRow(
  acc: { input: number; output: number; reasoning: number; cacheRead: number; cacheWrite: number; cost: number; any: boolean },
  data: Record<string, unknown>,
): boolean {
  if (data.invalid) return false
  const cost = data.cost ?? 0
  if (typeof cost !== "number" || cost < 0 || !Number.isFinite(acc.cost + cost)) return false
  acc.cost += cost
  acc.any ||= data.tokens !== null || data.cost !== null
  const tokens = data.tokens as Record<string, unknown> | null
  if (tokens === null) return true
  const { cache = {} } = tokens
  if (!cache || typeof cache !== "object" || Array.isArray(cache)) return false
  const { read, write } = cache as Record<string, unknown>
  const counts = { input: tokens.input, output: tokens.output, reasoning: tokens.reasoning, cacheRead: read, cacheWrite: write }
  let present = false
  for (const key of Object.keys(counts) as Array<keyof typeof counts>) {
    const value = counts[key]
    if (value === undefined) continue
    if (typeof value !== "number" || value < 0 || !Number.isSafeInteger(value) || !Number.isSafeInteger(acc[key] + value)) return false
    acc[key] += value
    present = true
  }
  return present
}

export function startsUsageTurn(type: unknown): boolean {
  return type === "user" || type === "shell"
}

export type PriorTurnUsageReader = (
  afterSeq: number | undefined,
  beforeSeq: number,
  signal: AbortSignal,
  joinAt?: { id: string; seq: number },
) => Promise<Record<string, unknown> | undefined>

export function createPriorTurnUsageReader(
  db: DatabaseSync,
  table: string,
  where: string,
  params: SQLInputValue[],
): PriorTurnUsageReader {
  // The checked envelope validates both stores without assembling hidden tool outputs.
  // Checked split ordinals are safe integers. Shift them below the inline array's zero index.
  const split = table !== "session_message"
  const parts = `SELECT key AS pos, CASE WHEN type='object' THEN CASE WHEN json_type(value,'$.type')='text'
      THEN json_extract(value,'$.type') END END AS part_type, value FROM json_each(data,'$.content')
    ${split ? `UNION ALL SELECT p.ordinal-9007199254740992,p.type,CASE WHEN p.type IN ('text','file','reasoning') THEN p.data END
      FROM session_part p WHERE p.message_id=candidate.id` : ""}`
  // Only work following the last answer contributes on a boundary row. Empty reasoning
  // contributes on a traversable step but never separates two answers.
  const kind = `WITH kinds AS MATERIALIZED (SELECT pos, CASE
    WHEN part_type IS NULL OR part_type='' THEN 'invalid'
    WHEN part_type='tool' THEN 'work'
    WHEN part_type='reasoning' THEN CASE WHEN ${nonBlankTextSQL("value")} THEN 'work' ELSE 'emptyReasoning' END
    WHEN part_type='text' AND ${ordinaryTextSQL("value")} AND ${nonBlankTextSQL("value", true)} THEN 'answer'
    WHEN part_type='file' AND json_type(value,'$.name')='text' AND length(json_extract(value,'$.name'))>0 THEN 'answer'
    ELSE 'other' END AS kind FROM (${parts}))
    SELECT CASE
      WHEN max(kind='invalid') THEN 'invalid'
      WHEN max(kind='answer') THEN CASE WHEN max(pos) FILTER (WHERE kind='work') > max(pos) FILTER (WHERE kind='answer')
        THEN 'suffix' ELSE 'answer' END
      WHEN max(kind IN ('work','emptyReasoning')) THEN 'work'
      WHEN count(*)>0 THEN 'other' END FROM kinds`
  // Check optional fields before json_extract maps booleans to integers and absent keys to NULL.
  const buildSkipped = (gapClause: string) => db.prepare(`SELECT seq,type, CASE WHEN type='assistant' THEN (
    WITH message(data) AS MATERIALIZED (SELECT candidate.${split ? "codenomad_envelope" : "data"})
    SELECT CASE WHEN NOT json_valid(data) THEN NULL WHEN json_type(data,'$.content')='array' THEN json_object(
      'invalid',json_type(data,'$.tokens')<>'object' OR json_type(data,'$.cost') NOT IN ('integer','real'),
      'tokens',json_extract(data,'$.tokens'), 'cost',json_extract(data,'$.cost'),
      'text',${nonBlankTextSQL("data", true)},
      'kind',(${kind})
    ) END FROM message
  ) END AS usage FROM ${table} candidate WHERE ${where} ${gapClause} ORDER BY seq DESC LIMIT ${FILTER_MAX_SCAN}`)
  const buildOlder = (gapClause: string) => db.prepare(
    `SELECT type FROM session_message WHERE ${where} ${gapClause} ORDER BY seq DESC LIMIT 1`,
  )
  let unboundedSkipped: ReturnType<DatabaseSync["prepare"]> | undefined
  let boundedSkipped: ReturnType<DatabaseSync["prepare"]> | undefined
  let unboundedOlder: ReturnType<DatabaseSync["prepare"]> | undefined
  let boundedOlder: ReturnType<DatabaseSync["prepare"]> | undefined

  return async (afterSeq, beforeSeq, signal, joinAt) => {
    const unbounded = afterSeq === undefined
    const gapClause = unbounded ? "AND seq < ?" : "AND seq > ? AND seq < ?"
    const gapArgs = unbounded ? params : [...params, afterSeq]
    const skipped = unbounded
      ? (unboundedSkipped ??= buildSkipped(gapClause))
      : (boundedSkipped ??= buildSkipped(gapClause))
    const acc = { input: 0, output: 0, reasoning: 0, cacheRead: 0, cacheWrite: 0, cost: 0, any: false }
    const totals = () => ({
      tokens: {
        input: acc.input,
        output: acc.output,
        reasoning: acc.reasoning,
        cache: { read: acc.cacheRead, write: acc.cacheWrite },
      },
      cost: acc.cost,
    })
    let gap: { priorGapAfter: string; priorGapUsage: ReturnType<typeof totals> } | undefined
    let scanned = 0
    let turnStarted = performance.now()
    for (const row of skipped.iterate(...gapArgs, beforeSeq)) {
      signal.throwIfAborted()
      if (++scanned % FILTER_SCAN_BATCH === 0 || performance.now() - turnStarted >= 8) {
        await yieldTurn(undefined, { signal })
        turnStarted = performance.now()
      }
      // The overlap cursor is an actual row on both pages, even if a forced
      // assistant earlier in the turn is now outside the normal filter.
      if (joinAt && row.seq === joinAt.seq) gap = { priorGapAfter: joinAt.id, priorGapUsage: totals() }
      if (startsUsageTurn(row.type)) break
      if (row.type === "assistant") {
        // An unreadable assistant can hide either usage or the turn boundary.
        if (typeof row.usage !== "string") return gap
        const usage = JSON.parse(row.usage)
        if (usage.kind === "invalid") return gap
        if (usage.kind === "answer" || (usage.kind === null && usage.text)) break
        if ((usage.kind === "work" || usage.kind === "suffix") && !addUsageFromRow(acc, usage)) return gap
        if (usage.kind === "suffix") break
      }
      if (scanned === FILTER_MAX_SCAN) {
        const olderStmt = unbounded
          ? (unboundedOlder ??= buildOlder(gapClause))
          : (boundedOlder ??= buildOlder(gapClause))
        const older = olderStmt.get(...gapArgs, row.seq)
        if (older && !startsUsageTurn(older.type)) return gap
      }
    }
    if (joinAt && joinAt.seq === afterSeq) return { priorGapAfter: joinAt.id, priorGapUsage: totals() }
    if (!acc.any) return gap
    return { priorTurnUsage: totals(), ...(afterSeq === undefined ? { priorTurnComplete: true, ...gap } : {}) }
  }
}

export async function computePriorTurnUsage(
  db: DatabaseSync,
  table: string,
  where: string,
  params: SQLInputValue[],
  afterSeq: number | undefined,
  beforeSeq: number,
  signal: AbortSignal,
  joinAt?: { id: string; seq: number },
): Promise<Record<string, unknown> | undefined> {
  return createPriorTurnUsageReader(db, table, where, params)(afterSeq, beforeSeq, signal, joinAt)
}
