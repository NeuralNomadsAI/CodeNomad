import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { BEFORE_REVERT, ownedSession } from "./navigation-scope"
import { projectStoredMedia } from "./media-blob"
import { messageStorage } from "./message-storage"
import { activeAssistantSQL, markerRuns, nonBlankTextSQL, ordinaryTextSQL } from "./outline-layout"
import type { HistoryScope } from "./history-store"
import { MESSAGE_DISPLAY_LIMIT, MESSAGE_DISPLAY_TAIL, navigationWindowResultSchema, WINDOW_FILTER_TOOLS, type NavigationTarget, type NavigationWindowResult, type WindowFilter } from "./navigation-contract"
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
  const visibleText = nonBlankTextSQL(jsonCol)
  const visibleParts: string[] = [
    `(${typeExpr}='text' AND ${ordinaryTextSQL(jsonCol)} AND ${visibleText})`,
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
  const inlineKeep = `EXISTS (SELECT 1 FROM json_each(data,'$.content') WHERE type='object' AND (${inlineParts.join(" OR ")}))`
  const assistantKeep = `${activeAssistantSQL("data")} OR coalesce(json_type(data,'$.error'),'null')<>'null' OR ` + (split
    ? `EXISTS (SELECT 1 FROM session_part p WHERE p.message_id=session_message.id AND p.session_id=session_message.session_id AND (${buildVisiblePartPredicates(filter, "p.data", "p.type").join(" OR ")})) OR (coalesce(json_array_length(data,'$.content'),0)>0 AND ${inlineKeep})`
    : inlineKeep)
  return `CASE
    WHEN type IN ('user','compaction','shell') THEN 1
    WHEN type='system' THEN ${filter.hideSystem ? 0 : 1}
    WHEN type='synthetic' THEN ${hideTask ? 0 : 1}
    WHEN type='idle' THEN CASE WHEN coalesce(json_type(data,'$.error'),'null')<>'null' THEN 1 ELSE 0 END
    WHEN type='assistant' THEN CASE WHEN ${assistantKeep} THEN 1 ELSE 0 END
    ELSE 0
  END`
}

function isNonBlankText(value: unknown): value is string {
  return typeof value === "string" && /\P{White_Space}/u.test(value)
}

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

function startsUsageTurn(type: unknown): boolean {
  return type === "user" || type === "shell"
}

async function computePriorTurnUsage(
  db: DatabaseSync,
  table: string,
  where: string,
  params: SQLInputValue[],
  afterSeq: number | undefined,
  beforeSeq: number,
  signal: AbortSignal,
  joinAt?: { id: string; seq: number },
): Promise<Record<string, unknown> | undefined> {
  const gapClause = afterSeq === undefined ? "AND seq < ?" : "AND seq > ? AND seq < ?"
  const gapArgs = afterSeq === undefined ? params : [...params, afterSeq]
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
  const skipped = db.prepare(`SELECT seq,type, CASE WHEN type='assistant' THEN (
    WITH message(data) AS MATERIALIZED (SELECT candidate.${split ? "codenomad_envelope" : "data"})
    SELECT CASE WHEN NOT json_valid(data) THEN NULL WHEN json_type(data,'$.content')='array' THEN json_object(
      'invalid',json_type(data,'$.tokens')<>'object' OR json_type(data,'$.cost') NOT IN ('integer','real'),
      'tokens',json_extract(data,'$.tokens'), 'cost',json_extract(data,'$.cost'),
      'text',${nonBlankTextSQL("data", true)},
      'kind',(${kind})
    ) END FROM message
  ) END AS usage FROM ${table} candidate WHERE ${where} ${gapClause} ORDER BY seq DESC LIMIT ${FILTER_MAX_SCAN}`)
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
      const older = db.prepare(`SELECT type FROM session_message WHERE ${where} ${gapClause} ORDER BY seq DESC LIMIT 1`)
        .get(...gapArgs, row.seq)
      if (older && !startsUsageTurn(older.type)) return gap
    }
  }
  if (joinAt && joinAt.seq === afterSeq) return { priorGapAfter: joinAt.id, priorGapUsage: totals() }
  if (!acc.any) return gap
  return { priorTurnUsage: totals(), ...(afterSeq === undefined ? { priorTurnComplete: true, ...gap } : {}) }
}

// The outline counts tools and reasoning before the window applies user filters.
// Locate its tail in native coordinates, excluding non-display and suppressed text.
function outlineTail(parts: unknown[]): number | undefined {
  if (parts.length <= MESSAGE_DISPLAY_LIMIT) return
  let count = 0, tail = 0
  for (let i = parts.length - 1; i >= 0; i--) {
    const part = parts[i] as Record<string, unknown> | null
    if (part?.type !== "tool" && part?.type !== "reasoning"
      && !(part?.type === "text" && typeof part.text === "string" && !part.synthetic && !part.ignored)) continue
    if (++count === MESSAGE_DISPLAY_TAIL) tail = i
    if (count > MESSAGE_DISPLAY_LIMIT) return tail
  }
}

function stripHiddenAssistantParts(data: Record<string, unknown>, filter?: WindowFilter): Record<string, unknown> {
  // Only this projection can attest to a hidden suffix.
  delete data.hiddenTechnicalAfter
  delete data.separatedAnswer
  delete data.priorTurnComplete
  delete data.continuationPartIndex
  const time = data.time as Record<string, unknown> | undefined
  if (time?.completed == null || !Array.isArray(data.content)) return data
  if (!filter && !data.content.some(part => part?.type === "text" && (part.synthetic || part.ignored))) return data
  let stripped = false
  let answered = false
  let separated = false
  let displayParts = 0
  let hiddenTechnicalAfter: number | undefined
  let tail = filter && outlineTail(data.content)
  const advance = markerRuns()
  const kept: unknown[] = []
  for (let i = 0; i < data.content.length; i++) {
    const item = data.content[i]
    if (item && typeof item === "object") {
      const part = item as Record<string, unknown>
      if (part.type === "text" || part.type === "reasoning") {
        const text = part.type === "text"
        if (text && (part.synthetic || part.ignored)) {
          stripped = true
          continue
        }
        const value = part.text
        const visible = isNonBlankText(value)
        const run = visible ? advance(text ? "T" : "R") : undefined
        if (tail !== undefined && i >= tail && run) {
          if (!run.starts && (text || !filter?.hideReasoning)) data.continuationPartIndex = i
          tail = undefined
        }
        // U+FEFF has a visual marker but doesn't end a response for usage.
        if (text && visible && /[^\p{White_Space}\ufeff]/u.test(value)) {
          if (separated) data.separatedAnswer = true
          answered = true
          hiddenTechnicalAfter = undefined
        }
        if (!text && filter?.hideReasoning) {
          if (run) {
            separated ||= answered
            hiddenTechnicalAfter = displayParts
          }
          // Empty reasoning counts only if the entire step can be traversed.
          else if (!answered) hiddenTechnicalAfter ??= 0
          stripped = true
          continue
        }
        if (!text || typeof value === "string") displayParts++
        const field = text ? "textRunOrdinal" : "reasoningRunOrdinal"
        kept.push(!stripped ? part : run ? { ...part, partIndex: i, [field]: run.ordinal } : { ...part, partIndex: i })
        continue
      }
      if (part.type === "tool") {
        if (tail !== undefined && i >= tail) tail = undefined
        const toolOrd = advance("X")!.ordinal
        const status = (part.state as Record<string, unknown> | undefined)?.status
        const active = status == null || status === "pending" || status === "running" || status === "streaming"
        if (filter && !active && isToolHidden(part.name ?? part.tool, filter)) {
          separated ||= answered
          hiddenTechnicalAfter = displayParts
          stripped = true
          continue
        }
        displayParts++
        kept.push(stripped ? { ...part, partIndex: i, toolOrdinal: toolOrd } : part)
        continue
      }
      if (part.type === "file" && typeof part.name === "string" && part.name.length) {
        answered = true
        hiddenTechnicalAfter = undefined
      }
      kept.push(stripped ? { ...part, partIndex: i } : part)
    } else {
      kept.push(item)
    }
  }
  if (!stripped) {
    delete data.continuationPartIndex
    return data
  }
  return hiddenTechnicalAfter === undefined
    ? { ...data, content: kept }
    : { ...data, content: kept, hiddenTechnicalAfter }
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
        delete parsed.priorGapUsage
        delete parsed.priorGapAfter
        const prepared = row.type === "assistant"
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
      const attachPriorUsage = async (): Promise<{ status: "blocked"; reason: "unsupported_storage" } | null> => {
        while (true) {
          let recomputeEdges = false
          let previous: { id: string; seq: number } | undefined
          for (let idx = lo; idx <= hi; idx++) {
            const row = rows[idx]!
            const rowSeq = Number(row.seq)
            if (boundarySeqs.has(rowSeq)) continue
            const entry = projectedByIdx.get(idx)!
            const cursor = target.kind === "after" && idx > cut && !previous
              ? { id: target.messageID, seq: sequence! } : undefined
            const assistant = row.type === "assistant"
            const boundary = startsUsageTurn(row.type)
            // End an unfinished interval on the outgoing cursor. A later page
            // can then complete it without guessing which assistant was retained.
            const trailing = idx === hi && !assistant && !boundary && (filteredHasNewer || hi < rows.length - 1)
              ? previous ?? cursor : undefined
            if (trailing || (assistant && (!previous || rowSeq > previous.seq + 1))) {
              const summary = await computePriorTurnUsage(db, storage.table, where, params,
                (trailing ?? previous)?.seq, rowSeq, signal, trailing ?? cursor)
              if (summary) {
                const withUsage = { ...entry.base, ...summary }
                const updatedBytes = Math.max(entry.baseBytes, Buffer.byteLength(JSON.stringify(withUsage)))
                if (updatedBytes > MESSAGE_BYTES) {
                  return { status: "blocked", reason: "unsupported_storage" }
                }
                const delta = updatedBytes - entry.bytes
                if (delta !== 0) {
                  while (windowBytes + delta > windowBudget) {
                    const side = trimOneForBudget()
                    if (!side) return { status: "blocked", reason: "unsupported_storage" }
                    if (side === "lo" || idx > hi) recomputeEdges = true
                    if (idx < lo || idx > hi) break
                  }
                  if (idx < lo || idx > hi) break
                  windowBytes += delta
                  entry.bytes = updatedBytes
                }
                entry.message = withUsage
              } else if (entry.message !== entry.base) {
                // Trimming the previous visible row can widen the gap to an unreadable step.
                windowBytes -= entry.bytes - entry.baseBytes
                entry.bytes = entry.baseBytes
                entry.message = entry.base
              }
            }
            // Notices keep the interval open until an assistant or turn boundary.
            if (assistant || boundary) previous = { id: String(row.id), seq: rowSeq }
          }
          if (!recomputeEdges) return null
        }
      }
      const usageErr = await attachPriorUsage()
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
