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
const TOOL_NAME = `substr(CASE
  WHEN json_type(value,'$.name')='text' THEN json_extract(value,'$.name')
  WHEN json_type(value,'$.tool')='text' THEN json_extract(value,'$.tool') END,1,256)`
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

function projectOutlineSQL(storage: ReturnType<typeof messageStorage>, where: string, layouts: LayoutMode): string {
  const native = `${storage.split ? `SELECT 0 AS source,ordinal AS position,type AS partType,data AS value
      FROM session_part WHERE message_id=candidate.id UNION ALL` : ""}
    SELECT 1 AS source,key AS position,json_extract(value,'$.type') AS partType,value
      FROM json_each(message.data,'$.content')`
  const visible = nonBlankTextSQL("value")
  // Other roles need only their checked headers, but only assistants may own split parts.
  const unexpectedParts = storage.split
    ? "WHEN EXISTS (SELECT 1 FROM session_part WHERE message_id=candidate.id) THEN NULL" : ""
  // Validate the envelope once. Sort only marker kinds and bounded names, never
  // the tool outputs. Number slots after removing the parts absent from the window.
  return `SELECT id,type,seq,CASE WHEN candidate.type='assistant' THEN (
    WITH message(data) AS MATERIALIZED (SELECT candidate.${storage.split ? "codenomad_envelope" : "data"})
    SELECT CASE WHEN data IS NOT NULL THEN (
      WITH parts AS MATERIALIZED (
        SELECT source,position,CASE partType
          WHEN 'tool' THEN 'X'
          WHEN 'reasoning' THEN CASE WHEN ${visible} THEN 'R' ELSE 'r' END
          WHEN 'text' THEN CASE WHEN (active OR ${ordinaryTextSQL("value")})
            AND json_type(value,'$.text')='text'
            THEN CASE WHEN ${visible} THEN 'T' ELSE 't' END END
        END AS kind,CASE WHEN partType='tool' THEN ${TOOL_NAME} END AS name
        FROM (SELECT ${activeAssistantSQL("message.data")} AS active LIMIT 1) CROSS JOIN (${native})
      )
      SELECT json_object(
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
      )
    ) END FROM message
  ) ${unexpectedParts} ELSE '' END AS projection
    FROM ${storage.table} candidate WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`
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
    const headers = db.prepare(`SELECT id,type,seq,time_updated,${storage.split ? storage.bytes() : "octet_length(data)"} AS bytes
      FROM ${storage.table} WHERE ${where} AND seq>? AND seq<=? ORDER BY seq LIMIT 512`)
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
      const rows = []
      for (const row of headers.iterate(...params, after, end)) {
        signal.throwIfAborted()
        // User attachments contribute only their stored length to the digest.
        const limit = row.type === "user" ? USER_WINDOW_INPUT : 16 * 1024 * 1024
        if (row.bytes === null || Number(row.bytes) > limit) return { status: "blocked", reason: "unsupported_storage" }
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
