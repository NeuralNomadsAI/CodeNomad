import type { DatabaseSync, SQLInputValue } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { BEFORE_REVERT, ownedSession } from "./navigation-scope"
import { messageStorage } from "./message-storage"
import type { HistoryScope } from "./history-store"
import { navigationWindowResultSchema, type NavigationTarget, type NavigationWindowResult, type WindowFilter } from "./navigation-contract"
import { USER_FILES_REFERENCE } from "./user-file-contract"
import { MESSAGE_BYTES, WINDOW_BYTES, YIELD_EVERY } from "./navigation-store/constants"
import { selectWindowRows } from "./navigation-store/scan"
import { createRowProjector } from "./navigation-store/projection"
import { assembleFilteredWindow } from "./navigation-store/filtered-window"
export { readSessionOutline } from "./outline-index"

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
    const selected = await selectWindowRows({
      db,
      sessionID: scope.sessionID!,
      storage,
      where,
      params,
      target,
      sequence,
      singlePass,
      referenceFiles,
      activeFilter,
      signal,
    })
    if (selected.status !== "ok") return selected
    let { rows, filteredHasOlder, filteredHasNewer } = selected
    const { boundarySeqs } = selected
    const ordinary = referenceFiles
      ? rows.filter(row => row.type !== "user" && !boundarySeqs.has(Number(row.seq)))
      : rows.filter(row => !boundarySeqs.has(Number(row.seq)))
    if (ordinary.some(row => Number(row.bytes) > MESSAGE_BYTES)
      || (!activeFilter && ordinary.reduce((n, row) => n + Number(row.bytes), 0) > WINDOW_BYTES)) {
      return { status: "blocked", reason: "unsupported_storage" }
    }
    let messages: Array<Record<string, unknown>> = []
    const projector = createRowProjector({
      db,
      sessionID: scope.sessionID!,
      storage,
      rows,
      boundarySeqs,
      singlePass,
      referenceFiles,
      activeFilter,
      signal,
    })
    if (!activeFilter) {
      let windowBytes = 0
      for (let idx = 0; idx < rows.length; idx++) {
        const row = rows[idx]!
        signal.throwIfAborted()
        const projected = projector.project(row)
        if (projected.status !== "ok") return projected
        if ((windowBytes += projected.bytes) > WINDOW_BYTES) return { status: "blocked", reason: "unsupported_storage" }
        messages.push(projected.message)
        if (messages.length % YIELD_EVERY === 0) await yieldTurn(undefined, { signal })
      }
    } else if (rows.length > 0) {
      const assembled = await assembleFilteredWindow({
        db,
        storage,
        where,
        params,
        target,
        sequence,
        referenceFiles,
        rows,
        boundarySeqs,
        filteredHasOlder,
        filteredHasNewer,
        projector,
        signal,
      })
      if (assembled.status !== "ok") return assembled
      rows = assembled.rows
      filteredHasOlder = assembled.filteredHasOlder
      filteredHasNewer = assembled.filteredHasNewer
      messages = assembled.messages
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
