import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import type { NavigationTarget } from "../navigation-contract"
import { USER_FILES_REFERENCE } from "../user-file-contract"
import { MESSAGE_BYTES, WINDOW_BYTES, YIELD_EVERY, type BlockedResult, type MessageStorage, type NavigationRow } from "./constants"
import type { RowProjector } from "./projection"
import { createPriorTurnUsageReader, startsUsageTurn } from "./usage"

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
  projector: RowProjector
  signal: AbortSignal
}): Promise<FilteredWindowResult> {
  const { db, storage, where, params, target, sequence, referenceFiles, rows, boundarySeqs, projector, signal } = input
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
  let turnStarted = performance.now()
  const tryInclude = async (idx: number): Promise<"included" | "full" | BlockedResult> => {
    signal.throwIfAborted()
    const projected = projector.project(rows[idx]!)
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
    if (projectedCount % YIELD_EVERY === 0 || performance.now() - turnStarted >= 8) {
      await yieldTurn(undefined, { signal })
      turnStarted = performance.now()
    }
    return "included"
  }
  const includeRange = async (
    startIdx: number,
    endIdx: number,
    step: 1 | -1,
    onIncluded: (idx: number) => void,
  ): Promise<"done" | "full" | BlockedResult> => {
    for (let idx = startIdx; step > 0 ? idx <= endIdx : idx >= endIdx; idx += step) {
      signal.throwIfAborted()
      if (projector.needsPrefetch(rows[idx]!)) {
        if (projectedCount > 0 && performance.now() - turnStarted >= 8) {
          await yieldTurn(undefined, { signal })
          turnStarted = performance.now()
        }
        projector.prefetchRange(idx, endIdx, step, Math.max(0, windowBudget - windowBytes))
      }
      const outcome = await tryInclude(idx)
      if (typeof outcome === "object") return outcome
      if (outcome === "full") {
        projector.clearPrefetch()
        return "full"
      }
      onIncluded(idx)
    }
    return "done"
  }
  let lo = 0
  let hi = -1
  let cut = -1
  if (target.kind === "latest") {
    lo = rows.length
    hi = rows.length - 1
    const outcome = await includeRange(rows.length - 1, 0, -1, idx => { lo = idx })
    if (typeof outcome === "object") return outcome
    if (lo > hi) return { status: "blocked", reason: "unsupported_storage" }
  } else if (target.kind === "oldest") {
    lo = 0
    hi = -1
    const outcome = await includeRange(0, rows.length - 1, 1, idx => { hi = idx })
    if (typeof outcome === "object") return outcome
    if (hi < lo) return { status: "blocked", reason: "unsupported_storage" }
  } else {
    cut = sequence === undefined ? -1 : rows.findIndex(row => Number(row.seq) === sequence)
    if (cut < 0) return { status: "blocked", reason: "conflict" }
    if (projector.needsPrefetch(rows[cut]!)) {
      const firstEnd = target.kind === "before" ? 0 : rows.length - 1
      const firstStep: 1 | -1 = target.kind === "before" ? -1 : 1
      projector.prefetchRange(cut, firstEnd, firstStep, Math.max(0, windowBudget - windowBytes))
    }
    const anchorOutcome = await tryInclude(cut)
    if (typeof anchorOutcome === "object") return anchorOutcome
    if (anchorOutcome === "full") {
      projector.clearPrefetch()
      return { status: "blocked", reason: "unsupported_storage" }
    }
    lo = cut
    hi = cut
    const expandOlder = () => includeRange(cut - 1, 0, -1, idx => { lo = idx })
    const expandNewer = () => includeRange(cut + 1, rows.length - 1, 1, idx => { hi = idx })
    if (target.kind === "before") {
      const err1 = await expandOlder()
      if (typeof err1 === "object") return err1
      if (cut > 0 && lo === cut) return { status: "blocked", reason: "unsupported_storage" }
      projector.clearPrefetch()
      const err2 = await expandNewer()
      if (typeof err2 === "object") return err2
    } else if (target.kind === "after") {
      const err1 = await expandNewer()
      if (typeof err1 === "object") return err1
      if (cut + 1 < rows.length && hi === cut) return { status: "blocked", reason: "unsupported_storage" }
      projector.clearPrefetch()
      const err2 = await expandOlder()
      if (typeof err2 === "object") return err2
    } else {
      const err1 = await expandNewer()
      if (typeof err1 === "object") return err1
      projector.clearPrefetch()
      const err2 = await expandOlder()
      if (typeof err2 === "object") return err2
    }
  }
  projector.clearPrefetch()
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
  const priorTurnUsage = createPriorTurnUsageReader(db, storage.table, where, params)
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
          const summary = await priorTurnUsage(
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
