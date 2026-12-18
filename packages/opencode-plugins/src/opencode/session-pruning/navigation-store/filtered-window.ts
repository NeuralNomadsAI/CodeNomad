import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import type { NavigationTarget } from "../navigation-contract"
import { USER_FILES_REFERENCE } from "../user-file-contract"
import { MESSAGE_BYTES, WINDOW_BYTES, YIELD_EVERY, type BlockedResult, type MessageStorage, type NavigationRow } from "./constants"
import type { RowProjector } from "./projection"
import { computePriorTurnUsage, startsUsageTurn } from "./usage"

export type FilteredWindowResult =
  | {
      status: "ok"
      rows: NavigationRow[]
      messages: Array<Record<string, unknown>>
      filteredHasOlder: boolean | undefined
      filteredHasNewer: boolean | undefined
    }
  | BlockedResult

export async function assembleFilteredWindow(input: {
  db: DatabaseSync
  storage: MessageStorage
  where: string
  params: SQLInputValue[]
  target: NavigationTarget
  sequence: number | undefined
  referenceFiles: boolean
  rows: NavigationRow[]
  boundarySeqs: ReadonlySet<number>
  filteredHasOlder: boolean | undefined
  filteredHasNewer: boolean | undefined
  projectRow: RowProjector
  signal: AbortSignal
}): Promise<FilteredWindowResult> {
  const { db, storage, where, params, target, sequence, referenceFiles, rows, boundarySeqs, projectRow, signal } = input
  let { filteredHasOlder, filteredHasNewer } = input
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
  let windowBytes = 0
  let projectedCount = 0
  const tryInclude = async (idx: number): Promise<"included" | "full" | BlockedResult> => {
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
  const slicedRows = rows.slice(lo, hi + 1)
  const messages: Array<Record<string, unknown>> = []
  for (let idx = 0; idx < slicedRows.length; idx++) {
    messages.push(projectedByIdx.get(lo + idx)!.message)
  }
  return { status: "ok", rows: slicedRows, messages, filteredHasOlder, filteredHasNewer }
}
