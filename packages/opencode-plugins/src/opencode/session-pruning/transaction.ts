import type { DatabaseSync } from "node:sqlite"
import { createHash } from "node:crypto"
import { pruneAllRequestSchema, pruneRequestSchema, pruneResultSchema, type PruneRequest, type PruneResult } from "./contract"
import { planPrune, previewContent, revision } from "./planner"
import { canonicalContent } from "./revision"
import { canReleaseMedia, projectStoredMedia, reclaimReleasedMedia, releaseDroppedMedia } from "./media-blob"
import { messageStorage, pruneSplitParts } from "./message-storage"

const MESSAGE_LIMIT = 16 * 1024 * 1024
export const PRUNE_BATCH_SLICE_BYTES = 16 * 1024 * 1024
export const PRUNE_BATCH_SLICE_MS = 40
type BlockReason = Extract<PruneResult, { status: "blocked" }>["reason"]

function isBusyError(error: unknown): boolean {
  const err = error as { errcode?: number; code?: string } | null | undefined
  return err?.errcode === 5 || err?.errcode === 6 || err?.code === "SQLITE_BUSY"
}

function applyPruneInTransaction(
  db: DatabaseSync,
  storage: ReturnType<typeof messageStorage>,
  request: { sessionID: string; messageID: string; revision: string },
  selected: PruneRequest | undefined,
  receiptPrefix?: string,
  candidate?: PruneBatchCandidate,
): { result: PruneResult; bytes: number; released?: string[] } {
  const only = candidate?.only
  const key = receiptPrefix && receiptPrefix + createHash("sha256")
    .update(canonicalContent(selected
      ? { ...request, indexes: [...selected.indexes].sort((a, b) => a - b) }
      : only ? { ...request, only } : { ...request, allTechnical: true })).digest("hex")
  if (key) {
    const receipt = db.prepare("SELECT value FROM kv WHERE key=?").get(key)
    if (typeof receipt?.value === "string") {
      const result = pruneResultSchema.parse(JSON.parse(receipt.value))
      if (result.status !== "pruned" || result.messageID !== request.messageID) {
        return { result: { status: "blocked", reason: "unsupported_storage" }, bytes: 0 }
      }
      return { result, bytes: 0 }
    }
  }
  const row = db.prepare(`SELECT type, data, ${storage.bytes()} AS bytes FROM ${storage.table} WHERE session_id=? AND id=?
    AND ${storage.bytes()} <= ?`).get(request.sessionID, request.messageID, MESSAGE_LIMIT)
  if (!row || row.type !== "assistant" || typeof row.data !== "string") {
    return { result: { status: "blocked", reason: "not_deletable" }, bytes: 0 }
  }
  const bytes = Number(row.bytes)
  const data = JSON.parse(row.data)
  // Compare what the caller hashed from native reads; the same budget bounds the native form.
  const projection = projectStoredMedia(db, data, bytes, MESSAGE_LIMIT)
  if (projection.status === "limit") return { result: { status: "blocked", reason: "not_deletable" }, bytes }
  if (projection.status === "unsupported" || !canReleaseMedia(db, data)) {
    return { result: { status: "blocked", reason: "unsupported_storage" }, bytes }
  }
  const preview = previewContent(projection.data)
  if (preview.status !== "preview") return { result: preview, bytes }
  if (candidate?.toolCount !== undefined || candidate?.reasoningCount !== undefined) {
    const tools = preview.parts.reduce((count, part) => count + (part.type === "tool" ? 1 : 0), 0)
    if (tools !== candidate.toolCount || preview.parts.length - tools !== candidate.reasoningCount) {
      return { result: { status: "blocked", reason: "conflict" }, bytes }
    }
  }
  const indexes = selected?.indexes ?? preview.parts.filter(part => !only || part.type === only).map(part => part.index)
  if (!indexes.length) return { result: { status: "blocked", reason: "not_deletable" }, bytes }
  const plan = planPrune(data, { ...request, indexes }, projection.data)
  if (plan.status !== "planned") return { result: plan, bytes }
  const inline = db.prepare("SELECT data FROM session_message WHERE session_id=? AND id=?").get(request.sessionID, request.messageID)?.data
  if (typeof inline !== "string") return { result: { status: "blocked", reason: "conflict" }, bytes }
  const removed = new Set(indexes)
  const splitCount = pruneSplitParts(db, request.sessionID, request.messageID, removed)
  const inlineContent = splitCount ? JSON.parse(inline).content.filter((_: unknown, index: number) => !removed.has(splitCount + index)) : plan.content
  const update = db.prepare("UPDATE session_message SET data=json_set(data,'$.content',json(?)) WHERE session_id=? AND id=? AND data=?")
    .run(JSON.stringify(inlineContent), request.sessionID, request.messageID, inline)
  if (update.changes !== 1) return { result: { status: "blocked", reason: "conflict" }, bytes }
  const released = releaseDroppedMedia(db, request.sessionID, request.messageID, data, { ...data, content: plan.content })
  const result: PruneResult = { status: "pruned", messageID: request.messageID, revision: revision(plan.projected), removedCount: indexes.length }
  if (key) {
    const now = Date.now()
    // A receipt contains hashes/counts/IDs only, not deleted tool payloads.
    const stored = db.prepare("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?,?,?,?)")
      .run(key, JSON.stringify(result), now, now)
    // A trigger's RAISE(IGNORE) would drop the receipt silently; never commit without it.
    if (stored.changes !== 1) return { result: { status: "blocked", reason: "unsupported_storage" }, bytes }
  }
  return { result, bytes, released }
}

// Internal kernel. No async callback or network work is allowed while the
// SQLite write lock is held. Production callers must supply the claim fence.
export function pruneTransaction(
  db: DatabaseSync, input: PruneRequest | Omit<PruneRequest, "indexes">, authorize: () => BlockReason | undefined,
  receiptPrefix?: string, allTechnical = false,
): PruneResult {
  const selected = allTechnical ? undefined : pruneRequestSchema.parse(input)
  const request = selected ?? pruneAllRequestSchema.parse(input)
  if (db.isTransaction) return { status: "blocked", reason: "maintenance_required" }
  let committed: { result: PruneResult; released: string[] } | undefined
  db.exec("BEGIN IMMEDIATE")
  try {
    const blocked = authorize()
    if (blocked) return { status: "blocked", reason: blocked }
    const storage = messageStorage(db)
    const { result, released } = applyPruneInTransaction(db, storage, request, selected, receiptPrefix)
    if (result.status !== "pruned") return result
    db.exec("COMMIT")
    committed = { result, released: released ?? [] }
  } finally {
    if (db.isTransaction) db.exec("ROLLBACK")
  }
  reclaimReleasedMedia(db, committed.released)
  return committed.result
}

export interface PruneBatchCandidate {
  messageID: string
  revision: string
  toolCount?: number
  reasoningCount?: number
  only?: "tool" | "reasoning"
}

export interface PruneBatchSliceBudget {
  maxBytes?: number
  maxMs?: number
}

// Executes a bounded slice of whole-message technical prunes in one BEGIN IMMEDIATE
// transaction, isolating each candidate behind a SAVEPOINT so a conflict or malformed
// row rolls back only itself while earlier and later valid candidates commit together.
export function pruneBatchSlice(
  db: DatabaseSync,
  sessionID: string,
  candidates: ReadonlyArray<PruneBatchCandidate>,
  startIndex: number,
  authorize: () => BlockReason | undefined,
  receiptPrefix?: string,
  budget?: PruneBatchSliceBudget,
): { entries: Array<{ messageID: string; result: PruneResult }>; blocked?: BlockReason } {
  if (db.isTransaction) return { entries: [], blocked: "maintenance_required" }
  const maxBytes = budget?.maxBytes ?? PRUNE_BATCH_SLICE_BYTES
  const maxMs = budget?.maxMs ?? PRUNE_BATCH_SLICE_MS
  const released = new Set<string>()
  let entries: Array<{ messageID: string; result: PruneResult }> | undefined
  db.exec("BEGIN IMMEDIATE")
  try {
    const blocked = authorize()
    if (blocked) return { entries: [], blocked }
    const storage = messageStorage(db)
    const sliceEntries: Array<{ messageID: string; result: PruneResult }> = []
    let bytesProcessed = 0
    const started = performance.now()
    for (let i = startIndex; i < candidates.length; i++) {
      const candidate = candidates[i]!
      const request = pruneAllRequestSchema.parse({ sessionID, messageID: candidate.messageID, revision: candidate.revision })
      db.exec("SAVEPOINT prune_item")
      let applied: { result: PruneResult; bytes: number; released?: string[] } | undefined
      try {
        applied = applyPruneInTransaction(db, storage, request, undefined, receiptPrefix, candidate)
      } catch (error) {
        // Never continue if the outer transaction was aborted, busy, or savepoint rollback fails:
        // letting a half-applied prune commit or running later items unfenced would violate safety.
        if (!db.isTransaction || isBusyError(error)) throw error
        db.exec("ROLLBACK TO SAVEPOINT prune_item")
        db.exec("RELEASE SAVEPOINT prune_item")
        if (!db.isTransaction) throw error
        sliceEntries.push({ messageID: candidate.messageID, result: { status: "blocked", reason: "unsupported_storage" } })
        if (i + 1 < candidates.length && (bytesProcessed >= maxBytes || performance.now() - started >= maxMs)) {
          break
        }
        continue
      }
      if (applied.result.status === "pruned") {
        db.exec("RELEASE SAVEPOINT prune_item")
        for (const hash of applied.released ?? []) released.add(hash)
      } else {
        db.exec("ROLLBACK TO SAVEPOINT prune_item")
        db.exec("RELEASE SAVEPOINT prune_item")
      }
      sliceEntries.push({ messageID: candidate.messageID, result: applied.result })
      bytesProcessed += applied.bytes
      if (i + 1 < candidates.length && (bytesProcessed >= maxBytes || performance.now() - started >= maxMs)) {
        break
      }
    }
    db.exec("COMMIT")
    entries = sliceEntries
  } finally {
    if (db.isTransaction) db.exec("ROLLBACK")
  }
  reclaimReleasedMedia(db, released)
  return { entries }
}
