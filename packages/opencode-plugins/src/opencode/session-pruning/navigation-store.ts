import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { BEFORE_REVERT, ownedSession } from "./navigation-scope"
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
const YIELD_EVERY = 64
const FILTER_SCAN_BATCH = 256
const FILTER_MAX_SCAN = 16384
const KNOWN_CONCRETE_TOOLS = new Set<string>(WINDOW_FILTER_TOOLS.filter(t => t !== "other"))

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

function buildVisiblePartPredicates(filter: WindowFilter, jsonCol: string, typeExpr: string): string[] {
  const hiddenSet = new Set<string>(filter.hideTools ?? [])
  const hideTask = Boolean(filter.hideAllTools || hiddenSet.has("task"))
  const visibleText = `length(trim(coalesce(json_extract(${jsonCol},'$.text'),''),char(32,9,10,13)))>0`
  const visibleParts: string[] = [
    `(${typeExpr}='text' AND coalesce(json_extract(${jsonCol},'$.synthetic'),0)=0 AND coalesce(json_extract(${jsonCol},'$.ignored'),0)=0 AND ${visibleText})`,
    hideTask
      ? `${typeExpr} IN ('file','skill','shell')`
      : `${typeExpr} IN ('file','skill','shell','subagent_report')`,
  ]
  if (!filter.hideReasoning) {
    visibleParts.push(`(${typeExpr}='reasoning' AND ${visibleText})`)
  }
  visibleParts.push(
    `(${typeExpr}='tool' AND (json_extract(${jsonCol},'$.state.status') IS NULL OR json_extract(${jsonCol},'$.state.status') IN ('pending','running','streaming')))`,
  )
  if (!filter.hideAllTools) {
    const rawName = `coalesce(json_extract(${jsonCol},'$.name'),json_extract(${jsonCol},'$.tool'),'')`
    if (hiddenSet.size === 0) {
      visibleParts.push(`${typeExpr}='tool'`)
    } else if (hiddenSet.has("other")) {
      const visibleBuckets = WINDOW_FILTER_TOOLS.filter(t => t !== "other" && !hiddenSet.has(t))
      const visibleNames = expandConcreteToolNames(visibleBuckets)
      if (visibleNames.length > 0) {
        const list = visibleNames.map(n => `'${n}'`).join(",")
        visibleParts.push(`(${typeExpr}='tool' AND ${rawName} IN (${list}))`)
      }
    } else {
      const hiddenNames = expandConcreteToolNames(hiddenSet)
      if (hiddenNames.length > 0) {
        const list = hiddenNames.map(n => `'${n}'`).join(",")
        visibleParts.push(`(${typeExpr}='tool' AND ${rawName} NOT IN (${list}))`)
      } else {
        visibleParts.push(`${typeExpr}='tool'`)
      }
    }
  }
  return visibleParts
}

function buildKeepSql(filter: WindowFilter, split = false): string {
  const hiddenSet = new Set<string>(filter.hideTools ?? [])
  const hideTask = Boolean(filter.hideAllTools || hiddenSet.has("task"))
  const inlineParts = buildVisiblePartPredicates(filter, "value", "json_extract(value,'$.type')")
  const assistantKeep = split
    ? `(json_type(data,'$.time.completed') IS NULL OR coalesce(json_type(data,'$.error'),'null')<>'null' OR EXISTS (SELECT 1 FROM session_part p WHERE p.message_id=session_message.id AND p.session_id=session_message.session_id AND (${buildVisiblePartPredicates(filter, "p.data", "p.type").join(" OR ")})) OR (coalesce(json_array_length(data,'$.content'),0)>0 AND EXISTS (SELECT 1 FROM json_each(data,'$.content') WHERE ${inlineParts.join(" OR ")})))`
    : `(json_type(data,'$.time.completed') IS NULL OR coalesce(json_type(data,'$.error'),'null')<>'null' OR EXISTS (SELECT 1 FROM json_each(data,'$.content') WHERE ${inlineParts.join(" OR ")}))`
  return `CASE
    WHEN type IN ('user','compaction','shell') THEN 1
    WHEN type='system' THEN ${filter.hideSystem ? 0 : 1}
    WHEN type='synthetic' THEN ${hideTask ? 0 : 1}
    WHEN type='idle' THEN CASE WHEN coalesce(json_type(data,'$.error'),'null')<>'null' THEN 1 ELSE 0 END
    WHEN type='assistant' THEN CASE WHEN ${assistantKeep} THEN 1 ELSE 0 END
    ELSE 0
  END`
}

function isNonBlankText(value: unknown): boolean {
  return typeof value === "string" && value.replace(/^[\s\ufeff]+|[\s\ufeff]+$/g, "").length > 0
}

function isBoundaryPart(item: unknown): boolean {
  if (!item || typeof item !== "object") return false
  const part = item as Record<string, unknown>
  if (part.type === "text") return !part.synthetic && !part.ignored && isNonBlankText(part.text)
  if (part.type === "file") return typeof part.name === "string" && part.name.length > 0
  return false
}

function addUsageFromRow(
  acc: { input: number; output: number; reasoning: number; cacheRead: number; cacheWrite: number; cost: number; any: boolean },
  data: Record<string, unknown>,
): void {
  const tokens = data.tokens as Record<string, unknown> | undefined
  if (!tokens || typeof tokens !== "object") return
  const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? v : 0)
  const cache = (tokens.cache && typeof tokens.cache === "object" ? tokens.cache : {}) as Record<string, unknown>
  acc.input += num(tokens.input)
  acc.output += num(tokens.output)
  acc.reasoning += num(tokens.reasoning)
  acc.cacheRead += num(cache.read)
  acc.cacheWrite += num(cache.write)
  acc.cost += num(data.cost)
  acc.any = true
}

function computePriorTurnUsage(
  db: DatabaseSync,
  table: string,
  split: boolean,
  where: string,
  params: SQLInputValue[],
  afterSeq: number | undefined,
  beforeSeq: number,
): Record<string, unknown> | undefined {
  const gapClause = afterSeq === undefined ? "AND seq < ?" : "AND seq > ? AND seq < ?"
  const gapArgs: SQLInputValue[] = afterSeq === undefined ? [beforeSeq] : [afterSeq, beforeSeq]
  const skipped = split
    ? db.prepare(
      `SELECT type,data,
        EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=session_message.id AND p.session_id=session_message.session_id AND (
          (p.type='text' AND coalesce(json_extract(p.data,'$.synthetic'),0)=0 AND coalesce(json_extract(p.data,'$.ignored'),0)=0 AND length(trim(coalesce(json_extract(p.data,'$.text'),''),char(32,9,10,13)))>0)
          OR (p.type='file' AND json_type(p.data,'$.name')='text' AND length(json_extract(p.data,'$.name'))>0)
        )) AS split_boundary,
        EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=session_message.id AND p.session_id=session_message.session_id) AS has_split_parts,
        EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=session_message.id AND p.session_id=session_message.session_id AND p.type IN ('tool','reasoning')) AS split_technical
      FROM session_message WHERE ${where} ${gapClause} ORDER BY seq DESC LIMIT 256`,
    ).all(...params, ...gapArgs) as Array<{ type?: unknown; data?: unknown; split_boundary?: unknown; has_split_parts?: unknown; split_technical?: unknown }>
    : db.prepare(
      `SELECT type,data FROM ${table} WHERE ${where} ${gapClause} ORDER BY seq DESC LIMIT 256`,
    ).all(...params, ...gapArgs) as Array<{ type?: unknown; data?: unknown; split_boundary?: unknown; has_split_parts?: unknown; split_technical?: unknown }>
  if (skipped.length === 0) return undefined
  const acc = { input: 0, output: 0, reasoning: 0, cacheRead: 0, cacheWrite: 0, cost: 0, any: false }
  for (const row of skipped) {
    if (row.type === "user" || row.type === "compaction" || row.type === "shell") break
    if (row.type !== "assistant" || typeof row.data !== "string") continue
    if (Number(row.split_boundary) === 1) break
    let parsed: Record<string, unknown>
    try {
      parsed = JSON.parse(row.data) as Record<string, unknown>
    } catch {
      continue
    }
    const content = Array.isArray(parsed.content) ? parsed.content : []
    const hasSplitTechnical = Number(row.split_technical) === 1
    if (content.length === 0 && Number(row.has_split_parts) !== 1 && isNonBlankText(parsed.text)) break
    let hasTechnical = hasSplitTechnical
    let hitBoundary = false
    for (const part of content) {
      if (isBoundaryPart(part)) {
        hitBoundary = true
        break
      }
      if (part && typeof part === "object") {
        const kind = (part as Record<string, unknown>).type
        if (kind === "tool" || kind === "reasoning") hasTechnical = true
      }
    }
    if (hitBoundary) break
    if (hasTechnical) addUsageFromRow(acc, parsed)
  }
  if (!acc.any) return undefined
  return {
    tokens: {
      input: acc.input,
      output: acc.output,
      reasoning: acc.reasoning,
      cache: { read: acc.cacheRead, write: acc.cacheWrite },
    },
    cost: acc.cost,
  }
}

function stripHiddenAssistantParts(data: Record<string, unknown>, filter: WindowFilter): Record<string, unknown> {
  const time = data.time as Record<string, unknown> | undefined
  if (time?.completed == null || !Array.isArray(data.content)) return data
  let stripped = false
  let nativeToolOrd = 0
  let textRuns = 0
  let reasoningRuns = 0
  let currentFamily: "text" | "reasoning" | null = null
  const kept: unknown[] = []
  for (let i = 0; i < data.content.length; i++) {
    const item = data.content[i]
    if (item && typeof item === "object") {
      const part = item as Record<string, unknown>
      if (part.type === "reasoning") {
        const visible = isNonBlankText(part.text)
        let runOrd: number | undefined
        if (visible) {
          if (currentFamily !== "reasoning") {
            reasoningRuns++
            currentFamily = "reasoning"
          }
          runOrd = reasoningRuns - 1
        }
        if (filter.hideReasoning) {
          stripped = true
          continue
        }
        if (stripped) {
          kept.push(runOrd !== undefined ? { ...part, partIndex: i, reasoningRunOrdinal: runOrd } : { ...part, partIndex: i })
        } else {
          kept.push(part)
        }
        continue
      }
      if (part.type === "tool") {
        const toolOrd = nativeToolOrd++
        currentFamily = null
        const status = (part.state as Record<string, unknown> | undefined)?.status
        const active = status == null || status === "pending" || status === "running" || status === "streaming"
        if (!active && isToolHidden(part.name ?? part.tool, filter)) {
          stripped = true
          continue
        }
        kept.push(stripped ? { ...part, partIndex: i, toolOrdinal: toolOrd } : part)
        continue
      }
      if (part.type === "text") {
        let runOrd: number | undefined
        if (isNonBlankText(part.text)) {
          if (currentFamily !== "text") {
            textRuns++
            currentFamily = "text"
          }
          runOrd = textRuns - 1
        }
        if (stripped) {
          kept.push(runOrd !== undefined ? { ...part, partIndex: i, textRunOrdinal: runOrd } : { ...part, partIndex: i })
        } else {
          kept.push(part)
        }
        continue
      }
      currentFamily = null
      kept.push(stripped ? { ...part, partIndex: i } : part)
    } else {
      currentFamily = null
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
    const where = "session_id=?" + (boundary ? BEFORE_REVERT : "")
    const params: SQLInputValue[] = [scope.sessionID!, ...(boundary ? [boundary] : [])]
    let sequence: number | undefined
    if ("messageID" in target) {
      const anchor = db.prepare(`SELECT seq FROM session_message WHERE ${where} AND id=?`).get(...params, target.messageID)
      if (!anchor) return { status: "blocked", reason: "anchor_missing" }
      sequence = Number(anchor.seq)
    }
    const storage = messageStorage(db)
    const singlePass = !activeFilter && !referenceFiles
    const selectCols = singlePass
      ? `id,type,seq,${storage.bytes()} AS bytes,${storage.split ? "data" : `CASE WHEN ${storage.bytes()} <= ${MESSAGE_BYTES} THEN data END AS data`}`
      : `id,type,seq,${storage.bytes()} AS bytes`
    let scanBytes = 0
    let scanBlocked = false
    const select = (clause: string, args: SQLInputValue[], ascending: boolean, count: number) => {
      const stmt = db.prepare(
        `SELECT ${selectCols} FROM ${storage.table} WHERE ${where} ${clause} ORDER BY seq ${ascending ? "ASC" : "DESC"} LIMIT ?`,
      )
      if (!singlePass) return stmt.all(...params, ...args, count)
      const collected: Array<Record<string, unknown>> = []
      if (scanBlocked) return collected
      // Step row-by-row and stop immediately on MESSAGE_BYTES / WINDOW_BYTES overflow so SQLite
      // never materializes or reconstructs up to 200 rows at once past the 24 MiB window budget.
      for (const row of stmt.iterate(...params, ...args, count)) {
        const rowBytes = Number(row.bytes)
        if (!Number.isFinite(rowBytes) || rowBytes > MESSAGE_BYTES || (scanBytes += rowBytes) > WINDOW_BYTES) {
          scanBlocked = true
          return []
        }
        collected.push(row)
      }
      return collected
    }
    let rows: Array<Record<string, unknown>>
    let filteredHasOlder: boolean | undefined
    let filteredHasNewer: boolean | undefined
    const boundarySeqs = new Set<number>()
    if (!activeFilter) {
      rows = target.kind === "around"
        ? [...select("AND seq < ?", [sequence!], false, 80).reverse(), ...select("AND seq >= ?", [sequence!], true, 120)]
        : target.kind === "latest" ? select("", [], false, PAGE_SIZE).reverse()
          : target.kind === "oldest" ? select("", [], true, PAGE_SIZE)
            : target.kind === "before"
              ? [...select("AND seq < ?", [sequence!], false, 184).reverse(), ...select("AND seq >= ?", [sequence!], true, 16)]
              : [...select("AND seq <= ?", [sequence!], false, 16).reverse(), ...select("AND seq > ?", [sequence!], true, 184)]
      if (scanBlocked) return { status: "blocked", reason: "unsupported_storage" }
    } else {
      const keepSql = buildKeepSql(activeFilter, storage.split)
      const scanTable = storage.split ? "session_message" : storage.table
      const scanBytes = storage.split ? "octet_length(data)" : storage.bytes()
      const scanFiltered = async (
        startSeq: number | undefined,
        inclusive: boolean,
        ascending: boolean,
        limit: number,
        mustIncludeSeq?: number,
      ): Promise<{ rows: Array<Record<string, unknown>>; hasMore: boolean; lastRow?: Record<string, unknown> }> => {
        const kept: Array<Record<string, unknown>> = []
        let cursor = startSeq
        let lastRow: Record<string, unknown> | undefined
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
            `SELECT id,type,seq,${scanBytes} AS bytes,${keepSql} AS keep FROM ${scanTable} WHERE ${where} ${clause} ORDER BY seq ${ascending ? "ASC" : "DESC"} LIMIT ?`,
          ).all(...params, ...args, FILTER_SCAN_BATCH)
          if (batch.length === 0) return { rows: kept, hasMore: false, lastRow }
          for (const row of batch) {
            scanned++
            const rowSeq = Number(row.seq)
            cursor = rowSeq
            lastRow = row
            if (Number(row.keep) === 1 || (mustIncludeSeq !== undefined && rowSeq === mustIncludeSeq)) {
              if (kept.length >= limit) {
                return { rows: kept, hasMore: true, lastRow }
              }
              kept.push(row)
            }
          }
          if (batch.length < FILTER_SCAN_BATCH) return { rows: kept, hasMore: false, lastRow }
          await yieldTurn(undefined, { signal })
        }
        const extra = cursor !== undefined && db.prepare(
          `SELECT 1 FROM session_message WHERE ${where} AND seq ${ascending ? ">" : "<"} ? LIMIT 1`,
        ).get(...params, cursor)
        return { rows: kept, hasMore: Boolean(extra), lastRow }
      }
      if (target.kind === "latest") {
        const res = await scanFiltered(undefined, false, false, PAGE_SIZE)
        rows = res.rows.reverse()
        filteredHasOlder = res.hasMore
        filteredHasNewer = false
        if (rows.length === 0) {
          // Keep one non-painted boundary shell when the tail (or whole session) consists solely
          // of hidden rows so the UI neither treats it as empty nor paints hidden content.
          const anchorRow = res.hasMore && res.lastRow ? [res.lastRow] : select("", [], false, 1)
          rows = anchorRow
          if (rows[0]) boundarySeqs.add(Number(rows[0].seq))
        }
      } else if (target.kind === "oldest") {
        const res = await scanFiltered(undefined, false, true, PAGE_SIZE)
        rows = res.rows
        filteredHasOlder = false
        filteredHasNewer = res.hasMore
        if (rows.length === 0) {
          const anchorRow = res.hasMore && res.lastRow ? [res.lastRow] : select("", [], true, 1)
          rows = anchorRow
          if (rows[0]) boundarySeqs.add(Number(rows[0].seq))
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
        const prevRows = prev.rows.length > 0
          ? prev.rows
          : prev.hasMore && prev.lastRow
            ? (boundarySeqs.add(Number(prev.lastRow.seq)), [prev.lastRow])
            : []
        const anchorRow = next.rows.find(row => Number(row.seq) === sequence!)
        if (anchorRow && Number(anchorRow.keep) !== 1) boundarySeqs.add(sequence!)
        rows = [...prevRows.reverse(), ...next.rows]
        filteredHasOlder = prev.hasMore
        filteredHasNewer = next.hasMore
      } else {
        const prev = await scanFiltered(sequence!, true, false, 16, sequence!)
        const next = await scanFiltered(sequence!, false, true, 184)
        const nextRows = next.rows.length > 0
          ? next.rows
          : next.hasMore && next.lastRow
            ? (boundarySeqs.add(Number(next.lastRow.seq)), [next.lastRow])
            : []
        const anchorRow = prev.rows.find(row => Number(row.seq) === sequence!)
        if (anchorRow && Number(anchorRow.keep) !== 1) boundarySeqs.add(sequence!)
        rows = [...prev.rows.reverse(), ...nextRows]
        filteredHasOlder = prev.hasMore
        filteredHasNewer = next.hasMore
      }
      if (storage.split && rows.length > 0) {
        const placeholders = rows.map(() => "?").join(",")
        const byteRows = db.prepare(
          `SELECT id,${storage.bytes()} AS bytes FROM ${storage.table} WHERE session_id=? AND id IN (${placeholders})`,
        ).all(scope.sessionID!, ...rows.map(row => String(row.id))) as Array<{ id?: unknown; bytes?: unknown }>
        const byId = new Map(byteRows.map(item => [String(item.id), item.bytes]))
        rows = rows.map(row => ({ ...row, bytes: byId.get(String(row.id)) ?? row.bytes }))
      }
    }
    if (referenceFiles) {
      let budget = USER_WINDOW_INPUT
      const take = (candidates: typeof rows) => {
        const kept = []
        for (const row of candidates) {
          // Under active filtering, assistant rows and boundary shells are stripped before
          // measuring windowBytes below; only user rows consume raw USER_WINDOW_INPUT here.
          const bytes = (activeFilter && row.type === "assistant") || boundarySeqs.has(Number(row.seq))
            ? 0 : Number(row.bytes)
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
        const anchorKept = take([rows[cut]!])
        if (!anchorKept.length) return { status: "blocked", reason: "unsupported_storage" }
        const earlier = take(rows.slice(0, cut).reverse())
        if (cut > 0 && !earlier.length) return { status: "blocked", reason: "unsupported_storage" }
        kept = [...earlier.reverse(), ...anchorKept, ...take(rows.slice(cut + 1))]
      } else if (target.kind === "after") {
        const anchorKept = take([rows[cut]!])
        if (!anchorKept.length) return { status: "blocked", reason: "unsupported_storage" }
        const later = take(rows.slice(cut + 1))
        if (cut + 1 < rows.length && !later.length) return { status: "blocked", reason: "unsupported_storage" }
        kept = [...take(rows.slice(0, cut).reverse()).reverse(), ...anchorKept, ...later]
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
    const ordinary = referenceFiles
      ? rows.filter(row => row.type !== "user" && !boundarySeqs.has(Number(row.seq)))
      : rows.filter(row => !boundarySeqs.has(Number(row.seq)))
    if (ordinary.some(row => Number(row.bytes) > MESSAGE_BYTES)
      || (!activeFilter && ordinary.reduce((n, row) => n + Number(row.bytes), 0) > WINDOW_BYTES)) {
      return { status: "blocked", reason: "unsupported_storage" }
    }
    const messages: Array<Record<string, unknown>> = []
    // Unfiltered windows without `referenceFiles` already fetched `data` in the single initial pass.
    // Unfiltered `referenceFiles` windows already passed MESSAGE_BYTES/WINDOW_BYTES checks for `rows`
    // (<= 200 rows); fetch only non-user row IDs in one primary-key batch query.
    let prefetchedData: Map<string, unknown> | undefined
    if (!activeFilter && !singlePass && rows.length > 0) {
      const fetchIds = rows
        .filter(row => !(referenceFiles && row.type === "user"))
        .map(row => String(row.id))
      prefetchedData = new Map()
      if (fetchIds.length > 0) {
        const placeholders = fetchIds.map(() => "?").join(",")
        const batch = db.prepare(
          `SELECT id,data FROM ${storage.table} WHERE session_id=? AND id IN (${placeholders})`,
        ).all(scope.sessionID!, ...fetchIds) as Array<{ id?: unknown; data?: unknown }>
        for (const item of batch) prefetchedData.set(String(item.id), item.data)
      }
    }
    const read = singlePass || prefetchedData ? undefined : db.prepare(`SELECT data FROM ${storage.table} WHERE session_id=? AND id=?`)
    const readBoundaryTime = boundarySeqs.size > 0
      ? db.prepare("SELECT json_extract(data,'$.time.created') AS created FROM session_message WHERE session_id=? AND id=?")
      : undefined
    const projectRow = (row: Record<string, unknown>):
      | { status: "ok"; message: Record<string, unknown>; bytes: number }
      | { status: "blocked"; reason: "conflict" | "unsupported_storage" } => {
      if (boundarySeqs.has(Number(row.seq))) {
        const meta = readBoundaryTime!.get(scope.sessionID!, String(row.id)) as { created?: unknown } | undefined
        if (!meta) return { status: "blocked", reason: "conflict" }
        const created = typeof meta.created === "number" && Number.isFinite(meta.created) ? meta.created : 0
        const message: Record<string, unknown> = {
          id: String(row.id),
          type: "idle",
          time: { created },
        }
        return { status: "ok", message, bytes: Buffer.byteLength(JSON.stringify(message)) }
      }
      let data: Record<string, unknown>
      let minimumBytes = 0
      if (referenceFiles && row.type === "user") {
        const projection = projectStoredUserFiles(db, scope.sessionID!, String(row.id), MESSAGE_BYTES, signal)
        if (!projection) return { status: "blocked", reason: "unsupported_storage" }
        data = projection
      } else {
        const rawData = singlePass
          ? row.data
          : prefetchedData
            ? prefetchedData.get(String(row.id))
            : read!.get(scope.sessionID!, String(row.id))?.data
        if (typeof rawData !== "string") return { status: "blocked", reason: "conflict" }
        const parsed = JSON.parse(rawData) as Record<string, unknown>
        const prepared = activeFilter && row.type === "assistant"
          ? stripHiddenAssistantParts(parsed, activeFilter)
          : parsed
        const measuredBytes = prepared === parsed ? Number(row.bytes) : Buffer.byteLength(JSON.stringify(prepared))
        const projection = projectStoredMedia(db, prepared, measuredBytes, MESSAGE_BYTES)
        if (projection.status !== "ok") return { status: "blocked", reason: "unsupported_storage" }
        data = projection.data
        minimumBytes = projection.bytes
      }
      const message = { ...data, id: String(row.id), type: row.type }
      const bytes = referenceFiles || activeFilter ? Math.max(minimumBytes, Buffer.byteLength(JSON.stringify(message))) : minimumBytes
      if (bytes > MESSAGE_BYTES) return { status: "blocked", reason: "unsupported_storage" }
      return { status: "ok", message, bytes }
    }
    let windowBytes = 0
    if (!activeFilter) {
      for (let idx = 0; idx < rows.length; idx++) {
        const row = rows[idx]!
        signal.throwIfAborted()
        const projected = projectRow(row)
        if (projected.status !== "ok") return projected
        if ((windowBytes += projected.bytes) > WINDOW_BYTES) return { status: "blocked", reason: "unsupported_storage" }
        messages.push(projected.message)
        if (messages.length % YIELD_EVERY === 0) await yieldTurn(undefined, { signal })
      }
    } else if (rows.length > 0) {
      // Reserve only the exact worst-case JSON envelope wrapper for cursors that can be non-null
      // on this target, accounting for JSON string escaping of row IDs.
      const maxEncodedIdLen = rows.reduce(
        (max, row) => Math.max(max, Buffer.byteLength(JSON.stringify(String(row.id)))),
        2,
      )
      const cursorStubId = "x".repeat(Math.max(0, maxEncodedIdLen - 2))
      const envelopeReserve = Buffer.byteLength(JSON.stringify({
        output: {
          status: "window",
          messages: [],
          older: target.kind === "oldest" ? null : { kind: "before", messageID: cursorStubId },
          newer: target.kind === "latest" ? null : { kind: "after", messageID: cursorStubId },
          resume: target,
          latest: false,
          ...(referenceFiles ? { userFiles: USER_FILES_REFERENCE } : {}),
        },
      }))
      const windowBudget = WINDOW_BYTES - envelopeReserve
      const projectedByIdx = new Map<number, { base: Record<string, unknown>; baseBytes: number; message: Record<string, unknown>; bytes: number }>()
      let projectedCount = 0
      const tryInclude = async (idx: number): Promise<"included" | "full" | { status: "blocked"; reason: "conflict" | "unsupported_storage" }> => {
        signal.throwIfAborted()
        const projected = projectRow(rows[idx]!)
        if (projected.status !== "ok") return projected
        const addBytes = projected.bytes + (projectedCount > 0 ? 1 : 0)
        if (windowBytes + addBytes > windowBudget) return "full"
        windowBytes += addBytes
        projectedByIdx.set(idx, {
          base: projected.message,
          baseBytes: projected.bytes,
          message: projected.message,
          bytes: projected.bytes,
        })
        projectedCount++
        if (projectedCount % YIELD_EVERY === 0) await yieldTurn(undefined, { signal })
        return "included"
      }
      let lo = 0
      let hi = -1
      let cut = -1
      if (target.kind === "latest") {
        lo = rows.length
        hi = rows.length - 1
        for (let idx = rows.length - 1; idx >= 0; idx--) {
          const outcome = await tryInclude(idx)
          if (typeof outcome === "object") return outcome
          if (outcome === "full") break
          lo = idx
        }
        if (lo > hi) return { status: "blocked", reason: "unsupported_storage" }
      } else if (target.kind === "oldest") {
        lo = 0
        hi = -1
        for (let idx = 0; idx < rows.length; idx++) {
          const outcome = await tryInclude(idx)
          if (typeof outcome === "object") return outcome
          if (outcome === "full") break
          hi = idx
        }
        if (hi < lo) return { status: "blocked", reason: "unsupported_storage" }
      } else {
        cut = sequence === undefined ? -1 : rows.findIndex(row => Number(row.seq) === sequence)
        if (cut < 0) return { status: "blocked", reason: "conflict" }
        const anchorOutcome = await tryInclude(cut)
        if (typeof anchorOutcome === "object") return anchorOutcome
        if (anchorOutcome === "full") return { status: "blocked", reason: "unsupported_storage" }
        lo = cut
        hi = cut
        const expandOlder = async () => {
          for (let idx = cut - 1; idx >= 0; idx--) {
            const outcome = await tryInclude(idx)
            if (typeof outcome === "object") return outcome
            if (outcome === "full") break
            lo = idx
          }
          return null
        }
        const expandNewer = async () => {
          for (let idx = cut + 1; idx < rows.length; idx++) {
            const outcome = await tryInclude(idx)
            if (typeof outcome === "object") return outcome
            if (outcome === "full") break
            hi = idx
          }
          return null
        }
        if (target.kind === "before") {
          const err1 = await expandOlder()
          if (err1) return err1
          if (cut > 0 && lo === cut) return { status: "blocked", reason: "unsupported_storage" }
          const err2 = await expandNewer()
          if (err2) return err2
        } else if (target.kind === "after") {
          const err1 = await expandNewer()
          if (err1) return err1
          if (cut + 1 < rows.length && hi === cut) return { status: "blocked", reason: "unsupported_storage" }
          const err2 = await expandOlder()
          if (err2) return err2
        } else {
          const err1 = await expandNewer()
          if (err1) return err1
          const err2 = await expandOlder()
          if (err2) return err2
        }
      }
      // Trim one removable outer row away from the anchor/endpoint when priorTurnUsage
      // pushes total bytes slightly above windowBudget.
      const removeEdge = (side: "lo" | "hi") => {
        const dropIdx = side === "lo" ? lo : hi
        const dropped = projectedByIdx.get(dropIdx)!
        windowBytes -= dropped.bytes + (lo < hi ? 1 : 0)
        if (side === "lo") lo++
        else hi--
      }
      const trimOneForBudget = (): "lo" | "hi" | null => {
        if (target.kind === "latest") {
          if (lo < hi) { removeEdge("lo"); return "lo" }
        } else if (target.kind === "oldest") {
          if (hi > lo) { removeEdge("hi"); return "hi" }
        } else if (target.kind === "before") {
          if (hi > cut) { removeEdge("hi"); return "hi" }
          if (lo < cut - 1) { removeEdge("lo"); return "lo" }
        } else if (target.kind === "after") {
          if (lo < cut) { removeEdge("lo"); return "lo" }
          if (hi > cut + 1) { removeEdge("hi"); return "hi" }
        } else {
          if (lo < cut) { removeEdge("lo"); return "lo" }
          if (hi > cut) { removeEdge("hi"); return "hi" }
        }
        return null
      }
      const attachPriorUsage = (): { status: "blocked"; reason: "unsupported_storage" } | null => {
        while (true) {
          let trimmedLo = false
          let prevVisibleSeq: number | undefined
          for (let idx = lo; idx <= hi; idx++) {
            const row = rows[idx]!
            const rowSeq = Number(row.seq)
            if (boundarySeqs.has(rowSeq)) continue
            const entry = projectedByIdx.get(idx)!
            if (row.type === "assistant" && (prevVisibleSeq === undefined || rowSeq > prevVisibleSeq + 1)) {
              const priorTurnUsage = computePriorTurnUsage(db, storage.table, storage.split, where, params, prevVisibleSeq, rowSeq)
              if (priorTurnUsage) {
                const withUsage = { ...entry.base, priorTurnUsage }
                const updatedBytes = Math.max(entry.baseBytes, Buffer.byteLength(JSON.stringify(withUsage)))
                if (updatedBytes > MESSAGE_BYTES) {
                  return { status: "blocked", reason: "unsupported_storage" }
                }
                const delta = updatedBytes - entry.bytes
                if (delta !== 0) {
                  while (windowBytes + delta > windowBudget) {
                    const side = trimOneForBudget()
                    if (!side) return { status: "blocked", reason: "unsupported_storage" }
                    if (side === "lo") trimmedLo = true
                    if (idx < lo || idx > hi) break
                  }
                  if (idx < lo || idx > hi) {
                    if (trimmedLo) break
                    continue
                  }
                  windowBytes += delta
                  entry.bytes = updatedBytes
                }
                entry.message = withUsage
              }
            }
            prevVisibleSeq = rowSeq
          }
          if (!trimmedLo) return null
        }
      }
      const usageErr = attachPriorUsage()
      if (usageErr) return usageErr
      if (lo > 0) filteredHasOlder = true
      if (hi < rows.length - 1) filteredHasNewer = true
      rows = rows.slice(lo, hi + 1)
      for (let idx = 0; idx < rows.length; idx++) {
        messages.push(projectedByIdx.get(lo + idx)!.message)
      }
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
