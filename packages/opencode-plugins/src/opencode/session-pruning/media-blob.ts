import { chmodSync, readFileSync, realpathSync, statSync, unlinkSync } from "node:fs"
import path from "node:path"
import type { DatabaseSync } from "node:sqlite"
import { opencodeBlobsDirectory, pruningDatabasePath } from "./database-path"

// OpenCode's optional media storage (`experimental.media_blob`) stores inline
// user files and tool `data:` files as `media:<sha256>` refs into `blob_v2`
// (bytes on disk at `<data>/blobs/<hash>`, owned through `blob_ref_v2`) or the
// legacy `blob` table (bytes in SQLite, owned through `blob_ref`). Native
// message reads restore the inline forms (core `session/blob.ts`). These
// helpers mirror that projection for CodeNomad's direct readers, qualified by
// the stored rows themselves: a row naming no ref is returned untouched, so
// databases without the tables are unaffected.

const HEX64 = /^[0-9a-f]{64}$/
const REF = /^media:([0-9a-f]{64})$/
const BATCH = 500

const refHash = (uri: unknown) => typeof uri === "string" ? REF.exec(uri)?.[1] : undefined
const isFileRef = (file: any) => !!file && typeof file === "object" && typeof file.mime === "string" && refHash(file.uri) !== undefined
const isToolFileRef = (item: any) => item?.type === "file" && typeof item.mime === "string"
  && (item.name === undefined || typeof item.name === "string") && refHash(item.uri) !== undefined
const settledTool = (part: any) => part?.type === "tool" && (part.state?.status === "completed" || part.state?.status === "error")
  && Array.isArray(part.state.content)
const base64Length = (bytes: number) => Math.ceil(bytes / 3) * 4

/** The blob native reads inline for a tool part's content item, when it is a media ref. */
export const toolMediaHash = (part: any, item: any) => settledTool(part) && isToolFileRef(item) ? refHash(item.uri) : undefined

/** The hydrated URI native reads give a tool file whose blob holds `bytes`. */
export const mediaDataUri = (mime: string, base64: string) => `data:${mime};base64,${base64}`
export const mediaDataUriLength = (mime: string, bytes: number) => `data:${mime};base64,`.length + base64Length(bytes)

const unavailable = (mime: string, name?: unknown) =>
  `[media unavailable: ${typeof name === "string" ? `${name} (${mime})` : mime}]`

/** The refs native hydration resolves in a stored message: user files, else settled tool file content. */
export function mediaHashes(data: any): Set<string> {
  const hashes = new Set<string>()
  if (!data || typeof data !== "object") return hashes
  if (Array.isArray(data.files)) for (const file of data.files) if (isFileRef(file)) hashes.add(refHash(file.uri)!)
  if (Array.isArray(data.content)) for (const part of data.content) {
    if (settledTool(part)) for (const item of part.state.content) if (isToolFileRef(item)) hashes.add(refHash(item.uri)!)
  }
  return hashes
}

type BlobStorage = {
  version: number
  blob: boolean
  ref: boolean
  legacyUnsupported: boolean
  v2Blob: boolean
  v2Ref: boolean
  v2Unsupported: boolean
  blobsDir: string | undefined
}

function canonicalPath(file: string): string {
  try {
    return realpathSync.native(file)
  } catch {
    return path.resolve(file)
  }
}

function sameFilePath(a: string, b: string): boolean {
  const left = canonicalPath(a), right = canonicalPath(b)
  return process.platform === "win32" ? left.toLowerCase() === right.toLowerCase() : left === right
}

function databaseBlobsDir(db: DatabaseSync): string | undefined {
  let location: string | null | undefined
  try {
    const withLocation = db as DatabaseSync & { location?: (name?: string) => string | null }
    if (typeof withLocation.location === "function") {
      location = withLocation.location()
    } else {
      const rows = db.prepare("PRAGMA database_list").all() as Array<{ name?: unknown; file?: unknown }>
      const main = rows.find(row => row.name === "main")
      location = typeof main?.file === "string" && main.file.length > 0 ? main.file : null
    }
  } catch {
    return undefined
  }
  if (!location || location === ":memory:") return undefined
  // OpenCode's BlobStore always writes to `<Global.Path.data>/blobs`, even when
  // `OPENCODE_DB` relocates the SQLite file outside the data directory.
  if (process.env.OPENCODE_DB && process.env.OPENCODE_DB !== ":memory:") {
    const configured = pruningDatabasePath(undefined, "latest")
    if (typeof configured === "string" && sameFilePath(location, configured)) {
      return opencodeBlobsDirectory()
    }
  }
  return path.join(path.dirname(location), "blobs")
}

const tables = new WeakMap<DatabaseSync, BlobStorage>()
function storage(db: DatabaseSync): BlobStorage {
  const version = Number(db.prepare("PRAGMA schema_version").get()?.schema_version ?? 0)
  let known = tables.get(db)
  if (!known || known.version !== version) {
    const columns = (table: string) => new Set(db.prepare("SELECT name FROM pragma_table_info(?)").all(table).map(row => String(row.name)))
    const blobCols = columns("blob"), refCols = columns("blob_ref")
    const v2BlobCols = columns("blob_v2"), v2RefCols = columns("blob_ref_v2")
    const blob = ["hash", "data"].every(name => blobCols.has(name))
    const ref = ["session_id", "message_id", "hash"].every(name => refCols.has(name))
    const v2Blob = ["id", "hash"].every(name => v2BlobCols.has(name))
    const v2Ref = ["session_id", "message_id", "blob_id"].every(name => v2RefCols.has(name))
    known = {
      version,
      blob,
      ref,
      legacyUnsupported: (blobCols.size > 0 || refCols.size > 0) && (!blob || !ref),
      v2Blob,
      v2Ref,
      v2Unsupported: (v2BlobCols.size > 0 || v2RefCols.size > 0) && (!v2Blob || !v2Ref),
      blobsDir: known ? known.blobsDir : databaseBlobsDir(db),
    }
    tables.set(db, known)
  }
  return known
}

function blobPath(blobsDir: string, hash: string): string | undefined {
  return HEX64.test(hash) ? path.join(blobsDir, hash) : undefined
}

function statDiskBlob(blobsDir: string, hash: string): number | undefined {
  const file = blobPath(blobsDir, hash)
  if (!file) return undefined
  try {
    const info = statSync(file)
    return info.isFile() ? info.size : undefined
  } catch {
    return undefined
  }
}

function readDiskBlob(blobsDir: string, hash: string, limit: number): { size: number; data?: Buffer } | undefined {
  const file = blobPath(blobsDir, hash)
  if (!file) return undefined
  try {
    const info = statSync(file)
    if (!info.isFile()) return undefined
    if (info.size > limit) return { size: info.size }
    const data = readFileSync(file)
    if (data.byteLength > limit) return { size: data.byteLength }
    return { size: data.byteLength, data }
  } catch {
    return undefined
  }
}

function selectLegacy<T>(db: DatabaseSync, column: string, hashes: Iterable<string>, read: (row: Record<string, unknown>) => T) {
  const all = [...hashes], found = new Map<string, T>()
  for (let offset = 0; offset < all.length; offset += BATCH) {
    const batch = all.slice(offset, offset + BATCH)
    const rows = db.prepare(`SELECT hash, ${column} AS value FROM blob WHERE hash IN (${batch.map(() => "?").join(",")})`).all(...batch)
    for (const row of rows) found.set(String(row.hash), read(row))
  }
  return found
}

function selectV2Hashes(db: DatabaseSync, hashes: ReadonlyArray<string>): Set<string> {
  const named = new Set<string>()
  for (let offset = 0; offset < hashes.length; offset += BATCH) {
    const batch = hashes.slice(offset, offset + BATCH)
    const rows = db.prepare(`SELECT DISTINCT hash FROM blob_v2 WHERE hash IN (${batch.map(() => "?").join(",")})`).all(...batch)
    for (const row of rows) {
      const hash = String(row.hash)
      if (HEX64.test(hash)) named.add(hash)
    }
  }
  return named
}

/** Stored byte length of each named blob that exists, or undefined when refs cannot be resolved. */
export function mediaBlobSizes(db: DatabaseSync, hashes: Iterable<string>): Map<string, number> | undefined {
  const s = storage(db)
  if (s.v2Unsupported || s.legacyUnsupported) return undefined
  if (s.v2Blob && !s.blobsDir) return undefined
  if (!s.v2Blob && !s.blob) return undefined
  const all = [...new Set(hashes)].filter(hash => HEX64.test(hash))
  if (!all.length) return new Map()
  const found = new Map<string, number>()
  if (s.v2Blob && s.blobsDir) {
    for (const hash of selectV2Hashes(db, all)) {
      const size = statDiskBlob(s.blobsDir, hash)
      if (size !== undefined) found.set(hash, size)
    }
  }
  if (s.blob && found.size < all.length) {
    const missing = all.filter(hash => !found.has(hash))
    for (const [hash, size] of selectLegacy(db, "length(data)", missing, row => Number(row.value))) {
      found.set(hash, size)
    }
  }
  return found
}

/** One blob's bytes as base64 when it exists and is at most `limit` bytes. */
export function mediaBlobBase64(db: DatabaseSync, hash: string, limit: number): string | undefined {
  if (!HEX64.test(hash)) return undefined
  const s = storage(db)
  if (s.v2Unsupported || s.legacyUnsupported) return undefined
  if (s.v2Blob && !s.blobsDir) return undefined
  if (s.v2Blob && s.blobsDir && db.prepare("SELECT 1 FROM blob_v2 WHERE hash=? LIMIT 1").get(hash)) {
    const disk = readDiskBlob(s.blobsDir, hash, limit)
    if (disk) return disk.data?.toString("base64")
  }
  if (!s.blob) return undefined
  const row = db.prepare("SELECT CASE WHEN length(data)<=? THEN data END AS data FROM blob WHERE hash=?").get(limit, hash)
  return row?.data instanceof Uint8Array ? Buffer.from(row.data.buffer, row.data.byteOffset, row.data.byteLength).toString("base64") : undefined
}

/** Size (and optional bytes within `limit`) of a blob owned by `(sessionID, messageID)`. */
export function ownedMediaBlob(
  db: DatabaseSync,
  sessionID: string,
  messageID: string,
  hash: string,
  load: boolean,
  limit: number,
): { size: number; data?: Uint8Array } | undefined {
  if (!HEX64.test(hash)) return undefined
  const s = storage(db)
  if (s.v2Unsupported || s.legacyUnsupported) return undefined
  if (s.v2Blob && !s.blobsDir) return undefined
  if (s.v2Blob && s.v2Ref && s.blobsDir) {
    const owned = db.prepare(`SELECT 1 FROM blob_ref_v2 r JOIN blob_v2 b ON b.id=r.blob_id
      WHERE r.session_id=? AND r.message_id=? AND b.hash=? LIMIT 1`).get(sessionID, messageID, hash)
    if (owned) {
      if (load) {
        const disk = readDiskBlob(s.blobsDir, hash, limit)
        if (disk) return disk
      } else {
        const size = statDiskBlob(s.blobsDir, hash)
        if (size !== undefined) return { size }
      }
    }
  }
  if (!s.blob || !s.ref) return undefined
  const row = db.prepare(`SELECT length(b.data) AS size,
    CASE WHEN ? AND length(b.data)<=? THEN b.data END AS data
    FROM blob b JOIN blob_ref r ON r.hash=b.hash
    WHERE r.session_id=? AND r.message_id=? AND r.hash=? AND typeof(b.data)='blob'`)
    .get(Number(load), limit, sessionID, messageID, hash)
  if (!row) return undefined
  return { size: Number(row.size), data: row.data instanceof Uint8Array ? row.data : undefined }
}

function loadBlobsBase64(db: DatabaseSync, hashes: ReadonlyArray<string>, sizes: ReadonlyMap<string, number>): Map<string, string> {
  const s = storage(db)
  const blobs = new Map<string, string>()
  if (s.v2Blob && s.blobsDir && hashes.length) {
    for (const hash of selectV2Hashes(db, hashes)) {
      const limit = sizes.get(hash)
      if (limit === undefined) continue
      const disk = readDiskBlob(s.blobsDir, hash, limit)
      if (disk?.data) blobs.set(hash, disk.data.toString("base64"))
    }
  }
  if (s.blob && blobs.size < hashes.length) {
    const missing = hashes.filter(hash => !blobs.has(hash))
    for (const [hash, data] of selectLegacy(db, "data", missing, row => {
      const value = row.value
      return value instanceof Uint8Array
        ? Buffer.from(value.buffer, value.byteOffset, value.byteLength).toString("base64")
        : undefined
    })) {
      if (data !== undefined) blobs.set(hash, data)
    }
  }
  return blobs
}

export type MediaProjection = { status: "ok"; data: any; bytes: number } | { status: "limit" } | { status: "unsupported" }

// Native replacements: a user file's `uri` becomes base64 `data`, a tool file's
// `uri` a data URI; a missing blob gives the unavailable placeholder instead.
function inlineFile(file: any, base64?: string) {
  const { uri: _, ...rest } = file
  return base64 === undefined
    ? { ...rest, data: Buffer.from(unavailable(file.mime, file.name)).toString("base64"), mime: "text/plain" }
    : { ...rest, data: base64 }
}
const inlineToolItem = (item: any, base64?: string) => base64 === undefined
  ? { type: "text", text: unavailable(item.mime, item.name) } : { ...item, uri: mediaDataUri(item.mime, base64) }
const serialized = (value: unknown) => Buffer.byteLength(JSON.stringify(value))

/**
 * The stored message as native reads return it: each ref inlined from its blob,
 * or the native unavailable placeholder when the blob is gone. `bytes` is the
 * projected JSON size of every message, with or without refs: the larger of
 * `storedBytes` and the reserialized message, plus each replacement's net
 * serialized change, computed from blob lengths and checked against `limit` (as is
 * `storedBytes` itself) before any blob bytes are loaded.
 */
export function projectStoredMedia(db: DatabaseSync, data: any, storedBytes: number, limit: number): MediaProjection {
  if (storedBytes > limit) return { status: "limit" }
  // Every returned message is reserialized: stored text may be shorter (e.g. `1e20`).
  let bytes = Math.max(storedBytes, serialized(data))
  const hashes = mediaHashes(data)
  if (!hashes.size) return bytes <= limit ? { status: "ok", data, bytes } : { status: "limit" }
  const sizes = mediaBlobSizes(db, hashes)
  if (!sizes) return { status: "unsupported" }
  const files = Array.isArray(data.files) && data.files.some(isFileRef)
  // An empty payload serializes the replacement without its base64, whose length the blob size gives.
  const change = (original: unknown, replace: (base64?: string) => unknown, hash: string) => {
    const size = sizes.get(hash)
    bytes += (size === undefined ? serialized(replace()) : serialized(replace("")) + base64Length(size)) - serialized(original)
  }
  if (files) {
    for (const file of data.files) if (isFileRef(file)) change(file, base64 => inlineFile(file, base64), refHash(file.uri)!)
  } else for (const part of data.content) {
    if (settledTool(part)) for (const item of part.state.content) {
      if (isToolFileRef(item)) change(item, base64 => inlineToolItem(item, base64), refHash(item.uri)!)
    }
  }
  if (bytes > limit) return { status: "limit" }
  const blobs = loadBlobsBase64(db, [...hashes].filter(hash => sizes.has(hash)), sizes)
  if (files) {
    return { status: "ok", bytes, data: { ...data, files: data.files.map((file: any) =>
      isFileRef(file) ? inlineFile(file, blobs.get(refHash(file.uri)!)) : file) } }
  }
  return { status: "ok", bytes, data: { ...data, content: data.content.map((part: any) => {
    if (!settledTool(part) || !part.state.content.some(isToolFileRef)) return part
    return { ...part, state: { ...part.state, content: part.state.content.map((item: any) =>
      isToolFileRef(item) ? inlineToolItem(item, blobs.get(refHash(item.uri)!)) : item) } }
  }) } }
}

/** Whether refs this rewrite drops can be released like native content updates release them. */
export function canReleaseMedia(db: DatabaseSync, before: any) {
  if (!mediaHashes(before).size) return true
  const s = storage(db)
  if (s.v2Unsupported || s.legacyUnsupported) return false
  if (s.v2Blob && s.blobsDir === undefined) return false
  return s.v2Blob || s.blob
}

function collectUnreferencedV2(db: DatabaseSync, blobIds: Iterable<string>): string[] {
  const released: string[] = []
  const collect = db.prepare(
    "DELETE FROM blob_v2 WHERE id=? AND NOT EXISTS (SELECT 1 FROM blob_ref_v2 WHERE blob_id=?) RETURNING hash",
  )
  for (const id of new Set(blobIds)) {
    for (const row of collect.all(id, id)) {
      if (typeof row.hash === "string") released.push(row.hash)
    }
  }
  return released
}

/**
 * Inside the caller's write transaction, after a message's stored content is
 * rewritten: releases the refs to the blobs it no longer names, then deletes
 * those no ref keeps alive, as native `syncRefs` does. Returns candidate
 * `blob_v2` hashes for post-COMMIT disk reclaim (never unlinks inside a
 * transaction).
 */
export function releaseDroppedMedia(
  db: DatabaseSync,
  sessionID: string,
  messageID: string,
  before: any,
  after: any,
): string[] {
  const named = JSON.stringify(after)
  const dropped = [...mediaHashes(before)].filter(hash => !named.includes(`media:${hash}`))
  if (!dropped.length) return []
  const s = storage(db)
  if (s.v2Unsupported || (s.v2Blob && s.blobsDir === undefined)) throw new Error("Unsupported blob_v2 storage")
  if (s.legacyUnsupported) throw new Error("Unsupported legacy blob storage")
  let released: string[] = []
  if (s.v2Blob && s.v2Ref) {
    const releaseV2 = db.prepare(
      "DELETE FROM blob_ref_v2 WHERE session_id=? AND message_id=? AND blob_id IN (SELECT id FROM blob_v2 WHERE hash=?) RETURNING blob_id",
    )
    const unlinked: string[] = []
    for (const hash of dropped) {
      for (const row of releaseV2.all(sessionID, messageID, hash)) {
        if (typeof row.blob_id === "string") unlinked.push(row.blob_id)
      }
    }
    released = collectUnreferencedV2(db, unlinked)
  }
  if (s.blob && s.ref) {
    const release = db.prepare("DELETE FROM blob_ref WHERE session_id=? AND message_id=? AND hash=?")
    const collect = db.prepare("DELETE FROM blob WHERE hash=? AND NOT EXISTS (SELECT 1 FROM blob_ref WHERE hash=?)")
    for (const hash of dropped) {
      release.run(sessionID, messageID, hash)
      collect.run(hash, hash)
    }
  }
  return released
}

/**
 * Inside `trim.ts`'s write transaction, before trimmed `session_message` rows
 * are deleted: releases their `blob_ref_v2`/`blob_v2` and legacy
 * `blob_ref`/`blob` entries. Returns candidate `blob_v2` hashes for
 * post-COMMIT disk reclaim.
 */
export function releaseTrimmedMedia(
  db: DatabaseSync,
  sessionID: string,
  before: number,
  predicate: string,
): string[] {
  const s = storage(db)
  if (s.v2Unsupported || (s.v2Blob && s.blobsDir === undefined)) throw new Error("Unsupported blob_v2 storage")
  if (s.legacyUnsupported) throw new Error("Unsupported legacy blob storage")
  let released: string[] = []
  if (s.v2Blob && s.v2Ref) {
    const refs = db.prepare(`DELETE FROM blob_ref_v2 WHERE session_id=? AND message_id IN
      (SELECT id FROM session_message WHERE ${predicate}) RETURNING blob_id`).all(sessionID, sessionID, before)
    released = collectUnreferencedV2(
      db,
      refs.map(row => row.blob_id).filter((id): id is string => typeof id === "string"),
    )
  }
  if (s.blob && s.ref) {
    const refs = db.prepare(`DELETE FROM blob_ref WHERE session_id=? AND message_id IN
      (SELECT id FROM session_message WHERE ${predicate}) RETURNING hash`).all(sessionID, sessionID, before)
    const collect = db.prepare("DELETE FROM blob WHERE hash=? AND NOT EXISTS (SELECT 1 FROM blob_ref WHERE hash=?)")
    for (const { hash } of refs) collect.run(hash, hash)
  }
  return released
}

function unlinkDiskBlob(blobsDir: string, hash: string) {
  const file = blobPath(blobsDir, hash)
  if (!file) return
  // Stored blob files are read-only (0o400); Windows requires making them writable before unlink.
  try { chmodSync(file, 0o600) } catch {}
  try { unlinkSync(file) } catch {}
}

/**
 * Best-effort post-COMMIT reclaim of `<data>/blobs/<hash>` files whose
 * `blob_v2` rows were deleted by a committed prune or trim. Re-checks under a
 * brief `BEGIN IMMEDIATE` per hash that no `blob_v2` row still references it,
 * matching upstream `BlobStore.reclaim` to prevent races with concurrent writes.
 */
export function reclaimReleasedMedia(db: DatabaseSync, hashes: Iterable<string>) {
  const unique = [...new Set(hashes)].filter(hash => HEX64.test(hash))
  if (!unique.length || db.isTransaction) return
  let blobsDir: string
  let check: ReturnType<DatabaseSync["prepare"]>
  try {
    const s = storage(db)
    if (s.v2Unsupported || !s.v2Blob || !s.blobsDir) return
    blobsDir = s.blobsDir
    check = db.prepare("SELECT 1 FROM blob_v2 WHERE hash=? LIMIT 1")
  } catch {
    // Never fail an already-committed prune/trim on busy or schema-probe errors.
    return
  }
  for (const hash of unique) {
    try {
      db.exec("BEGIN IMMEDIATE")
      try {
        if (!check.get(hash)) unlinkDiskBlob(blobsDir, hash)
        db.exec("COMMIT")
      } finally {
        if (db.isTransaction) db.exec("ROLLBACK")
      }
    } catch {
      // Never fail an already-committed prune/trim on busy or filesystem errors.
    }
  }
}
