import { randomUUID } from "node:crypto"
import { realpath, stat } from "node:fs/promises"
import path from "node:path"
import type { DatabaseSync } from "node:sqlite"
import type { Plugin } from "@opencode/plugin"
import type { HistoryScope } from "./history-store"
import { pruningDatabasePath } from "./database-path"
import { storageKey } from "./claim-fence"
import { readLocationRef, sameLocation } from "./location"

type Blocked = { status: "blocked"; reason: "not_deletable" | "unsupported_storage" }
type BindingIdentity = { dev: bigint; ino: bigint }
const verifiedBindings = new WeakMap<object, Map<string, BindingIdentity>>()
const READ_BUSY_TIMEOUT_MS = 1000

let sqliteModulePromise: Promise<typeof import("node:sqlite")> | undefined
const loadSqlite = () => sqliteModulePromise ??= import("node:sqlite").catch((error) => {
  sqliteModulePromise = undefined
  throw error
})

async function openVerifiedHistoryDatabase(
  ctx: Plugin.Context,
  configured: string,
  signal: AbortSignal,
  reuseBinding: boolean,
): Promise<DatabaseSync | null> {
  const resolved = await realpath(configured)
  const fileStat = await stat(resolved, { bigint: true })
  const canReuse = reuseBinding && fileStat.ino !== 0n
  const storageObj = ctx.storage as unknown as object
  const known = canReuse ? verifiedBindings.get(storageObj)?.get(resolved) : undefined
  const { DatabaseSync } = await loadSqlite()
  if (known && known.dev === fileStat.dev && known.ino === fileStat.ino) {
    signal.throwIfAborted()
    const db = new DatabaseSync(resolved, { readOnly: true, timeout: READ_BUSY_TIMEOUT_MS })
    try {
      db.exec("PRAGMA query_only=ON")
      return db
    } catch {
      db.close()
      throw new Error("Failed to configure history database")
    }
  }
  const key = `history/binding/${randomUUID()}`, nonce = randomUUID()
  signal.throwIfAborted()
  await ctx.storage.set(key, nonce)
  try {
    const db = new DatabaseSync(resolved, { readOnly: true, timeout: READ_BUSY_TIMEOUT_MS })
    try {
      db.exec("PRAGMA query_only=ON")
      if (db.prepare("SELECT value FROM kv WHERE key=?").get(storageKey(key))?.value !== JSON.stringify(nonce)) {
        db.close()
        return null
      }
      if (canReuse) {
        let entries = verifiedBindings.get(storageObj)
        if (!entries) {
          entries = new Map()
          verifiedBindings.set(storageObj, entries)
        }
        entries.set(resolved, { dev: fileStat.dev, ino: fileStat.ino })
      }
      return db
    } catch (error) {
      db.close()
      throw error
    }
  } finally { await ctx.storage.remove(key).catch(() => {}) }
}

export async function withHistoryDatabase<T>(ctx: Plugin.Context, sessionID: string | undefined, signal: AbortSignal,
  read: (db: DatabaseSync, scope: HistoryScope) => Promise<T>, options?: { reuseBinding?: boolean }): Promise<T | Blocked> {
  const scope: HistoryScope = { ...readLocationRef(ctx.location), projectID: ctx.location.project.id }
  if (sessionID) {
    const session = await ctx.session.get({ sessionID })
    if (!sameLocation(readLocationRef(session.location), scope)) return { status: "blocked", reason: "not_deletable" }
    scope.sessionID = session.id
    scope.projectID = session.projectID
  }
  const configured = pruningDatabasePath(ctx.options.databasePath, ctx.app.channel)
  if (typeof configured !== "string" || !path.isAbsolute(configured) || (process.platform === "win32" && configured.replaceAll("/", "\\").startsWith("\\\\"))) {
    return { status: "blocked", reason: "unsupported_storage" }
  }
  try {
    const db = await openVerifiedHistoryDatabase(ctx, configured, signal, options?.reuseBinding === true)
    if (!db) return { status: "blocked", reason: "unsupported_storage" }
    try {
      return await read(db, scope)
    } finally { db.close() }
  } catch {
    signal.throwIfAborted()
    return { status: "blocked", reason: "unsupported_storage" }
  }
}
