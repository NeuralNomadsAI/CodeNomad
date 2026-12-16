import { randomUUID } from "node:crypto"
import { realpath } from "node:fs/promises"
import path from "node:path"
import { setImmediate as yieldTurn } from "node:timers/promises"
import type { Plugin } from "@opencode/plugin"
import { storageKey, validateClaimFence } from "./claim-fence"
import { pruneBatchSlice, pruneTransaction, type PruneBatchCandidate, type PruneBatchSliceBudget } from "./transaction"
import { pruneAllRequestSchema, pruneRequestSchema, type PruneResult } from "./contract"
import { pruningDatabasePath } from "./database-path"
import { readLocationRef, sameLocation } from "./location"
import { trimTransaction, type TrimRequest } from "./trim"

type BlockReason = Extract<PruneResult, { status: "blocked" }>["reason"]

function isLocalAbsoluteDatabasePath(configured: unknown): configured is string {
  return typeof configured === "string" && path.isAbsolute(configured)
    && !(process.platform === "win32" && configured.replaceAll("/", "\\").startsWith("\\\\"))
}

function sqliteErrorReason(error: unknown): BlockReason {
  const err = error as { errcode?: number; code?: string } | null | undefined
  return err?.errcode === 5 || err?.errcode === 6 || err?.code === "SQLITE_BUSY"
    ? "maintenance_required" : "unsupported_storage"
}

// Only an explicit pruning RPC calls this service; loading the plugin never prunes.
// No database access is exposed through CodeNomad's HTTP broker.
export async function pruneBoundMessage(
  ctx: Plugin.Context, input: unknown, signal: AbortSignal, allTechnical = false,
): Promise<PruneResult> {
  const request = allTechnical ? pruneAllRequestSchema.parse(input) : pruneRequestSchema.parse(input)
  return withPruneWrite(ctx, request.sessionID, signal,
    (db, authorize, prefix) => pruneTransaction(db, request, authorize, prefix, allTechnical))
}

export function trimBoundHistory(ctx: Plugin.Context, request: TrimRequest, signal: AbortSignal) {
  return withPruneWrite(ctx, request.sessionID, signal,
    (db, authorize, prefix) => trimTransaction(db, request, authorize, prefix))
}

async function withPruneWrite(ctx: Plugin.Context, sessionID: string, signal: AbortSignal,
  write: (db: import("node:sqlite").DatabaseSync, authorize: () => BlockReason | undefined, prefix: string) => PruneResult,
): Promise<PruneResult> {
  const configured = pruningDatabasePath(ctx.options.databasePath, ctx.app.channel)
  if (!isLocalAbsoluteDatabasePath(configured)) {
    return { status: "blocked", reason: "unsupported_storage" }
  }
  const session = await ctx.session.get({ sessionID })
  const location = readLocationRef(session.location)
  if (!sameLocation(location, readLocationRef(ctx.location)) || session.projectID !== ctx.location.project.id) {
    return { status: "blocked", reason: "not_deletable" }
  }
  const filename = await realpath(configured)
  const { DatabaseSync } = await import("node:sqlite")
  const key = `pruning/binding/${randomUUID()}`
  const nonce = randomUUID()
  signal.throwIfAborted()
  await ctx.storage.set(key, nonce)
  try {
    signal.throwIfAborted()
    const db = new DatabaseSync(filename)
    try {
      // A blocking busy timeout could deadlock Core's async transaction on the
      // same event loop. Return busy immediately; don't interrupt native work.
      db.exec("PRAGMA busy_timeout=0")
      try {
        return write(db, () => validateClaimFence(db, sessionID, {
          key: storageKey(key), nonce,
          directory: location.directory, workspaceID: location.workspaceID, projectID: session.projectID,
        }), storageKey("pruning/receipt/"))
      } catch (error) {
        return { status: "blocked", reason: sqliteErrorReason(error) }
      }
    } finally { db.close() }
  } finally {
    // Cleanup failure must not turn a committed prune into a failed response.
    await ctx.storage.remove(key).catch(() => {})
  }
}

export async function pruneBoundBatchMessages(
  ctx: Plugin.Context,
  sessionID: string,
  candidates: ReadonlyArray<PruneBatchCandidate>,
  signal: AbortSignal,
  budget?: PruneBatchSliceBudget,
  onCommitted?: (entry: { messageID: string; result: PruneResult }) => void,
): Promise<Array<{ messageID: string; result: PruneResult }>> {
  const blockAll = (reason: BlockReason, from = 0) =>
    candidates.slice(from).map(candidate => ({ messageID: candidate.messageID, result: { status: "blocked" as const, reason } }))
  const configured = pruningDatabasePath(ctx.options.databasePath, ctx.app.channel)
  if (!isLocalAbsoluteDatabasePath(configured)) {
    return blockAll("unsupported_storage")
  }
  let session: Awaited<ReturnType<Plugin.Context["session"]["get"]>>
  try {
    session = await ctx.session.get({ sessionID })
  } catch {
    signal.throwIfAborted()
    return blockAll("unavailable")
  }
  const location = readLocationRef(session.location)
  if (!sameLocation(location, readLocationRef(ctx.location)) || session.projectID !== ctx.location.project.id) {
    return blockAll("not_deletable")
  }
  let filename: string
  try {
    filename = await realpath(configured)
  } catch {
    signal.throwIfAborted()
    return blockAll("unavailable")
  }
  const { DatabaseSync } = await import("node:sqlite")
  const key = `pruning/binding/${randomUUID()}`
  const nonce = randomUUID()
  signal.throwIfAborted()
  try {
    await ctx.storage.set(key, nonce)
  } catch {
    signal.throwIfAborted()
    return blockAll("unavailable")
  }
  const results: Array<{ messageID: string; result: PruneResult }> = []
  try {
    signal.throwIfAborted()
    let db: InstanceType<typeof DatabaseSync>
    try {
      db = new DatabaseSync(filename)
    } catch (error) {
      return blockAll(sqliteErrorReason(error))
    }
    try {
      // A blocking busy timeout could deadlock Core's async transaction on the
      // same event loop. Return busy immediately; don't interrupt native work.
      try {
        db.exec("PRAGMA busy_timeout=0")
      } catch (error) {
        return blockAll(sqliteErrorReason(error))
      }
      const authorize = () => validateClaimFence(db, sessionID, {
        key: storageKey(key), nonce,
        directory: location.directory, workspaceID: location.workspaceID, projectID: session.projectID,
      })
      const receiptPrefix = storageKey("pruning/receipt/")
      let offset = 0
      while (offset < candidates.length) {
        signal.throwIfAborted()
        let slice: ReturnType<typeof pruneBatchSlice>
        try {
          slice = pruneBatchSlice(db, sessionID, candidates, offset, authorize, receiptPrefix, budget)
        } catch (error) {
          results.push(...blockAll(sqliteErrorReason(error), offset))
          break
        }
        if (slice.blocked) {
          results.push(...blockAll(slice.blocked, offset))
          break
        }
        for (const entry of slice.entries) {
          results.push(entry)
          onCommitted?.(entry)
        }
        offset += slice.entries.length
        if (offset < candidates.length) {
          await yieldTurn(undefined, { signal })
        }
      }
      return results
    } finally { db.close() }
  } finally {
    // Cleanup failure must not turn a committed prune into a failed response.
    await ctx.storage.remove(key).catch(() => {})
  }
}
