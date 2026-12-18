import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { test } from "node:test"
import {
  canReleaseMedia,
  mediaBlobBase64,
  mediaBlobSizes,
  ownedMediaBlob,
  projectStoredMedia,
  reclaimReleasedMedia,
  releaseDroppedMedia,
  releaseTrimmedMedia,
} from "./media-blob"

const sha256 = (data: Buffer) => createHash("sha256").update(data).digest("hex")

function tempDb(t: test.TestContext) {
  const dir = mkdtempSync(path.join(tmpdir(), "codenomad-blob-v2-"))
  const blobsDir = path.join(dir, "blobs")
  mkdirSync(blobsDir, { recursive: true })
  const db = new DatabaseSync(path.join(dir, "opencode.db"))
  t.after(() => {
    db.close()
    rmSync(dir, { recursive: true, force: true })
  })
  db.exec(`PRAGMA foreign_keys = ON;
    CREATE TABLE blob_v2(
      id TEXT PRIMARY KEY,
      session_id TEXT,
      hash TEXT NOT NULL,
      mime TEXT NOT NULL,
      bytes INTEGER NOT NULL,
      time_created INTEGER NOT NULL DEFAULT 0,
      time_updated INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE blob_ref_v2(
      session_id TEXT NOT NULL,
      message_id TEXT NOT NULL,
      blob_id TEXT NOT NULL REFERENCES blob_v2(id) ON DELETE CASCADE,
      seq INTEGER NOT NULL DEFAULT 0,
      PRIMARY KEY(session_id, message_id, blob_id)
    );
    CREATE TABLE blob(hash TEXT PRIMARY KEY, data BLOB NOT NULL);
    CREATE TABLE blob_ref(session_id TEXT NOT NULL, message_id TEXT NOT NULL, hash TEXT NOT NULL REFERENCES blob(hash) ON DELETE CASCADE);`)
  const writeDisk = (bytes: Buffer, readonly = true) => {
    const hash = sha256(bytes)
    const file = path.join(blobsDir, hash)
    writeFileSync(file, bytes)
    if (readonly) chmodSync(file, 0o400)
    return { hash, file }
  }
  return { db, dir, blobsDir, writeDisk }
}

test("blob_v2 reads, sizes, missing files, invalid hashes and legacy fallback", t => {
  const { db, writeDisk } = tempDb(t)
  const v2Bytes = Buffer.from("v2-png-bytes")
  const { hash: v2Hash } = writeDisk(v2Bytes)
  const missingHash = sha256(Buffer.from("missing-on-disk"))
  const legacyBytes = Buffer.from("legacy-sqlite-bytes")
  const legacyHash = sha256(legacyBytes)

  db.prepare("INSERT INTO blob_v2(id, session_id, hash, mime, bytes) VALUES (?,?,?,?,?)")
    .run("b_v2", "s1", v2Hash, "image/png", v2Bytes.byteLength)
  db.prepare("INSERT INTO blob_v2(id, session_id, hash, mime, bytes) VALUES (?,?,?,?,?)")
    .run("b_missing", "s1", missingHash, "image/png", 10)
  db.prepare("INSERT INTO blob(hash, data) VALUES (?,?)").run(legacyHash, legacyBytes)

  const sizes = mediaBlobSizes(db, [v2Hash, missingHash, legacyHash, "../escape", "not-hex"])
  assert(sizes)
  assert.equal(sizes.get(v2Hash), v2Bytes.byteLength)
  assert.equal(sizes.has(missingHash), false)
  assert.equal(sizes.get(legacyHash), legacyBytes.byteLength)
  assert.equal(sizes.size, 2)

  assert.equal(mediaBlobBase64(db, v2Hash, v2Bytes.byteLength), v2Bytes.toString("base64"))
  assert.equal(mediaBlobBase64(db, v2Hash, v2Bytes.byteLength - 1), undefined)
  assert.equal(mediaBlobBase64(db, missingHash, 1024), undefined)
  assert.equal(mediaBlobBase64(db, legacyHash, 1024), legacyBytes.toString("base64"))
  assert.equal(mediaBlobBase64(db, "../escape", 1024), undefined)

  const msg = {
    content: [{
      type: "tool",
      id: "t1",
      name: "read",
      state: {
        status: "completed",
        input: {},
        content: [
          { type: "file", mime: "image/png", name: "ok.png", uri: `media:${v2Hash}` },
          { type: "file", mime: "image/png", name: "gone.png", uri: `media:${missingHash}` },
          { type: "file", mime: "image/png", name: "old.png", uri: `media:${legacyHash}` },
        ],
      },
    }],
  }
  const projected = projectStoredMedia(db, msg, Buffer.byteLength(JSON.stringify(msg)), 1024 * 1024)
  assert.equal(projected.status, "ok")
  if (projected.status === "ok") {
    assert.deepEqual(projected.data.content[0].state.content, [
      { type: "file", mime: "image/png", name: "ok.png", uri: `data:image/png;base64,${v2Bytes.toString("base64")}` },
      { type: "text", text: "[media unavailable: gone.png (image/png)]" },
      { type: "file", mime: "image/png", name: "old.png", uri: `data:image/png;base64,${legacyBytes.toString("base64")}` },
    ])
  }
})

test("blob_v2 on :memory: database fails closed as unsupported", () => {
  const db = new DatabaseSync(":memory:")
  try {
    db.exec("CREATE TABLE blob_v2(id TEXT PRIMARY KEY, hash TEXT NOT NULL); CREATE TABLE blob_ref_v2(session_id TEXT, message_id TEXT, blob_id TEXT);")
    const hash = sha256(Buffer.from("mem"))
    db.prepare("INSERT INTO blob_v2 VALUES('b1', ?)").run(hash)
    assert.equal(mediaBlobSizes(db, [hash]), undefined)
    const msg = { files: [{ mime: "image/png", uri: `media:${hash}` }] }
    assert.deepEqual(projectStoredMedia(db, msg, 100, 1024), { status: "unsupported" })
    assert.equal(canReleaseMedia(db, msg), false)
  } finally {
    db.close()
  }
})

test("ownedMediaBlob checks blob_ref_v2 ownership, size bounds and legacy fallback", t => {
  const { db, writeDisk } = tempDb(t)
  const bytes = Buffer.from("owned-v2-file")
  const { hash } = writeDisk(bytes)
  db.prepare("INSERT INTO blob_v2(id, session_id, hash, mime, bytes) VALUES ('b1','s1',?,'application/octet-stream',?)")
    .run(hash, bytes.byteLength)
  db.prepare("INSERT INTO blob_ref_v2(session_id, message_id, blob_id, seq) VALUES ('s1','m1','b1',1)").run()

  assert.equal(ownedMediaBlob(db, "foreign", "m1", hash, true, 1024), undefined)
  assert.deepEqual(ownedMediaBlob(db, "s1", "m1", hash, false, 1024), { size: bytes.byteLength })
  const loaded = ownedMediaBlob(db, "s1", "m1", hash, true, bytes.byteLength)
  assert.equal(loaded?.size, bytes.byteLength)
  assert.deepEqual(loaded?.data, bytes)
  const tooLarge = ownedMediaBlob(db, "s1", "m1", hash, true, bytes.byteLength - 1)
  assert.equal(tooLarge?.size, bytes.byteLength)
  assert.equal(tooLarge?.data, undefined)
})

test("releaseDroppedMedia and reclaimReleasedMedia preserve shared hashes, standalone blob_v2 rows, and open transactions", t => {
  const { db, writeDisk } = tempDb(t)
  const priv = writeDisk(Buffer.from("private-v2"))
  const shared = writeDisk(Buffer.from("shared-between-sessions"))
  const sameMsg = writeDisk(Buffer.from("shared-between-messages"))
  const standalone = writeDisk(Buffer.from("standalone-same-hash"))

  const insertBlob = db.prepare("INSERT INTO blob_v2(id, session_id, hash, mime, bytes) VALUES (?,?,?,'image/png',10)")
  const insertRef = db.prepare("INSERT INTO blob_ref_v2(session_id, message_id, blob_id, seq) VALUES (?,?,?,1)")
  // Private to s1/m1
  insertBlob.run("b_priv", "s1", priv.hash)
  insertRef.run("s1", "m1", "b_priv")
  // Same hash in two sessions (two blob_v2 rows)
  insertBlob.run("b_sh1", "s1", shared.hash)
  insertRef.run("s1", "m1", "b_sh1")
  insertBlob.run("b_sh2", "s2", shared.hash)
  insertRef.run("s2", "m2", "b_sh2")
  // Same blob_v2 row referenced by two messages in s1
  insertBlob.run("b_two", "s1", sameMsg.hash)
  insertRef.run("s1", "m1", "b_two")
  insertRef.run("s1", "m2", "b_two")
  // Unrelated standalone blob_v2 row with NO blob_ref_v2, sharing the exact same hash as s1/m1's blob
  insertBlob.run("b_ref_st", "s1", standalone.hash)
  insertRef.run("s1", "m1", "b_ref_st")
  insertBlob.run("b_standalone", "s1", standalone.hash)

  const before = {
    content: [priv.hash, shared.hash, sameMsg.hash, standalone.hash].map((hash, i) => ({
      type: "tool",
      id: `t${i}`,
      name: "read",
      state: { status: "completed", input: {}, content: [{ type: "file", mime: "image/png", uri: `media:${hash}` }] },
    })),
  }
  const after = { content: [] }

  // Release inside a transaction that rolls back: disk files stay intact.
  db.exec("BEGIN IMMEDIATE")
  const rolledBack = releaseDroppedMedia(db, "s1", "m1", before, after)
  assert(rolledBack.includes(priv.hash))
  reclaimReleasedMedia(db, rolledBack) // Guarded by db.isTransaction: must do nothing!
  assert.equal(existsSync(priv.file), true, "disk file is never unlinked inside an open transaction")
  db.exec("ROLLBACK")
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_priv'").get()!.n, 1)

  // Commit the release, then reclaim post-COMMIT.
  db.exec("BEGIN IMMEDIATE")
  const released = releaseDroppedMedia(db, "s1", "m1", before, after)
  db.exec("COMMIT")
  reclaimReleasedMedia(db, released)

  // Private blob row and read-only disk file are removed.
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_priv'").get()!.n, 0)
  assert.equal(existsSync(priv.file), false, "read-only private blob file is unlinked post-COMMIT")

  // Shared-hash across two sessions: s1's row is gone, s2's row and shared disk file survive.
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_sh1'").get()!.n, 0)
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_sh2'").get()!.n, 1)
  assert.equal(existsSync(shared.file), true)

  // Shared blob_v2 row across two messages: row and file survive.
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_two'").get()!.n, 1)
  assert.equal(existsSync(sameMsg.file), true)

  // Standalone blob_v2 row (no ref) and its disk file survive untouched.
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_ref_st'").get()!.n, 0)
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_standalone'").get()!.n, 1)
  assert.equal(existsSync(standalone.file), true)

  // Reclaiming an already-removed file does not throw.
  reclaimReleasedMedia(db, [priv.hash])
})

test("canReleaseMedia and releaseTrimmedMedia fail closed on partial, drifted or unresolved-dir blob schemas", () => {
  const hash = "a".repeat(64)
  const withMedia = { content: [{ type: "tool", state: { status: "completed", content: [{ type: "file", mime: "image/png", name: "a.png", uri: `media:${hash}` }] } }] }

  const cases: Array<{ label: string; sql: string; pattern: RegExp }> = [
    {
      label: "partial blob_v2 without blob_ref_v2",
      sql: "CREATE TABLE blob_v2(id TEXT PRIMARY KEY, hash TEXT NOT NULL); CREATE TABLE session_message(id TEXT, session_id TEXT, seq INTEGER);",
      pattern: /Unsupported blob_v2 storage/,
    },
    {
      label: "both v2 tables present with drifted columns",
      sql: "CREATE TABLE blob_v2(id TEXT PRIMARY KEY, digest TEXT NOT NULL); CREATE TABLE blob_ref_v2(session_id TEXT, msg_id TEXT, blob_id TEXT); CREATE TABLE session_message(id TEXT, session_id TEXT, seq INTEGER);",
      pattern: /Unsupported blob_v2 storage/,
    },
    {
      label: "drifted v2 tables in a mixed legacy database",
      sql: "CREATE TABLE blob(hash TEXT PRIMARY KEY, data BLOB NOT NULL); CREATE TABLE blob_ref(session_id TEXT, message_id TEXT, hash TEXT); CREATE TABLE blob_v2(id TEXT PRIMARY KEY, digest TEXT NOT NULL); CREATE TABLE blob_ref_v2(session_id TEXT, msg_id TEXT, blob_id TEXT); CREATE TABLE session_message(id TEXT, session_id TEXT, seq INTEGER);",
      pattern: /Unsupported blob_v2 storage/,
    },
    {
      label: "valid v2 tables without resolvable blobsDir (:memory:)",
      sql: "CREATE TABLE blob_v2(id TEXT PRIMARY KEY, hash TEXT NOT NULL); CREATE TABLE blob_ref_v2(session_id TEXT, message_id TEXT, blob_id TEXT); CREATE TABLE session_message(id TEXT, session_id TEXT, seq INTEGER);",
      pattern: /Unsupported blob_v2 storage/,
    },
    {
      label: "partial legacy blob without blob_ref",
      sql: "CREATE TABLE blob(hash TEXT PRIMARY KEY, data BLOB NOT NULL); CREATE TABLE session_message(id TEXT, session_id TEXT, seq INTEGER);",
      pattern: /Unsupported legacy blob storage/,
    },
    {
      label: "drifted legacy blob and blob_ref",
      sql: "CREATE TABLE blob(digest TEXT PRIMARY KEY); CREATE TABLE blob_ref(session_id TEXT); CREATE TABLE session_message(id TEXT, session_id TEXT, seq INTEGER);",
      pattern: /Unsupported legacy blob storage/,
    },
  ]

  for (const { label, sql, pattern } of cases) {
    const db = new DatabaseSync(":memory:")
    try {
      db.exec(sql)
      assert.equal(mediaBlobSizes(db, [hash]), undefined, `mediaBlobSizes must refuse: ${label}`)
      assert.equal(mediaBlobBase64(db, hash, 1024), undefined, `mediaBlobBase64 must refuse: ${label}`)
      assert.equal(ownedMediaBlob(db, "s", "m", hash, true, 1024), undefined, `ownedMediaBlob must refuse: ${label}`)
      assert.deepEqual(projectStoredMedia(db, withMedia, 100, 1024), { status: "unsupported" }, `projectStoredMedia must refuse: ${label}`)
      assert.equal(canReleaseMedia(db, withMedia), false, `canReleaseMedia must refuse: ${label}`)
      assert.throws(() => releaseDroppedMedia(db, "s", "m", withMedia, { content: [] }), pattern, `releaseDroppedMedia must throw: ${label}`)
      assert.throws(() => releaseTrimmedMedia(db, "s", 10, "session_id=? AND seq<?"), pattern, `releaseTrimmedMedia must throw: ${label}`)
    } finally {
      db.close()
    }
  }
})

test("blob_v2 resolves <XDG_DATA_HOME>/opencode/blobs when OPENCODE_DB relocates the database", () => {
  const root = mkdtempSync(path.join(tmpdir(), "codenomad-media-blob-env-"))
  const dbFile = path.join(root, "relocated.db")
  const xdgData = path.join(root, "xdg-data")
  const blobsDir = path.join(xdgData, "opencode", "blobs")
  mkdirSync(blobsDir, { recursive: true })
  const prevDb = process.env.OPENCODE_DB
  const prevXdg = process.env.XDG_DATA_HOME
  process.env.OPENCODE_DB = dbFile
  process.env.XDG_DATA_HOME = xdgData
  const db = new DatabaseSync(dbFile)
  try {
    db.exec(`CREATE TABLE blob_v2(id TEXT PRIMARY KEY, session_id TEXT, hash TEXT NOT NULL, mime TEXT NOT NULL, bytes INTEGER NOT NULL);
      CREATE TABLE blob_ref_v2(session_id TEXT NOT NULL, message_id TEXT NOT NULL, blob_id TEXT NOT NULL, seq INTEGER NOT NULL);`)
    const bytes = Buffer.from("relocated-db-blob")
    const hash = createHash("sha256").update(bytes).digest("hex")
    const file = path.join(blobsDir, hash)
    writeFileSync(file, bytes)
    chmodSync(file, 0o400)
    db.prepare("INSERT INTO blob_v2 VALUES ('b1','s1',?,'image/png',?)").run(hash, bytes.byteLength)
    db.prepare("INSERT INTO blob_ref_v2 VALUES ('s1','m1','b1',1)").run()

    assert.deepEqual(mediaBlobSizes(db, [hash]), new Map([[hash, bytes.byteLength]]))
    assert.equal(mediaBlobBase64(db, hash, 1024), bytes.toString("base64"))
    assert.deepEqual(ownedMediaBlob(db, "s1", "m1", hash, true, 1024), { size: bytes.byteLength, data: bytes })

    const before = { content: [{ type: "tool", state: { status: "completed", content: [{ type: "file", mime: "image/png", name: "a.png", uri: `media:${hash}` }] } }] }
    db.exec("BEGIN IMMEDIATE")
    const released = releaseDroppedMedia(db, "s1", "m1", before, { content: [] })
    db.exec("COMMIT")
    reclaimReleasedMedia(db, released)
    assert.equal(existsSync(file), false, "reclaims blob under XDG_DATA_HOME/opencode/blobs")
  } finally {
    db.close()
    if (prevDb === undefined) delete process.env.OPENCODE_DB; else process.env.OPENCODE_DB = prevDb
    if (prevXdg === undefined) delete process.env.XDG_DATA_HOME; else process.env.XDG_DATA_HOME = prevXdg
    rmSync(root, { recursive: true, force: true })
  }
})
