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
  const body = `CASE WHEN typeof(data)='text' AND octet_length(data)<=${MAX_BYTES} THEN CAST(data AS BLOB) END`
  const parts = split && db.prepare(`SELECT session_id,ordinal,type,call_id,${body} AS body
    FROM session_part WHERE message_id=? ORDER BY ordinal`)
  // OpenCode's session/diff.ts groups steered prompts until idle. Sessions
  // without markers use each prompt as a separate turn. Preserve the final
  // marker so a fork ending mid-turn keeps that distinction on the next trim.
  const lastIdle = db.prepare("SELECT max(seq) AS last FROM session_message WHERE session_id=? AND type='idle'").get(sessionID)?.last ?? -1
  if (typeof lastIdle !== "number" || !Number.isSafeInteger(lastIdle)) throw new Error("Invalid idle sequence")
  const protect = protectedMessages(db, lastIdle)
  const openingPrompt = db.prepare(`SELECT min(seq) AS first FROM session_message
    WHERE session_id=? AND type='user' AND seq>coalesce((
      SELECT max(seq) FROM session_message WHERE session_id=? AND type='idle' AND seq<?
    ),-1)`)
  const rows = db.prepare(`SELECT id,seq,type,${body} AS body,${protect} AS protected,
    CASE WHEN type='compaction' AND json_extract(data,'$.status')='completed' THEN
      (SELECT anchor.seq FROM session_message anchor WHERE anchor.session_id=session_message.session_id
        AND anchor.id=json_extract(session_message.data,'$.metadata.keepID')) END AS anchor
    FROM session_message
    WHERE session_id=? ORDER BY seq DESC`)
  const hash = createHash("sha256").update(JSON.stringify([sessionID, KEEP_BYTES]))
  let bytes = 0, entries = 0, count = 0, previous = Infinity
  let required = Infinity
  let boundary: { keepID: string; seq: number; retained: typeof hash } | undefined
  let protectedRow = false
  function append(body: unknown, fields: unknown[]) {
    if (!(body instanceof Uint8Array) || ++entries > MAX_ROWS || (bytes += body.byteLength) > MAX_BYTES)
      throw new Error("Unsupported cleanup snapshot")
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
    if (boundary && !protectedRow) count++
    append(row.body, ["message", row.id, seq, row.type])
    if (parts) for (const part of parts.iterate(row.id)) {
      if (part.session_id !== sessionID) throw new Error("Invalid part owner")
      append(part.body, ["part", part.ordinal, part.type, part.call_id])
    }
    if (!boundary && bytes >= KEEP_BYTES && seq <= required && row.type === "user") {
      if (lastIdle >= 0) required = Number(openingPrompt.get(sessionID, sessionID, seq)?.first)
      if (lastIdle < 0 || seq === required) boundary = { keepID: row.id, seq, retained: hash.copy() }
    }
    yield
  }
  return { revision: hash.digest("hex"), count, boundary, protect }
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

function releaseMedia(db: DatabaseSync, sessionID: string, before: number, predicate: string) {
  if (!db.prepare("SELECT 1 FROM sqlite_schema WHERE name='blob_ref' AND type='table'").get()) return
  const refs = db.prepare(`DELETE FROM blob_ref WHERE session_id=? AND message_id IN
    (SELECT id FROM session_message WHERE ${predicate}) RETURNING hash`).all(sessionID, sessionID, before)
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
    const predicate = `session_id=? AND seq<? AND NOT (${step.value.protect})`
    releaseMedia(db, sessionID, boundary.seq, predicate)
    const deleted = db.prepare(`DELETE FROM session_message WHERE ${predicate}`).run(sessionID, boundary.seq)
    if (deleted.changes !== count) return { status: "blocked", reason: "conflict" }
    const retained = boundary.retained.digest("hex")
    const now = Date.now()
    if (db.prepare("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?,?,?,?)")
      .run(key, JSON.stringify(retained), now, now).changes !== 1)
      return { status: "blocked", reason: "unsupported_storage" }
    db.exec("COMMIT")
    return { status: "pruned", messageID: keepID, removedCount: count, revision: retained }
  } finally { if (db.isTransaction) db.exec("ROLLBACK") }
}

const hex64Digest = Schema.decodeUnknownSync(hex64)
