import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { ownedSession } from "./navigation-scope"
import { projectStoredMedia } from "./media-blob"
import { messageStorage } from "./message-storage"
import type { HistoryScope } from "./history-store"
import { navigationWindowResultSchema, WINDOW_FILTER_TOOLS, type NavigationTarget, type NavigationWindowResult, type WindowFilter } from "./navigation-contract"
import { projectStoredUserFiles, USER_WINDOW_INPUT } from "./user-files"
import { USER_FILES_REFERENCE } from "./user-file-contract"
export { readSessionOutline } from "./outline-index"

const PAGE_SIZE = 200
const MESSAGE_BYTES = 16 * 1024 * 1024
const WINDOW_BYTES = 24 * 1024 * 1024
const YIELD_EVERY = 16
const FILTER_SCAN_BATCH = 256
const FILTER_MAX_SCAN = 16384
const KNOWN_CONCRETE_TOOLS = new Set<string>(WINDOW_FILTER_TOOLS.filter(t => t !== "other"))
const VISIBLE_TEXT_SQL = "length(trim(coalesce(json_extract(value,'$.text'),''),char(32,9,10,13)))>0"

function toolBucket(name: unknown): string {
  if (typeof name !== "string") return "other"
  if (name === "shell") return "bash"
  if (name === "subagent") return "task"
  return KNOWN_CONCRETE_TOOLS.has(name) ? name : "other"
}

function isToolHidden(name: unknown, filter: WindowFilter): boolean {
  if (filter.hideAllTools) return true
  if (!filter.hideTools?.length) return false
  return filter.hideTools.includes(toolBucket(name) as typeof WINDOW_FILTER_TOOLS[number])
}

function expandConcreteToolNames(buckets: Iterable<string>): string[] {
  const names: string[] = []
  for (const bucket of buckets) {
    if (bucket === "other") continue
    names.push(bucket)
    if (bucket === "bash") names.push("shell")
    if (bucket === "task") names.push("subagent")
  }
  return names
}

function buildKeepSql(filter: WindowFilter): string {
  const hiddenSet = new Set<string>(filter.hideTools ?? [])
  const hideTask = Boolean(filter.hideAllTools || hiddenSet.has("task"))
  const visibleParts: string[] = [
    `(json_extract(value,'$.type')='text' AND coalesce(json_extract(value,'$.synthetic'),0)=0 AND coalesce(json_extract(value,'$.ignored'),0)=0 AND ${VISIBLE_TEXT_SQL})`,
    hideTask
      ? "json_extract(value,'$.type') IN ('file','skill','shell')"
      : "json_extract(value,'$.type') IN ('file','skill','shell','subagent_report')",
  ]
  if (!filter.hideReasoning) {
    visibleParts.push(`(json_extract(value,'$.type')='reasoning' AND ${VISIBLE_TEXT_SQL})`)
  }
  visibleParts.push(
    "(json_extract(value,'$.type')='tool' AND (json_extract(value,'$.state.status') IS NULL OR json_extract(value,'$.state.status') IN ('pending','running','streaming')))",
  )
  if (!filter.hideAllTools) {
    const rawName = "coalesce(json_extract(value,'$.name'),json_extract(value,'$.tool'),'')"
    if (hiddenSet.size === 0) {
      visibleParts.push("json_extract(value,'$.type')='tool'")
    } else if (hiddenSet.has("other")) {
      const visibleBuckets = WINDOW_FILTER_TOOLS.filter(t => t !== "other" && !hiddenSet.has(t))
      const visibleNames = expandConcreteToolNames(visibleBuckets)
      if (visibleNames.length > 0) {
        const list = visibleNames.map(n => `'${n}'`).join(",")
        visibleParts.push(`(json_extract(value,'$.type')='tool' AND ${rawName} IN (${list}))`)
      }
    } else {
      const hiddenNames = expandConcreteToolNames(hiddenSet)
      if (hiddenNames.length > 0) {
        const list = hiddenNames.map(n => `'${n}'`).join(",")
        visibleParts.push(`(json_extract(value,'$.type')='tool' AND ${rawName} NOT IN (${list}))`)
      } else {
        visibleParts.push("json_extract(value,'$.type')='tool'")
      }
    }
  }
  const assistantKeep = `(json_type(data,'$.time.completed') IS NULL OR coalesce(json_type(data,'$.error'),'null')<>'null' OR EXISTS (SELECT 1 FROM json_each(data,'$.content') WHERE ${visibleParts.join(" OR ")}))`
  return `CASE
    WHEN type IN ('user','compaction','shell') THEN 1
    WHEN type='system' THEN ${filter.hideSystem ? 0 : 1}
    WHEN type='synthetic' THEN ${hideTask ? 0 : 1}
    WHEN type='assistant' THEN CASE WHEN ${assistantKeep} THEN 1 ELSE 0 END
    ELSE 0
  END`
}

function stripHiddenAssistantParts(data: Record<string, unknown>, filter: WindowFilter): Record<string, unknown> {
  const time = data.time as Record<string, unknown> | undefined
  if (time?.completed == null || !Array.isArray(data.content)) return data
  let stripped = false
  const kept: unknown[] = []
  for (let i = 0; i < data.content.length; i++) {
    const item = data.content[i]
    if (item && typeof item === "object") {
      const part = item as Record<string, unknown>
      if (part.type === "reasoning" && filter.hideReasoning) {
        stripped = true
        continue
      }
      if (part.type === "tool") {
        const status = (part.state as Record<string, unknown> | undefined)?.status
        const active = status == null || status === "pending" || status === "running" || status === "streaming"
        if (!active && isToolHidden(part.name ?? part.tool, filter)) {
          stripped = true
          continue
        }
      }
      kept.push(stripped ? { ...part, partIndex: i } : part)
    } else {
      kept.push(item)
    }
  }
  return stripped ? { ...data, content: kept } : data
}

export async function readNavigationWindow(
  db: DatabaseSync,
  scope: HistoryScope,
  target: NavigationTarget,
  signal: AbortSignal,
  referenceFiles = false,
  filter?: WindowFilter,
): Promise<NavigationWindowResult> {
  signal.throwIfAborted()
  const activeFilter = filter && (filter.hideAllTools || filter.hideTools?.length || filter.hideReasoning || filter.hideSystem)
    ? filter : undefined
  db.exec("BEGIN")
  try {
    const boundary = ownedSession(db, scope)
    const where = "session_id=?" + (boundary ? " AND id < ?" : "")
    const params: SQLInputValue[] = [scope.sessionID!, ...(boundary ? [boundary] : [])]
    let sequence: number | undefined
    if ("messageID" in target) {
      const anchor = db.prepare(`SELECT seq FROM session_message WHERE ${where} AND id=?`).get(...params, target.messageID)
      if (!anchor) return { status: "blocked", reason: "anchor_missing" }
      sequence = Number(anchor.seq)
    }
    const storage = messageStorage(db)
    const select = (clause: string, args: SQLInputValue[], ascending: boolean, count: number) => db.prepare(
      `SELECT id,type,seq,${storage.bytes()} AS bytes FROM ${storage.table} WHERE ${where} ${clause} ORDER BY seq ${ascending ? "ASC" : "DESC"} LIMIT ?`,
    ).all(...params, ...args, count)
    let rows: Array<Record<string, unknown>>
    let filteredHasOlder: boolean | undefined
    let filteredHasNewer: boolean | undefined
    if (!activeFilter) {
      rows = target.kind === "around"
        ? [...select("AND seq < ?", [sequence!], false, 80).reverse(), ...select("AND seq >= ?", [sequence!], true, 120)]
        : target.kind === "latest" ? select("", [], false, PAGE_SIZE).reverse()
          : target.kind === "oldest" ? select("", [], true, PAGE_SIZE)
            : target.kind === "before"
              ? [...select("AND seq < ?", [sequence!], false, 184).reverse(), ...select("AND seq >= ?", [sequence!], true, 16)]
              : [...select("AND seq <= ?", [sequence!], false, 16).reverse(), ...select("AND seq > ?", [sequence!], true, 184)]
    } else {
      const keepSql = buildKeepSql(activeFilter)
      const scanFiltered = async (
        startSeq: number | undefined,
        inclusive: boolean,
        ascending: boolean,
        limit: number,
        mustIncludeSeq?: number,
      ): Promise<{ rows: Array<Record<string, unknown>>; hasMore: boolean }> => {
        const kept: Array<Record<string, unknown>> = []
        let cursor = startSeq
        let firstBatch = true
        let scanned = 0
        while (scanned < FILTER_MAX_SCAN) {
          signal.throwIfAborted()
          let clause = ""
          const args: SQLInputValue[] = []
          if (cursor !== undefined) {
            const op = ascending ? (firstBatch && inclusive ? ">=" : ">") : (firstBatch && inclusive ? "<=" : "<")
            clause = `AND seq ${op} ?`
            args.push(cursor)
          }
          firstBatch = false
          const batch = db.prepare(
            `SELECT id,type,seq,${storage.bytes()} AS bytes,${keepSql} AS keep FROM ${storage.table} WHERE ${where} ${clause} ORDER BY seq ${ascending ? "ASC" : "DESC"} LIMIT ?`,
          ).all(...params, ...args, FILTER_SCAN_BATCH)
          if (batch.length === 0) return { rows: kept, hasMore: false }
          for (const row of batch) {
            scanned++
            const rowSeq = Number(row.seq)
            cursor = rowSeq
            if (Number(row.keep) === 1 || (mustIncludeSeq !== undefined && rowSeq === mustIncludeSeq)) {
              if (kept.length >= limit) {
                return { rows: kept, hasMore: true }
              }
              kept.push(row)
            }
          }
          if (batch.length < FILTER_SCAN_BATCH) return { rows: kept, hasMore: false }
          await yieldTurn(undefined, { signal })
        }
        const extra = cursor !== undefined && db.prepare(
          `SELECT 1 FROM session_message WHERE ${where} AND seq ${ascending ? ">" : "<"} ? LIMIT 1`,
        ).get(...params, cursor)
        return { rows: kept, hasMore: Boolean(extra) }
      }
      if (target.kind === "latest") {
        const res = await scanFiltered(undefined, false, false, PAGE_SIZE)
        rows = res.rows.reverse()
        filteredHasOlder = res.hasMore
        filteredHasNewer = false
        if (rows.length === 0) {
          // Keep one anchor row when a non-empty session consists solely of hidden rows so the UI
          // does not misclassify it as a brand-new empty session.
          rows = select("", [], false, 1)
        }
      } else if (target.kind === "oldest") {
        const res = await scanFiltered(undefined, false, true, PAGE_SIZE)
        rows = res.rows
        filteredHasOlder = false
        filteredHasNewer = res.hasMore
        if (rows.length === 0) {
          rows = select("", [], true, 1)
        }
      } else if (target.kind === "around") {
        const prev = await scanFiltered(sequence!, false, false, 80)
        const next = await scanFiltered(sequence!, true, true, 120, sequence!)
        rows = [...prev.rows.reverse(), ...next.rows]
        filteredHasOlder = prev.hasMore
        filteredHasNewer = next.hasMore
      } else if (target.kind === "before") {
        const prev = await scanFiltered(sequence!, false, false, 184)
        const next = await scanFiltered(sequence!, true, true, 16, sequence!)
        rows = [...prev.rows.reverse(), ...next.rows]
        filteredHasOlder = prev.hasMore
        filteredHasNewer = next.hasMore
      } else {
        const prev = await scanFiltered(sequence!, true, false, 16, sequence!)
        const next = await scanFiltered(sequence!, false, true, 184)
        rows = [...prev.rows.reverse(), ...next.rows]
        filteredHasOlder = prev.hasMore
        filteredHasNewer = next.hasMore
      }
    }
    if (referenceFiles) {
      let budget = USER_WINDOW_INPUT
      const take = (candidates: typeof rows) => {
        const kept = []
        for (const row of candidates) {
          // Under active filtering, assistant rows are stripped before measuring windowBytes below;
          // only user rows consume raw USER_WINDOW_INPUT pre-budget here.
          const bytes = activeFilter && row.type === "assistant" ? 0 : Number(row.bytes)
          if (bytes > budget) break
          budget -= bytes
          kept.push(row)
        }
        return kept
      }
      const cut = sequence === undefined ? -1 : rows.findIndex(row => Number(row.seq) === sequence)
      let kept
      if (target.kind === "latest") kept = take(rows.slice().reverse()).reverse()
      else if (target.kind === "oldest") kept = take(rows)
      else if (cut < 0) return { status: "blocked", reason: "conflict" }
      else if (target.kind === "before") {
        const earlier = take(rows.slice(0, cut).reverse())
        kept = [...earlier.reverse(), ...take(rows.slice(cut))]
        if (cut > 0 && !earlier.length) return { status: "blocked", reason: "unsupported_storage" }
      } else if (target.kind === "after") {
        const later = take(rows.slice(cut + 1))
        kept = [...take(rows.slice(0, cut + 1).reverse()).reverse(), ...later]
        if (cut + 1 < rows.length && !later.length) return { status: "blocked", reason: "unsupported_storage" }
      } else {
        const later = take(rows.slice(cut))
        if (!later.length) return { status: "blocked", reason: "unsupported_storage" }
        kept = [...take(rows.slice(0, cut).reverse()).reverse(), ...later]
      }
      if (!kept.length && rows.length) return { status: "blocked", reason: "unsupported_storage" }
      if (kept.length < rows.length) {
        if (kept[0]?.seq !== rows[0]?.seq) filteredHasOlder = true
        if (kept.at(-1)?.seq !== rows.at(-1)?.seq) filteredHasNewer = true
      }
      rows = kept
    }
    const ordinary = referenceFiles ? rows.filter(row => row.type !== "user") : rows
    if (ordinary.some(row => Number(row.bytes) > MESSAGE_BYTES)
      || (!activeFilter && ordinary.reduce((n, row) => n + Number(row.bytes), 0) > WINDOW_BYTES)) {
      return { status: "blocked", reason: "unsupported_storage" }
    }
    const messages = []
    const read = db.prepare(`SELECT data FROM ${storage.table} WHERE session_id=? AND id=?`)
    let windowBytes = 0
    for (const row of rows) {
      signal.throwIfAborted()
      let data: Record<string, unknown>
      let minimumBytes = 0
      if (referenceFiles && row.type === "user") {
        const projection = projectStoredUserFiles(db, scope.sessionID!, String(row.id), MESSAGE_BYTES, signal)
        if (!projection) return { status: "blocked", reason: "unsupported_storage" }
        data = projection
      } else {
        const stored = read.get(scope.sessionID!, String(row.id))
        if (typeof stored?.data !== "string") return { status: "blocked", reason: "conflict" }
        const parsed = JSON.parse(stored.data) as Record<string, unknown>
        const stripped = activeFilter && row.type === "assistant"
          ? stripHiddenAssistantParts(parsed, activeFilter)
          : parsed
        const measuredBytes = stripped === parsed ? Number(row.bytes) : Buffer.byteLength(JSON.stringify(stripped))
        const projection = projectStoredMedia(db, stripped, measuredBytes, MESSAGE_BYTES)
        if (projection.status !== "ok") return { status: "blocked", reason: "unsupported_storage" }
        data = projection.data
        minimumBytes = projection.bytes
      }
      const message = { ...data, id: String(row.id), type: row.type }
      const bytes = referenceFiles || activeFilter ? Math.max(minimumBytes, Buffer.byteLength(JSON.stringify(message))) : minimumBytes
      if (bytes > MESSAGE_BYTES || (windowBytes += bytes) > WINDOW_BYTES) return { status: "blocked", reason: "unsupported_storage" }
      messages.push(message)
      if (messages.length % YIELD_EVERY === 0) await yieldTurn(undefined, { signal })
    }
    const first = rows[0], last = rows.at(-1)
    const older = first && (activeFilter
      ? filteredHasOlder
      : Boolean(db.prepare(`SELECT 1 FROM session_message WHERE ${where} AND seq < ? LIMIT 1`).get(...params, Number(first.seq))))
    const newer = last && (activeFilter
      ? filteredHasNewer
      : Boolean(db.prepare(`SELECT 1 FROM session_message WHERE ${where} AND seq > ? LIMIT 1`).get(...params, Number(last.seq))))
    const result = navigationWindowResultSchema.parse({ status: "window", messages,
      older: older ? { kind: "before", messageID: String(first!.id) } : null,
      newer: newer ? { kind: "after", messageID: String(last!.id) } : null,
      resume: target,
      latest: !newer,
      ...(referenceFiles ? { userFiles: USER_FILES_REFERENCE } : {}),
    })
    return (referenceFiles || activeFilter) && Buffer.byteLength(JSON.stringify({ output: result })) > WINDOW_BYTES
      ? { status: "blocked", reason: "unsupported_storage" } : result
  } finally { db.exec("ROLLBACK") }
}
