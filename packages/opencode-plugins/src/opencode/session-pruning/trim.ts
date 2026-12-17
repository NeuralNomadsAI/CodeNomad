import { createHash } from "node:crypto"
import type { DatabaseSync } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { Schema } from "effect"
import { contractSchema, hex64, nonNegativeInt, positiveInt, strRange, type ContractOutput } from "../../schema-contract"
import { pruningBlockedSchema, type PruneResult } from "./contract"
import { HISTORY_SLICE_MS } from "./history-content"
import { reclaimReleasedMedia, releaseTrimmedMedia } from "./media-blob"
import { messageStorage } from "./message-storage"
import { ownedSession } from "./navigation-scope"
import type { HistoryScope } from "./history-store"

const id = strRange(1, 256)
export const trimPreviewInput = contractSchema(Schema.Struct({ sessionID: id }))
export const trimPreviewResult = contractSchema(Schema.Union([
  Schema.Struct({ status: Schema.Literal("preview"), revision: hex64, count: nonNegativeInt, keepID: Schema.NullOr(id) }),
  pruningBlockedSchema.schema,
]))
export const trimInput = contractSchema(Schema.Struct({
  sessionID: id, revision: hex64, count: positiveInt, keepID: id,
}))
export type TrimRequest = ContractOutput<typeof trimInput>

const KEEP_BYTES = 64 * 1024 * 1024
const MAX_ROW_BYTES = 512 * 1024 * 1024

// OpenCode renders the epoch baseline plus these chronological changes. Older
// epochs have already folded their notices into the current baseline.
function protectedMessages(db: DatabaseSync, lastIdle: number) {
  const state = db.prepare("SELECT 1 FROM sqlite_schema WHERE name='instruction_state' AND type='table'").get()
  const epoch = state ? "coalesce((SELECT i.epoch_start FROM instruction_state i WHERE i.session_id=session_message.session_id),0)" : "0"
  return `CASE WHEN type='system' AND seq>=${epoch} THEN json_extract(data,'$.metadata.notice') IS 'instructions'
    WHEN type='shell' THEN json_extract(data,'$.time.completed') IS NULL OR json_extract(data,'$.status') IS 'running'
    WHEN type='idle' THEN seq=${lastIdle}
    ELSE 0 END`
}

// Hash exact stored bodies, including split parts. Keep the whole turn crossing
// the threshold and any earlier turns needed by retained compactions.
function* snapshot(db: DatabaseSync, sessionID: string) {
  const split = messageStorage(db).split
  const body = `CASE WHEN typeof(data)='text' AND octet_length(data)<=${MAX_ROW_BYTES} THEN CAST(data AS BLOB) END`
  const parts = split && db.prepare(`SELECT session_id,ordinal,type,call_id,${body} AS body
    FROM session_part WHERE message_id=? ORDER BY ordinal`)
  // OpenCode's session/diff.ts groups steered prompts until idle. A fork can
  // stop before its first idle, so only markerless originals use legacy turns.
  const lastIdle = db.prepare("SELECT max(seq) AS last FROM session_message WHERE session_id=? AND type='idle'").get(sessionID)?.last ?? -1
  if (typeof lastIdle !== "number" || !Number.isSafeInteger(lastIdle)) throw new Error("Invalid idle sequence")
  const grouped = lastIdle >= 0 || (db.prepare("PRAGMA table_info(session_v2)").all().some(c => c.name === "fork_session_id")
    && db.prepare("SELECT fork_session_id FROM session_v2 WHERE id=?").get(sessionID)?.fork_session_id != null)
  const protect = protectedMessages(db, lastIdle)
  const openingRow = db.prepare(`SELECT min(seq) AS first FROM session_message
    WHERE session_id=? AND seq>coalesce((
      SELECT max(seq) FROM session_message WHERE session_id=? AND type='idle' AND seq<?
    ),-1)`)
  const rows = db.prepare(`SELECT id,seq,type,${body} AS body,${protect} AS protected,
    CASE WHEN type='compaction' AND json_extract(data,'$.status')='completed' THEN
      (SELECT anchor.seq FROM session_message anchor WHERE anchor.session_id=session_message.session_id
        AND anchor.id=json_extract(session_message.data,'$.metadata.keepID')) END AS anchor
    FROM session_message
    WHERE session_id=? ORDER BY seq DESC`)
  const hash = createHash("sha256").update(JSON.stringify([sessionID, KEEP_BYTES]))
  let bytes = 0, count = 0, markers = 0, previous = Infinity
  let required = Infinity
  let boundary: { keepID: string; seq: number; retained: typeof hash } | undefined
  let protectedRow = false
  function append(body: unknown, fields: unknown[], marker = false) {
    if (!(body instanceof Uint8Array)) throw new Error("Unsupported cleanup snapshot")
    // Only the retained suffix needs a size. Older rows still feed the exact digest.
    if (!marker && bytes < KEEP_BYTES) bytes += body.byteLength
    const header = JSON.stringify([...fields, body.byteLength])
    hash.update(header).update(body)
    if (protectedRow) boundary?.retained.update(header).update(body)
  }
  for (const row of rows.iterate(sessionID)) {
    const seq = row.seq
    if (typeof row.id !== "string" || typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0 || seq >= previous)
      throw new Error("Invalid transcript order")
    previous = seq
    // A summary reconstructs recent text from keepID through the summary.
    // Following anchors while walking backwards also covers nested windows.
    if (!boundary && row.anchor !== null) required = Math.min(required, Number(row.anchor))
    protectedRow = Boolean(row.protected)
    if (boundary && !protectedRow) {
      if (row.type === "idle") markers++
      else count++
    }
    append(row.body, ["message", row.id, seq, row.type], row.type === "idle")
    if (parts) for (const part of parts.iterate(row.id)) {
      if (part.session_id !== sessionID) throw new Error("Invalid part owner")
      append(part.body, ["part", part.ordinal, part.type, part.call_id])
      yield
    }
    if (!boundary && bytes >= KEEP_BYTES && seq <= required && (grouped || row.type === "user")) {
      // The first input after idle can be synthetic, followed by user steering.
      if (grouped) required = Number(openingRow.get(sessionID, sessionID, seq)?.first)
      if (!grouped || seq === required) boundary = { keepID: row.id, seq, retained: hash.copy() }
    }
    yield
  }
  return { revision: hash.digest("hex"), count, markers, boundary, protect }
}

export async function previewTrim(db: DatabaseSync, scope: HistoryScope, signal: AbortSignal) {
  db.exec("BEGIN")
  try {
    ownedSession(db, scope)
    const scan = snapshot(db, scope.sessionID!)
    let start = performance.now()
    for (;;) {
      const step = scan.next()
      if (step.done) {
        const { revision, count, boundary } = step.value
        return { status: "preview" as const, revision, count, keepID: count && boundary ? boundary.keepID : null }
      }
      if (performance.now() - start >= HISTORY_SLICE_MS) {
        await yieldTurn(undefined, { signal })
        start = performance.now()
      }
    }
  } finally { db.exec("ROLLBACK") }
}

// Only audited cascades may follow message, media or asset deletions.
function checkCascades(db: DatabaseSync) {
  const incoming = db.prepare(`SELECT s.name, f."table" AS target, f."from" AS source, f."to" AS dest, f.on_delete
    FROM sqlite_schema s, pragma_foreign_key_list(s.name) f WHERE s.type='table'
    AND lower(f."table") IN ('session_message','blob_ref','blob','blob_ref_v2','blob_v2','session_asset')`).all()
  let cascade = false
  for (const fk of incoming) {
    if (fk.target === "session_message" && fk.name === "session_part" && fk.source === "message_id"
      && fk.dest === "id" && fk.on_delete === "CASCADE") cascade = true
    else if (fk.target === "blob" && fk.name === "blob_ref" && fk.source === "hash" && fk.dest === "hash") continue
    else if (fk.target === "blob_v2" && fk.name === "blob_ref_v2" && fk.source === "blob_id" && fk.dest === "id") continue
    else if (fk.target === "blob_v2" && fk.name === "session_asset" && fk.source === "blob_id" && fk.dest === "id"
      && fk.on_delete === "SET NULL") continue
    else throw new Error("Unsupported history cascade")
  }
  if (messageStorage(db).split && (!cascade || db.prepare("PRAGMA foreign_keys").get()?.foreign_keys !== 1))
    throw new Error("Missing part cascade")
}

function releaseSessionAssets(db: DatabaseSync, sessionID: string, before: number, predicate: string) {
  if (!db.prepare("SELECT 1 FROM sqlite_schema WHERE name='session_asset' AND type='table'").get()) return
  const columns = new Set(db.prepare("SELECT name FROM pragma_table_info('session_asset')").all().map(row => String(row.name)))
  if (!columns.has("session_id") || !columns.has("message_id")) throw new Error("Unsupported session_asset storage")
  db.prepare(`DELETE FROM session_asset WHERE session_id=? AND message_id IN
    (SELECT id FROM session_message WHERE ${predicate})`).run(sessionID, sessionID, before)
}

export function trimTransaction(db: DatabaseSync, request: TrimRequest,
  authorize: () => Extract<PruneResult, { status: "blocked" }>["reason"] | undefined, receiptPrefix: string): PruneResult {
  const { sessionID, keepID, count, revision } = trimInput.parse(request)
  const key = receiptPrefix + createHash("sha256").update(JSON.stringify(["trim", sessionID, keepID, count, revision])).digest("hex")
  let released: string[] = []
  let pruned: PruneResult | undefined
  db.exec("BEGIN IMMEDIATE")
  try {
    const reason = authorize()
    if (reason) return { status: "blocked", reason }
    const stored = db.prepare("SELECT value FROM kv WHERE key=?").get(key)
    if (stored) {
      const retained = hex64Digest(JSON.parse(String(stored.value)))
      return { status: "pruned", messageID: keepID, removedCount: count, revision: retained }
    }
    checkCascades(db)
    // Bound the synchronous write-lock scan independently of the size of the history.
    const deadline = performance.now() + 15_000
    const scan = snapshot(db, sessionID)
    let step = scan.next()
    while (!step.done) {
      if (performance.now() >= deadline) return { status: "blocked", reason: "maintenance_required" }
      step = scan.next()
    }
    const { boundary } = step.value
    if (!boundary || boundary.keepID !== keepID || step.value.revision !== revision || step.value.count !== count)
      return { status: "blocked", reason: "conflict" }
    const predicate = `session_id=? AND seq<? AND NOT (${step.value.protect})`
    releaseSessionAssets(db, sessionID, boundary.seq, predicate)
    released = releaseTrimmedMedia(db, sessionID, boundary.seq, predicate)
    const deleted = db.prepare(`DELETE FROM session_message WHERE ${predicate}`).run(sessionID, boundary.seq)
    if (deleted.changes !== count + step.value.markers) return { status: "blocked", reason: "conflict" }
    const retained = boundary.retained.digest("hex")
    const now = Date.now()
    if (db.prepare("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?,?,?,?)")
      .run(key, JSON.stringify(retained), now, now).changes !== 1)
      return { status: "blocked", reason: "unsupported_storage" }
    db.exec("COMMIT")
    pruned = { status: "pruned", messageID: keepID, removedCount: count, revision: retained }
  } finally { if (db.isTransaction) db.exec("ROLLBACK") }
  reclaimReleasedMedia(db, released)
  return pruned
}

const hex64Digest = Schema.decodeUnknownSync(hex64)
