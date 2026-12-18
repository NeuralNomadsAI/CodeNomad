import type { DatabaseSync } from "node:sqlite"
import { projectStoredMedia } from "../media-blob"
import type { WindowFilter } from "../navigation-contract"
import { projectStoredUserFiles } from "../user-files"
import { MESSAGE_BYTES, type BlockedResult, type MessageStorage, type NavigationRow } from "./constants"
import { stripHiddenAssistantParts } from "./filter"

export type ProjectedRow =
  | { status: "ok"; message: Record<string, unknown>; bytes: number }
  | BlockedResult

export type RowProjector = (row: NavigationRow) => ProjectedRow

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
      ).all(sessionID, ...fetchIds) as Array<{ id?: unknown; data?: unknown }>
      for (const item of batch) prefetchedData.set(String(item.id), item.data)
    }
  }
  const read = singlePass || prefetchedData ? undefined : db.prepare(`SELECT data FROM ${storage.table} WHERE session_id=? AND id=?`)
  const readBoundaryTime = boundarySeqs.size > 0
    ? db.prepare("SELECT json_extract(data,'$.time.created') AS created FROM session_message WHERE session_id=? AND id=?")
    : undefined
  return (row: NavigationRow): ProjectedRow => {
    if (boundarySeqs.has(Number(row.seq))) {
      const meta = readBoundaryTime!.get(sessionID, String(row.id)) as { created?: unknown } | undefined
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
      const projection = projectStoredUserFiles(db, sessionID, String(row.id), MESSAGE_BYTES, signal)
      if (!projection) return { status: "blocked", reason: "unsupported_storage" }
      data = projection
    } else {
      const rawData = singlePass
        ? row.data
        : prefetchedData
          ? prefetchedData.get(String(row.id))
          : read!.get(sessionID, String(row.id))?.data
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
}
