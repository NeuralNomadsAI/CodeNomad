import type { DatabaseSync } from "node:sqlite"
import { projectStoredMedia } from "../media-blob"
import type { WindowFilter } from "../navigation-contract"
import { projectStoredUserFiles } from "../user-files"
import {
  FILTER_FETCH_BATCH,
  FILTER_FETCH_BATCH_BYTES,
  MESSAGE_BYTES,
  type BlockedResult,
  type MessageStorage,
  type NavigationRow,
} from "./constants"
import { stripHiddenAssistantParts } from "./filter"

export type ProjectedRow =
  | { status: "ok"; message: Record<string, unknown>; bytes: number }
  | BlockedResult

export type RowProjector = {
  project: (row: NavigationRow) => ProjectedRow
  needsPrefetch: (row: NavigationRow) => boolean
  prefetchRange: (startIdx: number, endIdx: number, step: 1 | -1, remainingBudget: number) => void
  clearPrefetch: () => void
}

export function createRowProjector(input: {
  db: DatabaseSync
  sessionID: string
  storage: MessageStorage
  rows: NavigationRow[]
  boundarySeqs: ReadonlySet<number>
  singlePass: boolean
  referenceFiles: boolean
  activeFilter: WindowFilter | undefined
  signal: AbortSignal
}): RowProjector {
  const { db, sessionID, storage, rows, boundarySeqs, singlePass, referenceFiles, activeFilter, signal } = input
  const includeWireMeta = Boolean(referenceFiles || activeFilter)
  const batchStmts = new Map<number, ReturnType<DatabaseSync["prepare"]>>()
  const getBatchStmt = (count: number) => {
    let stmt = batchStmts.get(count)
    if (!stmt) {
      const placeholders = Array(count).fill("?").join(",")
      stmt = db.prepare(`SELECT id,data FROM ${storage.table} WHERE session_id=? AND id IN (${placeholders})`)
      batchStmts.set(count, stmt)
    }
    return stmt
  }
  const fetchInto = (target: Map<string, unknown>, ids: string[]) => {
    if (ids.length === 0) return
    for (const id of ids) target.set(id, undefined)
    const batch = getBatchStmt(ids.length).all(sessionID, ...ids) as Array<{ id?: unknown; data?: unknown }>
    for (const item of batch) target.set(String(item.id), item.data)
  }
  // Unfiltered windows without `referenceFiles` already fetched `data` in the single initial pass.
  // Unfiltered `referenceFiles` windows already passed MESSAGE_BYTES/WINDOW_BYTES checks for `rows`
  // (<= 200 rows); fetch only non-user row IDs in one primary-key batch query.
  let prefetchedData: Map<string, unknown> | undefined
  if (!activeFilter && !singlePass && rows.length > 0) {
    const fetchIds = rows
      .filter(row => !boundarySeqs.has(Number(row.seq)) && !(referenceFiles && row.type === "user"))
      .map(row => String(row.id))
    prefetchedData = new Map()
    fetchInto(prefetchedData, fetchIds)
  }
  let singleRead: ReturnType<DatabaseSync["prepare"]> | undefined
  const getSingleRead = () => (singleRead ??= db.prepare(`SELECT data FROM ${storage.table} WHERE session_id=? AND id=?`))
  const readBoundaryTime = boundarySeqs.size > 0
    ? db.prepare("SELECT json_extract(data,'$.time.created') AS created FROM session_message WHERE session_id=? AND id=?")
    : undefined

  const isFetchable = (row: NavigationRow) =>
    !boundarySeqs.has(Number(row.seq)) && !(referenceFiles && row.type === "user")

  const needsPrefetch = (row: NavigationRow): boolean => {
    if (singlePass || !isFetchable(row)) return false
    const rowBytes = Number(row.bytes)
    if (!Number.isFinite(rowBytes) || rowBytes < 0 || rowBytes > MESSAGE_BYTES) return false
    return !prefetchedData?.has(String(row.id))
  }

  const prefetchRange = (startIdx: number, endIdx: number, step: 1 | -1, remainingBudget: number) => {
    if (singlePass) return
    if (!prefetchedData) prefetchedData = new Map()
    prefetchedData.clear()
    const batchBudget = Math.min(Math.max(0, remainingBudget), FILTER_FETCH_BATCH_BYTES)
    const batchIds: string[] = []
    let batchBytes = 0
    for (let idx = startIdx; step > 0 ? idx <= endIdx : idx >= endIdx; idx += step) {
      const row = rows[idx]!
      if (!isFetchable(row)) continue
      const rowBytes = Number(row.bytes)
      if (!Number.isFinite(rowBytes) || rowBytes < 0 || rowBytes > MESSAGE_BYTES) break
      if (batchIds.length > 0 && (batchIds.length >= FILTER_FETCH_BATCH || batchBytes + rowBytes > batchBudget)) break
      batchIds.push(String(row.id))
      batchBytes += rowBytes
    }
    fetchInto(prefetchedData, batchIds)
  }

  const clearPrefetch = () => {
    prefetchedData?.clear()
  }

  const project = (row: NavigationRow): ProjectedRow => {
    const id = String(row.id)
    if (boundarySeqs.has(Number(row.seq))) {
      const meta = readBoundaryTime!.get(sessionID, id) as { created?: unknown } | undefined
      if (!meta) return { status: "blocked", reason: "conflict" }
      const created = typeof meta.created === "number" && Number.isFinite(meta.created) ? meta.created : 0
      const message: Record<string, unknown> = {
        id,
        type: "idle",
        time: { created },
      }
      return { status: "ok", message, bytes: Buffer.byteLength(JSON.stringify(message)) }
    }
    if (referenceFiles && row.type === "user") {
      const projection = projectStoredUserFiles(db, sessionID, id, MESSAGE_BYTES, signal)
      if (!projection) return { status: "blocked", reason: "unsupported_storage" }
      const message = { ...projection, id, type: row.type }
      const bytes = Buffer.byteLength(JSON.stringify(message))
      if (bytes > MESSAGE_BYTES) return { status: "blocked", reason: "unsupported_storage" }
      return { status: "ok", message, bytes }
    }
    const storedBytes = Number(row.bytes)
    if (!Number.isFinite(storedBytes) || storedBytes < 0 || storedBytes > MESSAGE_BYTES) {
      return { status: "blocked", reason: "unsupported_storage" }
    }
    let rawData: unknown
    if (singlePass) {
      rawData = row.data
    } else if (prefetchedData?.has(id)) {
      rawData = prefetchedData.get(id)
      prefetchedData.delete(id)
    } else {
      rawData = getSingleRead().get(sessionID, id)?.data
    }
    if (typeof rawData !== "string") return { status: "blocked", reason: "conflict" }
    const parsed = JSON.parse(rawData) as Record<string, unknown>
    delete parsed.priorGapUsage
    delete parsed.priorGapAfter
    const prepared = row.type === "assistant"
      ? stripHiddenAssistantParts(parsed, activeFilter)
      : parsed
    // Attach wire `id`/`type` before `projectStoredMedia` when exact wire sizing is needed so
    // `projectStoredMedia`'s single JSON.stringify measures the final object when no media refs expand.
    const targetData = includeWireMeta
      ? { ...prepared, id, type: row.type }
      : prepared
    const measuredBytes = prepared === parsed ? storedBytes : 0
    const projection = projectStoredMedia(db, targetData, measuredBytes, MESSAGE_BYTES)
    if (projection.status !== "ok") return { status: "blocked", reason: "unsupported_storage" }
    const message = includeWireMeta
      ? projection.data as Record<string, unknown>
      : { ...(projection.data as Record<string, unknown>), id, type: row.type }
    const bytes = includeWireMeta && projection.data !== targetData
      ? Math.max(projection.bytes, Buffer.byteLength(JSON.stringify(message)))
      : projection.bytes
    if (bytes > MESSAGE_BYTES) return { status: "blocked", reason: "unsupported_storage" }
    return { status: "ok", message, bytes }
  }

  return { project, needsPrefetch, prefetchRange, clearPrefetch }
}
