import { createHash } from "node:crypto"
import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import type { HistoryScope } from "./history-store"
import { MESSAGE_DISPLAY_HEAD, MESSAGE_DISPLAY_TAIL, type OutlineCheckpoint, type OutlineEntry, type OutlineResult } from "./navigation-contract"
import { activeAssistantSQL, boundedToolName, displayLayout, nonBlankTextSQL, ordinaryTextSQL } from "./outline-layout"
import { BEFORE_REVERT, ownedSession } from "./navigation-scope"
import { messageStorage } from "./message-storage"
import { USER_WINDOW_INPUT } from "./user-files"

type LayoutMode = boolean | "tools"
const MESSAGE_LIMIT = 16 * 1024 * 1024
const MAX_PARTS = 100_001
const TURN_BUDGET_MS = 4
const toolNameSQL = (column: string) => `substr(CASE
  WHEN json_type(${column},'$.name')='text' THEN json_extract(${column},'$.name')
  WHEN json_type(${column},'$.tool')='text' THEN json_extract(${column},'$.tool') END,1,256)`
// A page stops adding checkpoint ranges once its layouts reach this size (as
// many characters as 16,384 64-kind layouts), so long steps add pages instead.
const LAYOUT_PAGE_CHARACTERS = 16384 * 64
// Reserve the envelope, cursor and 512 checkpoints. A full entry including
// omitted runs, an empty array and its comma costs at most 15 nodes plus its names.
const ENTRY_BYTES = 24 * 1024 * 1024 - 128 * 1024
const ENTRY_NODES = 400_000 - 4096

function checkpointDigest(rows: unknown[], mode: LayoutMode) {
  return createHash("sha256").update(`displayPartsV4:${mode}:`)
    .update(JSON.stringify(rows)).digest("hex")
}

type OutlineProjection = {
  tools: number
  reasoning: number
  text: number
  toolName: string | null
  toolNames?: Record<number, string | null>
  layout?: string | null
}

function headersSQL(storage: ReturnType<typeof messageStorage>, where: string): string {
  if (!storage.split) {
    return `SELECT id,type,seq,time_updated,octet_length(data) AS bytes
      FROM session_message WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`
  }
  // Aggregate split-part metadata in one bounded index scan per row instead of
  // repeating correlated subqueries through storage.table.
  return `SELECT raw.id,raw.type,raw.seq,raw.time_updated,octet_length(raw.data) AS bytes,
    (SELECT CASE WHEN count(*)>0 THEN
      CASE WHEN count(*)>${MAX_PARTS} OR raw.type<>'assistant' THEN '!'
      ELSE json_array(coalesce(sum(b),0)+count(*),max(raw.time_updated,coalesce(max(u),raw.time_updated))) END
    END FROM (SELECT octet_length(data) AS b,time_updated AS u
      FROM session_part p WHERE p.message_id=raw.id ORDER BY ordinal LIMIT ${MAX_PARTS + 1})) AS split
    FROM session_message raw WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`
}

function projectionSelect(layouts: LayoutMode): string {
  return `SELECT json_object(
    'tools', count(*) FILTER (WHERE kind='X'),
    'toolName', max(firstName),
    ${layouts === "tools" ? `'toolNames', json_group_object(idx,name)
      FILTER (WHERE kind='X' AND (idx<${MESSAGE_DISPLAY_HEAD} OR idx>=partCount-${MESSAGE_DISPLAY_TAIL})),` : ""}
    'reasoning', count(*) FILTER (WHERE kind IN ('R','r')),
    'text', count(*) FILTER (WHERE kind='T')${layouts ? `,
    'layout', group_concat(kind,'' ORDER BY source,position)` : ""}
  ) FROM (
    SELECT *,first_value(name) OVER (ORDER BY name IS NULL,source,position) AS firstName
      ${layouts === "tools" ? `,row_number() OVER (ORDER BY source,position)-1 AS idx,count(*) OVER () AS partCount` : ""}
    FROM parts WHERE kind IS NOT NULL
  )`
}

function inlinePartsSQL(dataRef: string): string {
  const visible = nonBlankTextSQL("value")
  return `SELECT 1 AS source,key AS position,CASE json_extract(value,'$.type')
      WHEN 'tool' THEN 'X'
      WHEN 'reasoning' THEN CASE WHEN ${visible} THEN 'R' ELSE 'r' END
      WHEN 'text' THEN CASE WHEN (active OR ${ordinaryTextSQL("value")})
        AND json_type(value,'$.text')='text'
        THEN CASE WHEN ${visible} THEN 'T' ELSE 't' END END
    END AS kind,CASE WHEN json_extract(value,'$.type')='tool' THEN ${toolNameSQL("value")} END AS name
    FROM (SELECT ${activeAssistantSQL(dataRef)} AS active LIMIT 1)
    CROSS JOIN json_each(${dataRef},'$.content')`
}

function projectOutlineSQL(storage: ReturnType<typeof messageStorage>, where: string, layouts: LayoutMode): string {
  if (!storage.split) {
    return `SELECT id,type,seq,CASE WHEN candidate.type='assistant' THEN (
      WITH message(data) AS MATERIALIZED (SELECT candidate.data)
      SELECT CASE WHEN data IS NOT NULL THEN (
        WITH parts AS MATERIALIZED (${inlinePartsSQL("message.data")})
        ${projectionSelect(layouts)}
      ) END FROM message
    ) ELSE '' END AS projection
      FROM session_message candidate WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`
  }
  // Materialize each assistant's split parts once into compact (position, part_bytes, tag)
  // rows so validation and projection share one index scan and one JSONB parse per part.
  // Tag encoding: '!' invalid, '' ignored, 'R'/'r'/'T'/'t' marker, 'X' unnamed tool, 'x'+name named tool.
  const partVisible = nonBlankTextSQL("b")
  return `SELECT id,type,seq,CASE
    WHEN candidate.type='assistant' AND octet_length(candidate.data)<=${MESSAGE_LIMIT} AND json_valid(candidate.data) THEN (
      WITH split_parts AS MATERIALIZED (
        SELECT p.ordinal AS position,octet_length(p.data) AS part_bytes,
          CASE
            WHEN p.session_id IS NOT candidate.session_id
              OR typeof(p.ordinal)<>'integer' OR p.ordinal<0 OR p.ordinal>9007199254740991
              OR typeof(p.data)<>'text' OR octet_length(p.data)>${MESSAGE_LIMIT}
              OR NOT json_valid(p.data)
            THEN '!'
            ELSE (
              WITH parsed(b) AS MATERIALIZED (SELECT jsonb(p.data))
              SELECT CASE
                WHEN json_type(b,'$.type') IS NOT 'text'
                  OR json_extract(b,'$.type') IS NOT p.type
                  OR CASE WHEN p.type='tool'
                       THEN json_type(b,'$.id') IS NOT 'text' OR p.call_id IS NOT json_extract(b,'$.id')
                       ELSE p.call_id IS NOT NULL END
                THEN '!'
                WHEN p.type='tool' THEN coalesce('x' || ${toolNameSQL("b")},'X')
                WHEN p.type='reasoning' THEN CASE WHEN ${partVisible} THEN 'R' ELSE 'r' END
                WHEN p.type='text' THEN CASE WHEN (env.active OR ${ordinaryTextSQL("b")})
                  AND json_type(b,'$.text')='text'
                  THEN CASE WHEN ${partVisible} THEN 'T' ELSE 't' END
                  ELSE '' END
                ELSE ''
              END FROM parsed
            )
          END AS tag
        FROM (SELECT ${activeAssistantSQL("candidate.data")} AS active LIMIT 1) env
        CROSS JOIN (
          SELECT session_id,ordinal,type,call_id,data
          FROM session_part
          WHERE message_id=candidate.id
          ORDER BY ordinal LIMIT ${MAX_PARTS + 1}
        ) p
      )
      SELECT CASE WHEN (
        SELECT count(*)=0 OR (
          count(*)<=${MAX_PARTS}
          AND octet_length(candidate.data)+coalesce(sum(part_bytes),0)+count(*)<=${MESSAGE_LIMIT}
          AND coalesce(max(tag='!'),0)=0
          AND json_type(candidate.data,'$.content')='array'
          AND NOT EXISTS(SELECT 1 FROM json_each(candidate.data,'$.content') tail WHERE tail.type<>'object')
        ) FROM split_parts
      ) THEN (
        WITH parts AS (
          SELECT 0 AS source,position,
            CASE WHEN substr(tag,1,1)='x' THEN 'X' ELSE tag END AS kind,
            CASE WHEN substr(tag,1,1)='x' THEN substr(tag,2) END AS name
          FROM split_parts WHERE tag<>''
          UNION ALL
          ${inlinePartsSQL("candidate.data")}
        )
        ${projectionSelect(layouts)}
      ) END
    )
    WHEN candidate.type='assistant' THEN NULL
    WHEN EXISTS (SELECT 1 FROM session_part WHERE message_id=candidate.id) THEN NULL
    ELSE ''
  END AS projection
    FROM session_message candidate WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`
}

// Checkpoint boundaries survive deletion: removing an early row must not shift
// every later chunk. Only changed chunks need technical-part JSON projection.
// Each method keeps the entry shape its callers validate strictly.
export async function readSessionOutline(db: DatabaseSync, scope: HistoryScope,
  cursor: { after: number; through: number } | undefined, signal: AbortSignal, startAfter = -1,
  known: OutlineCheckpoint[] = [], layouts: LayoutMode = false): Promise<OutlineResult> {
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
    if (after >= through) return { status: "outline", entries: [], checkpoints: [], total, cursor: null }
    const storage = messageStorage(db)
    const headers = db.prepare(headersSQL(storage, where))
    const project = db.prepare(projectOutlineSQL(storage, where, layouts))
    const entries: OutlineEntry[] = [], checkpoints: Array<OutlineCheckpoint & { changed: boolean }> = []
    let examined = 0, layoutCharacters = 0
    let bytes = 0, nodes = 0
    // Row counts do not bound time: one assistant can contain megabytes of tool
    // output. Cooperate during both checkpoint reads and JSON projection. A
    // single SQLite step is still synchronous, so this is not a hard deadline.
    let turnStarted = performance.now()
    page: do {
      signal.throwIfAborted()
      const previous = known.find(item => item.after === after)
      // Grow the last range to 512 rows before creating another checkpoint.
      // Otherwise one append per refresh eventually exhausts the manifest budget.
      const end = Math.min(previous && previous !== known.at(-1) ? previous.through : through, through)
      const rows: Array<Record<string, unknown>> = []
      for (const row of headers.iterate(...params, after, end)) {
        signal.throwIfAborted()
        // User attachments contribute only their stored length to the digest.
        const limit = row.type === "user" ? USER_WINDOW_INPUT : MESSAGE_LIMIT
        let rowBytes = row.bytes
        let timeUpdated = row.time_updated
        if (storage.split) {
          if (rowBytes === null || row.split === "!") return { status: "blocked", reason: "unsupported_storage" }
          if (typeof row.split === "string") {
            const [extraBytes, mergedUpdated] = JSON.parse(row.split) as [number, number | string | null]
            rowBytes = Number(rowBytes) + extraBytes
            timeUpdated = mergedUpdated
          }
        }
        if (rowBytes === null || Number(rowBytes) > limit) return { status: "blocked", reason: "unsupported_storage" }
        rows.push(storage.split ? { id: row.id, type: row.type, seq: row.seq, time_updated: timeUpdated, bytes: rowBytes } : row)
        if (rows.length % 128 === 0 || performance.now() - turnStarted >= TURN_BUDGET_MS) {
          await yieldTurn(undefined, { signal })
          turnStarted = performance.now()
        }
      }
      // If a cached range gained >512 rows, split and rebuild it instead of
      // declaring the unseen suffix unchanged.
      const last = rows.at(-1)
      const chunkEnd = rows.length === 512 ? Number(last!.seq) : end
      const digest = checkpointDigest(rows, layouts)
      const changed = previous?.through !== chunkEnd || previous.digest !== digest
        // The live tail is cheap and may change twice within a millisecond.
        || chunkEnd >= maximum
      if (changed) {
        const start = entries.length
        for (const row of project.iterate(...params, after, chunkEnd)) {
          signal.throwIfAborted()
          if (typeof row.projection !== "string") return { status: "blocked", reason: "unsupported_storage" }
          const projection = row.type === "assistant" ? JSON.parse(row.projection) as OutlineProjection : undefined
          const tools = projection?.tools ?? 0
          const layout = layouts && projection ? displayLayout(projection.layout ?? "",
            tools > 1 ? projection.toolNames : undefined) : {}
          layoutCharacters += layout.layout?.length ?? 0
          const entry: OutlineEntry = { id: String(row.id), seq: Number(row.seq), type: row.type as OutlineEntry["type"],
            tools, reasoning: projection?.reasoning ?? 0, text: projection?.text ?? 0,
            ...(tools ? { toolName: boundedToolName(projection?.toolName) } : {}), ...layout }
          bytes += Buffer.byteLength(JSON.stringify(entry)) + 1
          nodes += 15 + (entry.toolNames?.length ?? 0)
          if (bytes > ENTRY_BYTES || nodes > ENTRY_NODES) {
            // A dense range can overflow even on an empty page. Commit only
            // the admitted prefix and resume at the first unreported row.
            if (entries.length > start) {
              const last = entries.at(-1)!.seq
              const digest = checkpointDigest(rows.slice(0, entries.length - start), layouts)
              checkpoints.push({ after, through: last, digest, changed })
              after = last
            }
            if (!checkpoints.length) return { status: "blocked", reason: "unsupported_storage" }
            break page
          }
          entries.push(entry)
          if (entries.length % 128 === 0 || performance.now() - turnStarted >= TURN_BUDGET_MS) {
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
