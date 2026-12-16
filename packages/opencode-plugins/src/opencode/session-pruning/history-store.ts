import { createHash } from "node:crypto"
import type { DatabaseSync } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { Schema } from "effect"
import { contractSchema, nonNegativeInt } from "../../schema-contract"
import { historyScopeSQL, historyContent, historyTexts, MAX_MESSAGE_BYTES, HISTORY_SLICE_MS, sliceUtf16Safe, textProjection } from "./history-content"
import { previewContent } from "./planner"
import { projectStoredMedia } from "./media-blob"
import { messageStorage } from "./message-storage"
import { BEFORE_SESSION_REVERT, hasRevertSeq } from "./navigation-scope"
import type { HistoryQuery, HistoryNativePage, HistoryHit } from "./history-contract"

export interface HistoryScope { directory: string; workspaceID?: string; sessionID?: string; projectID?: string }
const cursorSchema = contractSchema(Schema.Struct({
  after: nonNegativeInt,
  through: nonNegativeInt,
  binding: Schema.String,
}))

// Match Rune's literal highlights. Both substitutions preserve UTF-16 offsets.
function foldLiteral(text: string): string {
  return text.toLowerCase().replaceAll("ς", "σ").replaceAll("ſ", "s")
}

function mapLowerOffset(text: string, lowerIndex: number): number {
  let lowerOffset = 0
  let index = 0
  while (index < text.length && lowerOffset < lowerIndex) {
    const step = text.codePointAt(index)! > 0xffff ? 2 : 1
    const nextLower = lowerOffset + text.slice(index, index + step).toLowerCase().length
    if (nextLower > lowerIndex) return index
    lowerOffset = nextLower
    index += step
  }
  return index
}

function excerpt(text: string, query: string): string | undefined {
  const lower = foldLiteral(text)
  const lowerIndex = lower.indexOf(query)
  if (lowerIndex < 0) return undefined
  const index = lower.length === text.length ? lowerIndex : mapLowerOffset(text, lowerIndex)
  const start = Math.max(0, index - 80)
  return sliceUtf16Safe(text, start, 320)
}

function findHit(content: unknown, query: string, includeTechnical: boolean): Pick<HistoryHit, "partIndex" | "kind" | "excerpt"> | undefined {
  if (!Array.isArray(content)) return
  for (const { text, partIndex, kind } of historyTexts(content, includeTechnical)) {
    const match = excerpt(text, query)
    if (match !== undefined) return { partIndex, kind, excerpt: match }
  }
}

// Search and metadata counts examine up to 1024 rows / 32 owners / 40 ms;
// content counts/pruning retain 32-row pages. Materialize one bounded message
// and yield between rows. No index/triggers in OpenCode's DB.
// The rowid horizon prevents an active generation from extending a traversal.
export async function queryHistoryPage(db: DatabaseSync, scope: HistoryScope, input: HistoryQuery, signal: AbortSignal): Promise<HistoryNativePage> {
  const newestFirst = input.purpose === "search" && Boolean(scope.sessionID)
  // Session search follows transcript sequence; older rowid cursors must not resume in sequence space.
  const binding = createHash("sha256").update(JSON.stringify([scope, input.query, input.includeTechnical, input.purpose,
    ...(newestFirst ? ["newest-first"] : [])])).digest("hex")
  const { where, params } = historyScopeSQL(scope)
  const pruneOnly = input.purpose === "prune"
  const roleFilter = pruneOnly ? " AND m.type = 'assistant'" : ""
  const visible = input.purpose === "search" && hasRevertSeq(db) ? BEFORE_SESSION_REVERT : ""
  const cursor = input.cursor ? cursorSchema.parse(JSON.parse(Buffer.from(input.cursor, "base64url").toString())) : {
    after: newestFirst ? null : 0,
    through: Number(db.prepare(`SELECT coalesce(max(m.rowid),0) AS maximum FROM session_message m JOIN session_v2 s ON s.id=m.session_id WHERE ${where}${visible}${roleFilter}`).get(...params)?.maximum ?? 0),
    binding,
  }
  if (cursor.binding !== binding || (!newestFirst && (cursor.after ?? 0) > cursor.through)) {
    throw new Error("Invalid history cursor")
  }
  const result: HistoryNativePage = { status: "page", scanned: 0, tools: 0, reasoning: 0, skipped: 0, hits: [], candidates: [], cursor: null, sessions: [] }
  const countMessagesOnly = input.purpose === "stats" && !input.includeTechnical
  const textOnly = input.purpose === "search" && !input.includeTechnical
  const rowLimit = countMessagesOnly || input.purpose === "search" ? 1024 : 32
  const storage = messageStorage(db)
  const dataColumn = countMessagesOnly ? "NULL" : `CASE WHEN ${storage.bytes("m")} <= ? THEN ${textOnly ? textProjection : "m.data"} END`
  const position = newestFirst ? "m.seq" : "m.rowid"
  const range = `WHERE ${where}${visible}${roleFilter} AND m.rowid <= ?`
  const seek = cursor.after === null ? "" : ` AND ${position} ${newestFirst ? "<" : ">"} ?`
  const rows = db.prepare(`SELECT ${position} AS position,m.id,m.session_id,m.type,s.directory,s.workspace_id,
    ${dataColumn} AS data
    FROM ${countMessagesOnly ? "session_message" : storage.table} m JOIN session_v2 s ON s.id=m.session_id
    ${range}${seek} ORDER BY ${position} ${newestFirst ? "DESC" : "ASC"} LIMIT ${rowLimit}`)
  let after = cursor.after
  const started = performance.now()
  const query = foldLiteral(input.query.trim())
  for (const row of rows.iterate(...(countMessagesOnly ? [] : [MAX_MESSAGE_BYTES]), ...params, cursor.through,
    ...(cursor.after === null ? [] : [cursor.after]))) {
    signal.throwIfAborted()
    let owner = result.sessions.find(owner => owner.sessionID === row.session_id)
    if (!owner && result.sessions.length === 32) break
    after = Number(row.position)
    result.scanned++
    if (!owner) {
      owner = { sessionID: String(row.session_id), directory: String(row.directory),
        ...(typeof row.workspace_id === "string" ? { workspaceID: row.workspace_id } : {}),
        scanned: 0, tools: 0, reasoning: 0, skipped: 0 }
      result.sessions.push(owner)
    }
    owner.scanned++
    if (countMessagesOnly) {
      await yieldTurn(undefined, { signal })
      if (performance.now() - started >= HISTORY_SLICE_MS) break
      continue
    }
    const previousSkipped = result.skipped
    try {
      if (typeof row.data !== "string") throw new Error("Oversized history message")
      const data = JSON.parse(row.data)
      const content = historyContent(data, row.type)
      const tools = textOnly ? 0 : content.filter((p: any) => p?.type === "tool").length
      const reasoning = textOnly ? 0 : content.filter((p: any) => p?.type === "reasoning").length
      result.tools += tools
      result.reasoning += reasoning
      owner.tools += tools
      owner.reasoning += reasoning
      if (input.purpose === "prune" && row.type === "assistant" && tools + reasoning) {
        // Revisions of the native form, as the pruning transaction checks them.
        const projection = projectStoredMedia(db, data, Buffer.byteLength(row.data), MAX_MESSAGE_BYTES)
        const preview = projection.status === "ok" ? previewContent(projection.data) : projection
        if (preview.status === "preview") result.candidates.push({ messageID: String(row.id), revision: preview.revision, toolCount: tools, reasoningCount: reasoning })
        else result.skipped++
      }
      if (input.purpose === "search" && query) {
        const hit = findHit(content, query, input.includeTechnical)
        if (hit) result.hits.push({ sessionID: String(row.session_id), messageID: String(row.id), role: String(row.type), ...hit })
      }
    } catch { result.skipped++ }
    owner.skipped += result.skipped - previousSkipped
    await yieldTurn(undefined, { signal })
    if (result.hits.length === 32 || performance.now() - started >= HISTORY_SLICE_MS) break
  }
  // Empty pages complete the scan too, including deletions since the first page.
  if (result.scanned && after !== null && (newestFirst
    ? db.prepare(`SELECT 1 FROM session_message m JOIN session_v2 s ON s.id=m.session_id ${range} AND m.seq < ? LIMIT 1`)
      .get(...params, cursor.through, after)
    : after < cursor.through)) {
    result.cursor = Buffer.from(JSON.stringify({ ...cursor, after })).toString("base64url")
  }
  return result
}
