import type { DatabaseSync } from "node:sqlite"
import { storageDirectory } from "./storage-path"
import type { HistoryScope } from "./history-store"

/** SQL condition, with the undo boundary's message ID as its one parameter, keeping what a staged
 * undo leaves: the messages before the boundary in session order, as OpenCode commits it. IDs do
 * not follow that order (queued prompts, client-made IDs). A boundary row already gone hides nothing;
 * message IDs are the table's primary key, so the boundary cannot match another session's row. */
export const BEFORE_REVERT = " AND seq <= coalesce((SELECT revert_at.seq - 1 FROM session_message revert_at WHERE revert_at.id=?), 9223372036854775807)"

/** Joined-table variant of BEFORE_REVERT for search queries joining session_message m with session_v2 s. */
export const BEFORE_SESSION_REVERT = " AND (s.revert IS NULL OR json_valid(s.revert)=0 OR json_type(s.revert,'$.messageID')!='text'"
  + " OR m.seq <= coalesce((SELECT revert_at.seq - 1 FROM session_message revert_at WHERE revert_at.id=json_extract(s.revert,'$.messageID') AND revert_at.session_id=s.id), 9223372036854775807))"

export function hasRevertSeq(db: DatabaseSync) {
  return db.prepare("PRAGMA table_info(session_v2)").all().some(column => column.name === "revert")
    && db.prepare("PRAGMA table_info(session_message)").all().some(column => column.name === "seq")
}

export function ownedSession(db: DatabaseSync, scope: HistoryScope) {
  const session = db.prepare("SELECT revert FROM session_v2 WHERE id=? AND directory=? AND project_id=? AND workspace_id IS ?")
    .get(scope.sessionID!, storageDirectory(scope.directory), scope.projectID!, scope.workspaceID ?? null)
  if (!session) throw new Error("Session location changed")
  const revert = typeof session.revert === "string" ? JSON.parse(session.revert) : undefined
  return typeof revert?.messageID === "string" ? revert.messageID as string : undefined
}
