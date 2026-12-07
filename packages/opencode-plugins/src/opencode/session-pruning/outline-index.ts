import { createHash } from "node:crypto"
import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import type { HistoryScope } from "./history-store"
import type { OutlineCheckpoint, OutlineEntry, OutlineResult } from "./navigation-contract"
import { displayLayout } from "./outline-layout"
import { BEFORE_REVERT, ownedSession } from "./navigation-scope"
import { messageStorage } from "./message-storage"

function boundedToolName(value: unknown): string {
  if (typeof value !== "string") return ""
  const truncated = value.slice(0, 256)
  return /[\uD800-\uDBFF]$/.test(truncated) ? truncated.slice(0, -1) : truncated
}

const VISIBLE_TEXT = "length(trim(coalesce(json_extract(value,'$.text'),''),char(32,9,10,13)))>0"
// A page stops adding checkpoint ranges once its layouts reach this size (as
// many characters as 16,384 64-kind layouts), so long steps add pages instead.
const LAYOUT_PAGE_CHARACTERS = 16384 * 64

type OutlineProjection = {
  tools: number
  reasoning: number
  text: number
  toolName: string | null
  layout?: string | null
  displayParts?: number
}

function projectOutlineSQL(table: string, where: string, layouts: boolean): string {
  const visible = `json_extract(value,'$.type')='text' AND coalesce(json_extract(value,'$.synthetic'),0)=0
    AND coalesce(json_extract(value,'$.ignored'),0)=0 AND ${VISIBLE_TEXT}`
  // Materialize only an assistant's row, once. Flattening the storage relation
  // into each field would validate and reassemble its full split content again.
  return `SELECT id,type,seq,CASE WHEN candidate.type='assistant' THEN (
    WITH message(data) AS MATERIALIZED (SELECT candidate.data)
    SELECT CASE WHEN data IS NOT NULL THEN (
      SELECT json_object(
        'tools', count(*) FILTER (WHERE json_extract(value,'$.type')='tool'),
        'toolName', CASE WHEN count(*) FILTER (WHERE json_extract(value,'$.type')='tool')>0 THEN (SELECT substr(CASE
          WHEN json_type(value,'$.name')='text' THEN json_extract(value,'$.name')
          WHEN json_type(value,'$.tool')='text' THEN json_extract(value,'$.tool') END,1,256)
          FROM json_each(data,'$.content') WHERE json_extract(value,'$.type')='tool'
          AND (json_type(value,'$.name')='text' OR json_type(value,'$.tool')='text') LIMIT 1) END,
        'reasoning', count(*) FILTER (WHERE json_extract(value,'$.type')='reasoning'),
        'text', count(*) FILTER (WHERE ${visible})${layouts ? `,
        'layout', group_concat(key || CASE
          WHEN json_extract(value,'$.type')='tool' THEN 'X'
          WHEN json_extract(value,'$.type')='reasoning' AND ${VISIBLE_TEXT} THEN 'R'
          WHEN ${visible} THEN 'T' END),
        'displayParts', coalesce(json_array_length(data,'$.content'),0)
          + (coalesce(json_type(data,'$.error'),'null')<>'null'
            AND count(*) FILTER (WHERE json_extract(value,'$.type')='text')=0)` : ""}
      ) FROM json_each(data,'$.content')
    ) END FROM message
  ) WHEN candidate.data IS NOT NULL THEN '' END AS projection
    FROM ${table} candidate WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`
}

// Checkpoint boundaries survive deletion: removing an early row must not shift
// every later chunk. Only changed chunks need technical-part JSON projection.
// Layouts are opt-in (the versioned `outlineLayout` method): `outline` keeps
// the entry shape older backends validate strictly.
export async function readSessionOutline(db: DatabaseSync, scope: HistoryScope,
  cursor: { after: number; through: number } | undefined, signal: AbortSignal, startAfter = -1,
  known: OutlineCheckpoint[] = [], layouts = false): Promise<OutlineResult> {
  signal.throwIfAborted()
  if (known.some((item, index) => item.through <= item.after || (index && item.after !== known[index - 1].through))) {
    return { status: "blocked", reason: "conflict" }
  }
  db.exec("BEGIN")
  try {
    const boundary = ownedSession(db, scope)
    const where = "session_id=?" + (boundary ? BEFORE_REVERT : "")
    const params: SQLInputValue[] = [scope.sessionID!, ...(boundary ? [boundary] : [])]
    const maximum = Number(db.prepare(`SELECT coalesce(max(seq),0) AS value FROM session_message WHERE ${where}`).get(...params)?.value)
    const through = cursor?.through ?? Math.max(maximum, known.at(-1)?.through ?? 0)
    const total = Number(db.prepare(`SELECT count(*) AS value FROM session_message WHERE ${where} AND seq<=?`).get(...params, through)?.value)
    let after = cursor?.after ?? startAfter
    const storage = messageStorage(db)
    const headers = db.prepare(`SELECT id,type,seq,time_updated,${storage.bytes()} AS bytes
      FROM ${storage.table} WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`)
    const project = db.prepare(projectOutlineSQL(storage.table, where, layouts))
    const entries: OutlineEntry[] = [], checkpoints: Array<OutlineCheckpoint & { changed: boolean }> = []
    let examined = 0, layoutCharacters = 0
    // Row counts do not bound time: one assistant can contain megabytes of tool
    // output. Cooperate during both checkpoint reads and JSON projection. A
    // single SQLite step is still synchronous, so this is not a hard deadline.
    let turnStarted = performance.now()
    do {
      signal.throwIfAborted()
      const previous = known.find(item => item.after === after)
      // Grow the last range to 512 rows before creating another checkpoint.
      // Otherwise one append per refresh eventually exhausts the manifest budget.
      const end = Math.min(previous && previous !== known.at(-1) ? previous.through : through, through)
      const rows = []
      for (const row of headers.iterate(...params, after, end)) {
        signal.throwIfAborted()
        if (row.bytes === null || Number(row.bytes) > 16 * 1024 * 1024) return { status: "blocked", reason: "unsupported_storage" }
        rows.push(row)
        if (rows.length % 128 === 0 || performance.now() - turnStarted >= 8) {
          await yieldTurn(undefined, { signal })
          turnStarted = performance.now()
        }
      }
      // If a cached range gained >512 rows, split and rebuild it instead of
      // declaring the unseen suffix unchanged.
      const last = rows.at(-1)
      const chunkEnd = rows.length === 512 ? Number(last!.seq) : end
      const digest = createHash("sha256").update(JSON.stringify(rows)).digest("hex")
      const changed = previous?.through !== chunkEnd || previous.digest !== digest
        // The live tail is cheap and may change twice within a millisecond.
        || chunkEnd >= maximum
      if (changed) {
        for (const row of project.iterate(...params, after, chunkEnd)) {
          signal.throwIfAborted()
          if (typeof row.projection !== "string") return { status: "blocked", reason: "unsupported_storage" }
          const projection = row.type === "assistant" ? JSON.parse(row.projection) as OutlineProjection : undefined
          const tools = projection?.tools ?? 0
          const layout = layouts && projection ? displayLayout(projection.layout, projection.displayParts!) : {}
          layoutCharacters += layout.layout?.length ?? 0
          entries.push({ id: String(row.id), seq: Number(row.seq), type: row.type as OutlineEntry["type"],
            tools, reasoning: projection?.reasoning ?? 0, text: projection?.text ?? 0,
            ...(tools ? { toolName: boundedToolName(projection?.toolName) } : {}), ...layout })
          if (entries.length % 128 === 0 || performance.now() - turnStarted >= 8) {
            await yieldTurn(undefined, { signal })
            turnStarted = performance.now()
          }
        }
      }
      checkpoints.push({ after, through: chunkEnd, digest, changed })
      after = chunkEnd
      examined += rows.length
      await yieldTurn(undefined, { signal })
      turnStarted = performance.now()
    // Old ranges shrink after deletions. Reserve a whole block before reading
    // another; the page budget is not necessarily a multiple of 512 anymore.
    } while (after < through && examined <= 16384 - 512 && checkpoints.length < 512 && layoutCharacters < LAYOUT_PAGE_CHARACTERS)
    return { status: "outline", entries, checkpoints, total, cursor: after < through ? { after, through } : null }
  } finally { db.exec("ROLLBACK") }
}
