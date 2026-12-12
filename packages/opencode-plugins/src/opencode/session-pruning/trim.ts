import { createHash } from "node:crypto"
import type { DatabaseSync } from "node:sqlite"
import { setImmediate as yieldTurn } from "node:timers/promises"
import { Schema } from "effect"
import { contractSchema, hex64, nonNegativeInt, positiveInt, strRange, type ContractOutput } from "../../schema-contract"
import { pruningBlockedSchema, type PruneResult } from "./contract"
import { HISTORY_SLICE_MS } from "./history-content"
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
const MAX_BYTES = 512 * 1024 * 1024
const MAX_ROWS = 250_000

// Hash exact stored bodies, including split parts. No blob hydration or JSON
// decoding. Keep the whole turn crossing the threshold, including its prompt.
function* snapshot(db: DatabaseSync, sessionID: string) {
  const split = messageStorage(db).split
  const body = `CASE WHEN typeof(data)='text' AND octet_length(data)<=${MAX_BYTES} THEN CAST(data AS BLOB) END`
  const parts = split && db.prepare(`SELECT session_id,ordinal,type,call_id,${body} AS body
    FROM session_part WHERE message_id=? ORDER BY ordinal`)
  const rows = db.prepare(`SELECT id,seq,type,${body} AS body FROM session_message
    WHERE session_id=? ORDER BY seq DESC`)
  const hash = createHash("sha256").update(JSON.stringify([sessionID, KEEP_BYTES]))
  let bytes = 0, entries = 0, count = 0, previous = Infinity
  let boundary: { keepID: string; seq: number; retained: string } | undefined
  function append(body: unknown, fields: unknown[]) {
    if (!(body instanceof Uint8Array) || ++entries > MAX_ROWS || (bytes += body.byteLength) > MAX_BYTES)
      throw new Error("Unsupported cleanup snapshot")
    hash.update(JSON.stringify([...fields, body.byteLength])).update(body)
  }
  for (const row of rows.iterate(sessionID)) {
    const seq = row.seq
    if (typeof row.id !== "string" || typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0 || seq >= previous)
      throw new Error("Invalid transcript order")
    previous = seq
    if (boundary) count++
    append(row.body, ["message", row.id, seq, row.type])
    if (parts) for (const part of parts.iterate(row.id)) {
      if (part.session_id !== sessionID) throw new Error("Invalid part owner")
      append(part.body, ["part", part.ordinal, part.type, part.call_id])
    }
    if (!boundary && bytes >= KEEP_BYTES && row.type === "user") {
      boundary = { keepID: row.id, seq, retained: hash.copy().digest("hex") }
    }
    yield
  }
  return { revision: hash.digest("hex"), count, boundary }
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

// Only the audited split-part cascade may follow a message deletion.
function checkCascades(db: DatabaseSync) {
  const incoming = db.prepare(`SELECT s.name, f."table" AS target, f."from" AS source, f."to" AS dest, f.on_delete
    FROM sqlite_schema s, pragma_foreign_key_list(s.name) f WHERE s.type='table'
    AND lower(f."table") IN ('session_message','blob_ref','blob')`).all()
  let cascade = false
  for (const fk of incoming) {
    if (fk.target === "session_message" && fk.name === "session_part" && fk.source === "message_id"
      && fk.dest === "id" && fk.on_delete === "CASCADE") cascade = true
    else if (!(fk.target === "blob" && fk.name === "blob_ref" && fk.source === "hash" && fk.dest === "hash"))
      throw new Error("Unsupported history cascade")
  }
  if (messageStorage(db).split && (!cascade || db.prepare("PRAGMA foreign_keys").get()?.foreign_keys !== 1))
    throw new Error("Missing part cascade")
}

function releaseMedia(db: DatabaseSync, sessionID: string, before: number) {
  if (!db.prepare("SELECT 1 FROM sqlite_schema WHERE name='blob_ref' AND type='table'").get()) return
  const refs = db.prepare(`DELETE FROM blob_ref WHERE session_id=? AND message_id IN
    (SELECT id FROM session_message WHERE session_id=? AND seq<?) RETURNING hash`).all(sessionID, sessionID, before)
  const collect = db.prepare("DELETE FROM blob WHERE hash=? AND NOT EXISTS (SELECT 1 FROM blob_ref WHERE hash=?)")
  for (const { hash } of refs) collect.run(hash, hash)
}

export function trimTransaction(db: DatabaseSync, request: TrimRequest,
  authorize: () => Extract<PruneResult, { status: "blocked" }>["reason"] | undefined, receiptPrefix: string): PruneResult {
  const { sessionID, keepID, count, revision } = trimInput.parse(request)
  const key = receiptPrefix + createHash("sha256").update(JSON.stringify(["trim", sessionID, keepID, count, revision])).digest("hex")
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
    const scan = snapshot(db, sessionID)
    let step = scan.next()
    while (!step.done) step = scan.next()
    const { boundary } = step.value
    if (!boundary || boundary.keepID !== keepID || step.value.revision !== revision || step.value.count !== count)
      return { status: "blocked", reason: "conflict" }
    releaseMedia(db, sessionID, boundary.seq)
    const deleted = db.prepare("DELETE FROM session_message WHERE session_id=? AND seq<?").run(sessionID, boundary.seq)
    if (deleted.changes !== count) return { status: "blocked", reason: "conflict" }
    const now = Date.now()
    if (db.prepare("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?,?,?,?)")
      .run(key, JSON.stringify(boundary.retained), now, now).changes !== 1)
      return { status: "blocked", reason: "unsupported_storage" }
    db.exec("COMMIT")
    return { status: "pruned", messageID: keepID, removedCount: count, revision: boundary.retained }
  } finally { if (db.isTransaction) db.exec("ROLLBACK") }
}

const hex64Digest = Schema.decodeUnknownSync(hex64)
