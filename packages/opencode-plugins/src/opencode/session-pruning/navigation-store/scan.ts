import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import type { NavigationTarget, WindowFilter } from "../navigation-contract"
import { USER_WINDOW_INPUT } from "../user-files"
import {
  FILTER_MAX_SCAN,
  FILTER_SCAN_BATCH,
  MESSAGE_BYTES,
  PAGE_SIZE,
  WINDOW_BYTES,
  type BlockedResult,
  type MessageStorage,
  type NavigationRow,
} from "./constants"
import { buildKeepSql } from "./filter"

export type WindowSelection = {
  status: "ok"
  rows: NavigationRow[]
  boundarySeqs: Set<number>
  filteredHasOlder: boolean | undefined
  filteredHasNewer: boolean | undefined
}

export async function selectWindowRows(input: {
  db: DatabaseSync
  sessionID: string
  storage: MessageStorage
  where: string
  params: SQLInputValue[]
  target: NavigationTarget
  sequence: number | undefined
  singlePass: boolean
  referenceFiles: boolean
  activeFilter: WindowFilter | undefined
  signal: AbortSignal
}): Promise<WindowSelection | BlockedResult> {
  const { db, sessionID, storage, where, params, target, sequence, singlePass, referenceFiles, activeFilter, signal } = input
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
    const collected: NavigationRow[] = []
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
  let rows: NavigationRow[]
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
    const scanBytesExpr = storage.split ? "octet_length(data)" : storage.bytes()
    const scanFiltered = async (
      startSeq: number | undefined,
      inclusive: boolean,
      ascending: boolean,
      limit: number,
      mustIncludeSeq?: number,
    ): Promise<{ rows: NavigationRow[]; hasMore: boolean; lastRow?: NavigationRow }> => {
      const kept: NavigationRow[] = []
      let cursor = startSeq
      let lastRow: NavigationRow | undefined
      let firstBatch = true
      let scanned = 0
      const dir = ascending ? "ASC" : "DESC"
      const nextOp = ascending ? ">" : "<"
      const prepareBatch = (clause: string) => db.prepare(
        `SELECT id,type,seq,${scanBytesExpr} AS bytes,${keepSql} AS keep FROM ${scanTable} WHERE ${where} ${clause} ORDER BY seq ${dir} LIMIT ?`,
      )
      let nextStmt: ReturnType<DatabaseSync["prepare"]> | undefined
      while (scanned < FILTER_MAX_SCAN) {
        signal.throwIfAborted()
        let stmt: ReturnType<DatabaseSync["prepare"]>
        const args: SQLInputValue[] = []
        if (cursor === undefined) {
          stmt = prepareBatch("")
        } else if (firstBatch && inclusive) {
          stmt = prepareBatch(`AND seq ${ascending ? ">=" : "<="} ?`)
          args.push(cursor)
        } else {
          stmt = (nextStmt ??= prepareBatch(`AND seq ${nextOp} ?`))
          args.push(cursor)
        }
        firstBatch = false
        let batchCount = 0
        for (const row of stmt.iterate(...params, ...args, FILTER_SCAN_BATCH)) {
          batchCount++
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
        if (batchCount < FILTER_SCAN_BATCH) return { rows: kept, hasMore: false, lastRow }
        await yieldTurn(undefined, { signal })
      }
      const extra = cursor !== undefined && db.prepare(
        `SELECT 1 FROM session_message WHERE ${where} AND seq ${nextOp} ? LIMIT 1`,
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
      ).all(sessionID, ...rows.map(row => String(row.id))) as Array<{ id?: unknown; bytes?: unknown }>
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
  return { status: "ok", rows, boundarySeqs, filteredHasOlder, filteredHasNewer }
}
