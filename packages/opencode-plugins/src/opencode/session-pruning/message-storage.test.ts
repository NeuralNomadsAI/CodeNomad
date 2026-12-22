import assert from "node:assert/strict"
import { test } from "node:test"
import { DatabaseSync } from "node:sqlite"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { createHash } from "node:crypto"
import { messageStorage } from "./message-storage"
import { queryHistoryPage } from "./history-store"
import { queryRankedHistory } from "./history-ranked-store"
import { readNavigationWindow } from "./navigation-store"
import { readSessionOutline } from "./outline-index"
import { readOutlinePreviews } from "./outline-preview"
import { listSessionAssets } from "./assets-store"
import { pruneBatchSlice, pruneTransaction } from "./transaction"
import { previewContent } from "./planner"
import { projectStoredMedia } from "./media-blob"
import { openFixture } from "./assets-gallery-fixture"

const signal = () => new AbortController().signal
const partTable = `CREATE TABLE session_part(message_id TEXT NOT NULL,session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,
  type TEXT NOT NULL,call_id TEXT,time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,
  PRIMARY KEY(message_id,ordinal));`
const content = [
  { type: "text", text: "Split needle answer", time: { created: 1, completed: 2 } },
  { type: "tool", id: "call_read", name: "read", state: { status: "completed", input: {}, content: [{ type: "text", text: "technical needle" }], metadata: {} }, time: { created: 3, completed: 4 } },
  { type: "reasoning", text: "private reasoning", time: { created: 5, completed: 6 } },
  { type: "text", text: "Inline tail", time: { created: 7, completed: 8 } },
]
function split(db: DatabaseSync, count: number, messageID = "m") {
  const row = db.prepare("SELECT session_id,data FROM session_message WHERE id=?").get(messageID)!
  const data = JSON.parse(String(row.data))
  const insert = db.prepare("INSERT INTO session_part VALUES(?,?,?,?,?,?,?,?)")
  data.content.slice(0, count).forEach((part: any, index: number) => insert.run(messageID, row.session_id, index, part.type, part.id ?? null, 1, 1, JSON.stringify(part)))
  db.prepare("UPDATE session_message SET data=? WHERE id=?").run(JSON.stringify({ ...data, content: data.content.slice(count) }), messageID)
}
function fixture(t: test.TestContext) {
  const db = new DatabaseSync(":memory:")
  t.after(() => db.close())
  db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,parent_id TEXT,title TEXT,metadata TEXT,revert TEXT);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT);
    CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER); ${partTable}`)
  const directory = path.resolve("split-fixture").replaceAll("\\", "/")
  db.prepare("INSERT INTO session_v2 VALUES('s',?,'project',NULL,NULL,'Title','{}',NULL)").run(directory)
  db.prepare("INSERT INTO session_message VALUES('m','s','assistant',1,1,1,?)").run(JSON.stringify({ time: { created: 1, completed: 9 }, metadata: { keep: true }, content }))
  const scope = { sessionID: "s", directory, projectID: "project" }
  const read = () => JSON.parse(String(db.prepare(`SELECT data FROM ${messageStorage(db).table} WHERE id='m'`).get()!.data))
  return { db, scope, read }
}

test("inline, split and mixed messages share history, ranked search, navigation and outline positions", async t => {
  for (const count of [0, 2, 4]) {
    const f = fixture(t)
    split(f.db, count)
    f.db.exec("UPDATE session_part SET ordinal=10+2*ordinal")
    assert.deepEqual(f.read().content, content)
    const literal = await queryHistoryPage(f.db, f.scope, { purpose: "search", query: "split needle", includeTechnical: false }, signal())
    assert.equal(literal.hits.length, 1)
    assert.equal(literal.hits[0].partIndex, 0)
    const ranked = await queryRankedHistory(f.db, f.scope, { version: 1, query: "split needle", includeTechnical: false, limit: 10 }, signal(), async () => "owned")
    assert.equal(ranked.hits.length, 1)
    const window = await readNavigationWindow(f.db, f.scope, { kind: "oldest" }, signal())
    assert.equal(window.status, "window")
    if (window.status === "window") assert.deepEqual(window.messages[0].content, content)
    const outline = await readSessionOutline(f.db, f.scope, undefined, signal(), -1, [], true)
    assert.equal(outline.status, "outline")
    if (outline.status === "outline") assert.deepEqual(
      [outline.entries[0].tools, outline.entries[0].reasoning, outline.entries[0].text, outline.entries[0].layout], [1, 1, 2, "TXRT"])
    const previews = await readOutlinePreviews(f.db, f.scope, ["m"], signal())
    assert.equal(previews.status, "previews")
    if (previews.status === "previews") assert.match(previews.entries[0].text, /Split needle answer[\s\S]*Inline tail/)
  }
})

test("history skips a malformed mixed inline tail without losing other messages", async t => {
  const f = fixture(t)
  split(f.db, 1)
  f.db.prepare("INSERT INTO session_message VALUES('ok','s','user',0,1,1,?)").run(JSON.stringify({ text: "needle" }))
  f.db.prepare("UPDATE session_message SET data=? WHERE id='m'").run(JSON.stringify({ content: ["scalar"] }))
  const hits: string[] = []
  let cursor: string | undefined, skipped = 0
  do {
    const page = await queryHistoryPage(f.db, f.scope, { purpose: "search", query: "needle", includeTechnical: false, cursor }, signal())
    hits.push(...page.hits.map(h => h.messageID))
    skipped += page.skipped
    cursor = page.cursor ?? undefined
  } while (cursor)
  assert.equal(skipped, 1)
  assert.deepEqual(hits, ["ok"])
})

test("history skips a mixed tail containing a JSON string masquerading as a part", async t => {
  const f = fixture(t)
  split(f.db, 1)
  const encoded = JSON.stringify({ type: "text", text: "invented" })
  f.db.prepare("UPDATE session_message SET data=? WHERE id='m'").run(JSON.stringify({ content: [encoded] }))
  const page = await queryHistoryPage(f.db, f.scope, { purpose: "search", query: "invented", includeTechnical: true }, signal())
  assert.deepEqual(page.hits, [])
  assert.equal(page.skipped, 1)
})

test("split pruning preserves retained bytes, native ordinals and inline tail, with atomic replay receipts", t => {
  const f = fixture(t)
  split(f.db, 3)
  const before = f.db.prepare("SELECT ordinal,data FROM session_part ORDER BY ordinal").all()
  const preview = previewContent(f.read())
  assert.equal(preview.status, "preview")
  if (preview.status !== "preview") return
  const request = { sessionID: "s", messageID: "m", revision: preview.revision, indexes: [1, 2] }
  const result = pruneTransaction(f.db, request, () => undefined, "receipt/")
  assert.equal(result.status, "pruned")
  assert.deepEqual(f.read().content, [content[0], content[3]])
  assert.deepEqual(f.db.prepare("SELECT ordinal,data FROM session_part ORDER BY ordinal").all(), [before[0]])
  assert.deepEqual(JSON.parse(String(f.db.prepare("SELECT data FROM session_message").get()!.data)).content, [content[3]])
  assert.deepEqual(pruneTransaction(f.db, request, () => undefined, "receipt/"), result)
  assert.deepEqual(f.read().content, [content[0], content[3]])
  assert.equal(f.read().metadata.keep, true)
})

test("a failed inline CAS rolls back split deletion and receipt together", t => {
  const f = fixture(t)
  split(f.db, 3)
  const before = f.read(), rows = f.db.prepare("SELECT * FROM session_part ORDER BY ordinal").all()
  const preview = previewContent(before)
  assert.equal(preview.status, "preview")
  if (preview.status !== "preview") return
  const proxy = new Proxy(f.db, { get(db, name) {
    if (name === "prepare") return (sql: string) => sql.startsWith("UPDATE session_message SET data=json_set")
      ? { run: () => ({ changes: 0 }) } : db.prepare(sql)
    const value = Reflect.get(db, name, db)
    return typeof value === "function" ? value.bind(db) : value
  } })
  assert.deepEqual(pruneTransaction(proxy, { sessionID: "s", messageID: "m", revision: preview.revision, indexes: [1] }, () => undefined, "receipt/"), { status: "blocked", reason: "conflict" })
  assert.deepEqual(f.db.prepare("SELECT * FROM session_part ORDER BY ordinal").all(), rows)
  assert.deepEqual(f.read(), before)
  assert.equal(f.db.prepare("SELECT count(*) AS n FROM kv").get()!.n, 0)
})

test("part-only edits invalidate a pruning revision even when the inline envelope is unchanged", t => {
  const f = fixture(t)
  split(f.db, 3)
  const preview = previewContent(f.read())
  assert.equal(preview.status, "preview")
  if (preview.status !== "preview") return
  const inline = f.db.prepare("SELECT data FROM session_message").get()!.data
  f.db.prepare("UPDATE session_part SET data=json_set(data,'$.text','changed reasoning') WHERE ordinal=2").run()
  const rows = f.db.prepare("SELECT * FROM session_part ORDER BY ordinal").all()
  assert.deepEqual(pruneTransaction(f.db, { sessionID: "s", messageID: "m", revision: preview.revision, indexes: [2] }, () => undefined), { status: "blocked", reason: "conflict" })
  assert.deepEqual(f.db.prepare("SELECT * FROM session_part ORDER BY ordinal").all(), rows)
  assert.equal(f.db.prepare("SELECT data FROM session_message").get()!.data, inline)
})

test("foreign ownership and mismatched tool identity fail closed; unknown table shapes are refused", async t => {
  for (const mutation of ["session_id='foreign'", "call_id='wrong'"]) {
    const f = fixture(t)
    split(f.db, 3)
    f.db.exec(`UPDATE session_part SET ${mutation} WHERE ordinal=1`)
    assert.equal((await readNavigationWindow(f.db, f.scope, { kind: "oldest" }, signal())).status, "blocked")
    assert.deepEqual(await readSessionOutline(f.db, f.scope, undefined, signal(), -1, [], true),
      { status: "blocked", reason: "unsupported_storage" })
  }
  const nonAssistant = fixture(t)
  split(nonAssistant.db, 1)
  nonAssistant.db.exec("UPDATE session_message SET type='user'")
  assert.deepEqual(await readSessionOutline(nonAssistant.db, nonAssistant.scope, undefined, signal(), -1, [], true),
    { status: "blocked", reason: "unsupported_storage" })
  const f = fixture(t)
  f.db.exec("DROP TABLE session_part; CREATE TABLE session_part(data TEXT)")
  assert.throws(() => messageStorage(f.db), /Unsupported native part storage/)
})

test("split pruning releases only dropped message media refs and preserves blobs shared by another owner", t => {
  for (const shared of [false, true]) {
    const f = fixture(t), bytes = Buffer.from("synthetic image"), hash = createHash("sha256").update(bytes).digest("hex")
    f.db.exec("CREATE TABLE blob(hash TEXT PRIMARY KEY,data BLOB); CREATE TABLE blob_ref(session_id TEXT,message_id TEXT,hash TEXT)")
    f.db.prepare("INSERT INTO blob VALUES(?,?)").run(hash, bytes)
    f.db.prepare("INSERT INTO blob_ref VALUES('s','m',?)").run(hash)
    if (shared) f.db.prepare("INSERT INTO blob_ref VALUES('other','other',?)").run(hash)
    const data = f.read()
    data.content[1].state.content = [{ type: "file", mime: "image/png", name: "image.png", uri: `media:${hash}` }]
    f.db.prepare("UPDATE session_message SET data=?").run(JSON.stringify(data))
    split(f.db, 3)
    const stored = f.read(), projection = projectStoredMedia(f.db, stored, Buffer.byteLength(JSON.stringify(stored)), 16 * 1024 * 1024)
    assert.equal(projection.status, "ok")
    if (projection.status !== "ok") continue
    const preview = previewContent(projection.data)
    assert.equal(preview.status, "preview")
    if (preview.status !== "preview") continue
    const result = pruneTransaction(f.db, { sessionID: "s", messageID: "m", revision: preview.revision, indexes: [1] }, () => undefined)
    assert.equal(result.status, "pruned")
    assert.equal(f.db.prepare("SELECT count(*) AS n FROM blob_ref WHERE message_id='m'").get()!.n, 0)
    assert.equal(f.db.prepare("SELECT count(*) AS n FROM blob").get()!.n, shared ? 1 : 0)
    assert.deepEqual(f.read().content, [content[0], content[2], content[3]])
  }
})

test("pruneBatchSlice reclaims committed blob_v2 disk files post-COMMIT while savepoint rollback preserves rolled-back files", t => {
  const dir = mkdtempSync(path.join(tmpdir(), "codenomad-batch-v2-"))
  const blobsDir = path.join(dir, "blobs")
  mkdirSync(blobsDir, { recursive: true })
  const db = new DatabaseSync(path.join(dir, "opencode.db"))
  t.after(() => {
    db.close()
    rmSync(dir, { recursive: true, force: true })
  })
  db.exec(`PRAGMA foreign_keys = ON;
    CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,parent_id TEXT,title TEXT,metadata TEXT,revert TEXT);
    INSERT INTO session_v2 VALUES('s','/repo','p',NULL,NULL,'T',NULL,NULL);
    CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT);
    CREATE TABLE blob_v2(id TEXT PRIMARY KEY,session_id TEXT,hash TEXT NOT NULL,mime TEXT NOT NULL,bytes INTEGER NOT NULL);
    CREATE TABLE blob_ref_v2(session_id TEXT NOT NULL,message_id TEXT NOT NULL,blob_id TEXT NOT NULL REFERENCES blob_v2(id) ON DELETE CASCADE,seq INTEGER NOT NULL,
      PRIMARY KEY(session_id,message_id,blob_id));`)
  const writeBlob = (label: string) => {
    const bytes = Buffer.from(label)
    const hash = createHash("sha256").update(bytes).digest("hex")
    const file = path.join(blobsDir, hash)
    writeFileSync(file, bytes)
    chmodSync(file, 0o400)
    return { hash, file, bytes: bytes.byteLength }
  }
  const okBlob = writeBlob("committed-item")
  const rolledBlob = writeBlob("rolled-back-item")
  const makeMsg = (hash: string) => ({
    time: { created: 1, completed: 9 },
    content: [
      { type: "text", text: "Answer", time: { created: 1, completed: 2 } },
      { type: "tool", id: "call_1", name: "read", state: { status: "completed", input: {}, content: [{ type: "file", mime: "image/png", name: "a.png", uri: `media:${hash}` }], metadata: {} }, time: { created: 3, completed: 4 } },
    ],
  })
  const okMsg = makeMsg(okBlob.hash), rolledMsg = makeMsg(rolledBlob.hash)
  db.prepare("INSERT INTO session_message VALUES ('m_ok','s','assistant',1,1,1,?)").run(JSON.stringify(okMsg))
  db.prepare("INSERT INTO session_message VALUES ('m_fail','s','assistant',2,1,1,?)").run(JSON.stringify(rolledMsg))
  db.prepare("INSERT INTO blob_v2 VALUES ('b_ok','s',?,'image/png',?),('b_fail','s',?,'image/png',?)")
    .run(okBlob.hash, okBlob.bytes, rolledBlob.hash, rolledBlob.bytes)
  db.prepare("INSERT INTO blob_ref_v2 VALUES ('s','m_ok','b_ok',1),('s','m_fail','b_fail',2)").run()

  // Trigger drops the receipt for m_fail after releaseDroppedMedia ran inside SAVEPOINT prune_item, forcing savepoint rollback.
  db.exec(`CREATE TRIGGER block_second_receipt BEFORE INSERT ON kv WHEN instr(NEW.value, '"m_fail"') > 0
    BEGIN SELECT RAISE(IGNORE); END;`)

  const rev = (msg: any) => {
    const p = projectStoredMedia(db, msg, Buffer.byteLength(JSON.stringify(msg)), 16 * 1024 * 1024)
    assert.equal(p.status, "ok")
    const prev = previewContent(p.status === "ok" ? p.data : msg)
    assert.equal(prev.status, "preview")
    return prev.status === "preview" ? prev.revision : ""
  }

  const slice = pruneBatchSlice(db, "s", [
    { messageID: "m_ok", revision: rev(okMsg) },
    { messageID: "m_fail", revision: rev(rolledMsg) },
  ], 0, () => undefined, "receipt/", { maxMs: Number.POSITIVE_INFINITY })

  assert.equal(slice.blocked, undefined)
  assert.equal(slice.entries[0]?.result.status, "pruned")
  assert.deepEqual(slice.entries[1]?.result, { status: "blocked", reason: "unsupported_storage" })
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_ok'").get()!.n, 0)
  assert.equal(existsSync(okBlob.file), false, "committed savepoint's blob_v2 file is reclaimed post-COMMIT")
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_v2 WHERE id='b_fail'").get()!.n, 1)
  assert.equal(db.prepare("SELECT count(*) AS n FROM blob_ref_v2 WHERE message_id='m_fail'").get()!.n, 1)
  assert.equal(existsSync(rolledBlob.file), true, "rolled-back savepoint's blob_v2 disk file is preserved")
})

test("plain and blob-backed image galleries retain targets, pixels and provenance with mixed storage", async t => {
  for (const kind of ["plain", "blob"] as const) {
    const f = openFixture(kind)
    t.after(f.close)
    const before = await f.walk(true)
    const image = before.all.find(entry => entry.kind === "image")!
    assert(image.kind === "image")
    const pixels = await f.read(image.target), reference = await f.reference(image.target)
    f.raw.exec(partTable)
    for (const row of f.raw.prepare("SELECT id,data FROM session_message WHERE type='assistant'").all()) {
      const n = JSON.parse(String(row.data)).content.length
      split(f.raw, Math.max(1, n - 1), String(row.id))
    }
    assert.deepEqual(await f.walk(true), before)
    assert.deepEqual(await f.read(image.target), pixels)
    assert.deepEqual(await f.reference(image.target), reference)
    assert.equal((await listSessionAssets(f.db, f.scope, undefined, signal())).status, "page")
  }
})

test("split headers retain rowid seeks and do not execute JSON decoding", t => {
  const f = fixture(t)
  split(f.db, 3)
  const storage = messageStorage(f.db)
  const bytecode = f.db.prepare(`EXPLAIN SELECT ${storage.bytes()},time_updated FROM ${storage.table} WHERE id='m'`).all()
  assert(!bytecode.some(op => String(op.p4).includes("json_")), "metadata headers do not reconstruct or decode messages")
  const plan = f.db.prepare(`EXPLAIN QUERY PLAN SELECT m.rowid FROM ${storage.table} m WHERE m.rowid>? AND m.rowid<=? ORDER BY m.rowid DESC LIMIT 128`).all(0, 128)
  assert(plan.some(row => /SEARCH raw USING INTEGER PRIMARY KEY/.test(String(row.detail))))
})

test("too many small split rows are refused before aggregate JSON is built", t => {
  const f = fixture(t)
  f.db.prepare("UPDATE session_message SET data=json_set(data,'$.content',json('[]'))").run()
  const insert = f.db.prepare("INSERT INTO session_part VALUES('m','s',?,'text',NULL,1,1,?)")
  f.db.exec("BEGIN")
  for (let index = 0; index < 100_002; index++) insert.run(index, '{"type":"text","text":""}')
  f.db.exec("COMMIT")
  const storage = messageStorage(f.db)
  const row = f.db.prepare(`SELECT ${storage.bytes()} AS bytes,data FROM ${storage.table} WHERE id='m'`).get()!
  assert(Number(row.bytes) < 16 * 1024 * 1024)
  assert.equal(row.data, null)
})

test("oversized or malformed split rows cannot become empty successful reads or writes", async t => {
  const f = fixture(t)
  split(f.db, 3)
  const inline = f.db.prepare("SELECT data FROM session_message").get()!.data
  f.db.prepare("UPDATE session_part SET data=? WHERE ordinal=0").run("x".repeat(16 * 1024 * 1024 + 1))
  assert.equal((await readNavigationWindow(f.db, f.scope, { kind: "oldest" }, signal())).status, "blocked")
  assert.equal(pruneTransaction(f.db, { sessionID: "s", messageID: "m", revision: "a".repeat(64), indexes: [1] }, () => undefined).status, "blocked")
  assert.equal(f.db.prepare("SELECT data FROM session_message").get()!.data, inline)
  f.db.prepare("UPDATE session_part SET data='{}' WHERE ordinal=0").run()
  assert.equal((await readNavigationWindow(f.db, f.scope, { kind: "oldest" }, signal())).status, "blocked")
})

test("filtered windows and priorTurnUsage match identically across inline, mixed and split part storage", async t => {
  const build = (splitCount: number) => {
    const f = fixture(t)
    f.db.exec("DELETE FROM session_message")
    const insert = f.db.prepare("INSERT INTO session_message VALUES(?,?,?, ?,1,1,?)")
    insert.run("u1", "s", "user", 1, JSON.stringify({ text: "Start turn", time: { created: 1 } }))
    insert.run("a1", "s", "assistant", 2, JSON.stringify({
      time: { created: 2, completed: 3 },
      tokens: { input: 100, output: 20, reasoning: 5, cache: { read: 10, write: 2 } },
      cost: 0.01,
      content: [
        { type: "text", text: "Earlier boundary answer", time: { created: 2, completed: 3 } },
      ],
    }))
    insert.run("a2", "s", "assistant", 3, JSON.stringify({
      time: { created: 4, completed: 5 },
      tokens: { input: 200, output: 30, reasoning: 15, cache: { read: 20, write: 4 } },
      cost: 0.02,
      content: [
        { type: "reasoning", text: "hidden thought", time: { created: 4, completed: 5 } },
        { type: "tool", id: "call_r1", name: "read", state: { status: "completed", input: {}, content: [], metadata: {} }, time: { created: 4, completed: 5 } },
      ],
    }))
    insert.run("a3", "s", "assistant", 4, JSON.stringify({
      time: { created: 6, completed: 7 },
      tokens: { input: 300, output: 40, reasoning: 0, cache: { read: 30, write: 6 } },
      cost: 0.03,
      content: [
        { type: "tool", id: "call_b1", name: "bash", state: { status: "completed", input: {}, content: [], metadata: {} }, time: { created: 6, completed: 7 } },
        { type: "text", text: "Final visible answer", time: { created: 6, completed: 7 } },
      ],
    }))
    if (splitCount > 0) {
      for (const id of ["a1", "a2", "a3"]) {
        const len = JSON.parse(String(f.db.prepare("SELECT data FROM session_message WHERE id=?").get(id)!.data)).content.length
        split(f.db, Math.min(splitCount, len), id)
      }
    }
    return f
  }
  const filters = [
    { hideTools: ["read" as const], hideReasoning: true },
    { hideAllTools: true, hideReasoning: true, hideSystem: true },
  ]
  for (const filter of filters) {
    const inline = build(0)
    const expected = await readNavigationWindow(inline.db, inline.scope, { kind: "latest" }, signal(), false, filter)
    assert.equal(expected.status, "window")
    for (const splitCount of [1, 4]) {
      const candidate = build(splitCount)
      const actual = await readNavigationWindow(candidate.db, candidate.scope, { kind: "latest" }, signal(), false, filter)
      assert.deepEqual(actual, expected)
      if (actual.status === "window" && filter.hideAllTools) {
        const finalMsg = actual.messages.find(m => m.id === "a3") as any
        assert.deepEqual(finalMsg?.priorTurnUsage, {
          tokens: { input: 200, output: 30, reasoning: 15, cache: { read: 20, write: 4 } },
          cost: 0.02,
        })
      }
    }
  }
})

test("outline previews do not split UTF-16 surrogate pairs at the 4096-unit bound", async t => {
  const f = fixture(t)
  // Place a surrogate pair (U+1F600, 2 UTF-16 units) straddling offset 4096 in both prose and tool excerpts.
  const prose = "a".repeat(4095) + "\u{1F600}tail"
  const toolPrefix = "**read**\n\n"
  const toolOut = "b".repeat(4095 - toolPrefix.length) + "\u{1F600}tail"
  f.db.prepare("UPDATE session_message SET data=? WHERE id='m'").run(JSON.stringify({
    time: { created: 1, completed: 9 },
    content: [
      { type: "text", text: prose, time: { created: 1, completed: 2 } },
      { type: "tool", id: "call_1", name: "read", state: { status: "completed", input: {}, output: toolOut }, time: { created: 3, completed: 4 } },
    ],
  }))
  const previews = await readOutlinePreviews(f.db, f.scope, ["m"], signal())
  assert.equal(previews.status, "previews")
  if (previews.status === "previews") {
    assert.equal(previews.entries.length, 1)
    assert.doesNotMatch(previews.entries[0].text, /[\uD800-\uDBFF]$/)
    assert.doesNotMatch(previews.entries[0].tools, /[\uD800-\uDBFF]$/)
    assert.equal(previews.entries[0].text.length, 4095)
    assert.equal(previews.entries[0].tools.length, 4095)
    assert.doesNotMatch(JSON.stringify(previews), /\\u[dD][89abAB][0-9a-fA-F]{2}/)
  }
})

test("filtered pagination advances across >32768 hidden rows with unpainted boundary shells, priorTurnUsage, and all-hidden head/tail", async t => {
  const f = fixture(t)
  f.db.exec("DELETE FROM session_message; CREATE INDEX idx_msg_seq ON session_message(session_id, seq)")
  const hiddenSyntheticAssistant = JSON.stringify({
    time: { created: 10, completed: 20 },
    tokens: { input: 10, output: 5, reasoning: 0, cache: { read: 0, write: 0 } },
    cost: 0.01,
    content: [
      { type: "text", text: "synthetic secret", synthetic: true, time: { created: 10, completed: 12 } },
      { type: "text", text: "ignored secret", ignored: true, time: { created: 12, completed: 14 } },
      { type: "tool", id: "c", name: "read", state: { status: "completed", input: {}, content: [], metadata: {} }, time: { created: 14, completed: 20 } },
    ],
  })
  const hiddenSystem = JSON.stringify({
    time: { created: 11 },
    text: "hidden system banner",
  })
  const visibleData = (text: string) => JSON.stringify({
    time: { created: 30, completed: 40 },
    content: [{ type: "text", text, time: { created: 30, completed: 40 } }],
  })
  const insert = f.db.prepare("INSERT INTO session_message VALUES(?, 's', ?, ?, 1, 1, ?)")
  f.db.exec("BEGIN")
  // All-hidden head: seq 1..16400 (system + synthetic assistant)
  for (let seq = 1; seq <= 16400; seq++) {
    insert.run(`head-${seq}`, seq % 2 === 0 ? "system" : "assistant", seq, seq % 2 === 0 ? hiddenSystem : hiddenSyntheticAssistant)
  }
  insert.run("old-visible", "assistant", 16401, visibleData("Old visible"))
  // Multi-hop >32,768 hidden gap: seq 16402..49301 (32,900 hidden rows)
  for (let seq = 16402; seq <= 49301; seq++) {
    const isSystem = seq === 32785 || seq === 49169
    insert.run(`mid-${seq}`, isSystem ? "system" : "assistant", seq, isSystem ? hiddenSystem : hiddenSyntheticAssistant)
  }
  insert.run("new-visible", "assistant", 49302, visibleData("New visible"))
  // All-hidden tail: seq 49303..65702 (16,400 hidden rows)
  for (let seq = 49303; seq <= 65702; seq++) {
    insert.run(`tail-${seq}`, seq % 2 === 0 ? "system" : "assistant", seq, seq % 2 === 0 ? hiddenSystem : hiddenSyntheticAssistant)
  }
  f.db.exec("COMMIT")

  const assertUnpaintedShell = (msg: any) => {
    assert.equal(msg.type, "idle")
    assert.deepEqual(Object.keys(msg).sort(), ["id", "time", "type"])
    assert.deepEqual(Object.keys(msg.time), ["created"])
  }

  const filter = { hideAllTools: true, hideSystem: true }

  // 1. All-hidden tail: latest returns unpainted boundary shell, then hops reach new-visible, old-visible, and older: null.
  let cur = await readNavigationWindow(f.db, f.scope, { kind: "latest" }, signal(), false, filter)
  assert.equal(cur.status, "window")
  if (cur.status !== "window") return
  assert.equal(cur.newer, null)
  assert.equal(cur.latest, true)
  assert.equal(cur.messages.length, 1)
  assertUnpaintedShell(cur.messages[0])
  assert.ok(cur.older && "messageID" in cur.older)

  const seenVisibleBack: string[] = []
  let hops = 0
  while (cur.status === "window" && cur.older) {
    hops++
    assert.ok(hops <= 10, `too many backward hops: ${hops}`)
    const prevFirstId = cur.messages[0].id
    const reqCursor = cur.older
    const next = await readNavigationWindow(f.db, f.scope, reqCursor, signal(), false, filter)
    assert.equal(next.status, "window")
    if (next.status !== "window") return
    assert.ok(next.messages.some(m => m.id === prevFirstId), "backward hop must preserve overlap with previous first row")
    assert.notDeepEqual(next.older, reqCursor, "backward hop must advance older cursor")
    for (const msg of next.messages as any[]) {
      if (msg.id === "new-visible" || msg.id === "old-visible") {
        if (!seenVisibleBack.includes(msg.id)) seenVisibleBack.push(msg.id)
        if (msg.id === "new-visible") {
          assert.equal(msg.priorTurnUsage, undefined, "a 32,900-row gap exceeds the usage scan limit")
        }
      } else {
        assertUnpaintedShell(msg)
      }
    }
    cur = next
  }
  assert.equal(cur.status === "window" ? cur.older : "bad", null)
  assert.deepEqual(seenVisibleBack, ["new-visible", "old-visible"])

  // 2. All-hidden head: oldest returns unpainted boundary shell, then forward hops reach old-visible, new-visible, and newer: null.
  let fwd = await readNavigationWindow(f.db, f.scope, { kind: "oldest" }, signal(), false, filter)
  assert.equal(fwd.status, "window")
  if (fwd.status !== "window") return
  assert.equal(fwd.older, null)
  assert.equal(fwd.messages.length, 1)
  assertUnpaintedShell(fwd.messages[0])
  assert.ok(fwd.newer && "messageID" in fwd.newer)

  const seenVisibleFwd: string[] = []
  let fwdHops = 0
  while (fwd.status === "window" && fwd.newer) {
    fwdHops++
    assert.ok(fwdHops <= 10, `too many forward hops: ${fwdHops}`)
    const prevLastId = fwd.messages.at(-1)!.id
    const reqCursor = fwd.newer
    const next = await readNavigationWindow(f.db, f.scope, reqCursor, signal(), false, filter)
    assert.equal(next.status, "window")
    if (next.status !== "window") return
    assert.ok(next.messages.some(m => m.id === prevLastId), "forward hop must preserve overlap with previous last row")
    assert.notDeepEqual(next.newer, reqCursor, "forward hop must advance newer cursor")
    for (const msg of next.messages as any[]) {
      if (msg.id === "old-visible" || msg.id === "new-visible") {
        if (!seenVisibleFwd.includes(msg.id)) seenVisibleFwd.push(msg.id)
      } else {
        assertUnpaintedShell(msg)
      }
    }
    fwd = next
  }
  assert.equal(fwd.status === "window" ? fwd.newer : "bad", null)
  assert.deepEqual(seenVisibleFwd, ["old-visible", "new-visible"])

  // 3. Session with only hidden rows ends cleanly at older: null and newer: null with an unpainted shell.
  const onlyHidden = fixture(t)
  onlyHidden.db.exec("DELETE FROM session_message")
  onlyHidden.db.prepare("INSERT INTO session_message VALUES('sys-1', 's', 'system', 1, 1, 1, ?)").run(hiddenSystem)
  onlyHidden.db.prepare("INSERT INTO session_message VALUES('syn-2', 's', 'assistant', 2, 1, 1, ?)").run(hiddenSyntheticAssistant)
  for (const kind of ["latest", "oldest"] as const) {
    const res = await readNavigationWindow(onlyHidden.db, onlyHidden.scope, { kind }, signal(), false, filter)
    assert.equal(res.status, "window")
    if (res.status === "window") {
      assert.equal(res.messages.length, 1)
      assertUnpaintedShell(res.messages[0])
      assert.equal(res.older, null)
      assert.equal(res.newer, null)
    }
  }
})

test("filtered window trims to the exact 24 MiB budget across latest/before/after/around/oldest with and without referenceFiles", async t => {
  const f = fixture(t)
  f.db.exec("DELETE FROM session_message")
  const chunk = "x".repeat(2 * 1024 * 1024)
  const insert = f.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  f.db.exec("BEGIN")
  for (let seq = 1; seq <= 24; seq++) {
    insert.run(`big-${seq}`, seq, JSON.stringify({
      time: { created: seq, completed: seq + 1 },
      content: [{ type: "text", text: chunk, time: { created: seq, completed: seq + 1 } }],
    }))
  }
  f.db.exec("COMMIT")

  const filter = { hideAllTools: true }
  const expectedIds = Array.from({ length: 24 }, (_, i) => `big-${i + 1}`)

  for (const referenceFiles of [false, true]) {
    // Full backward walk from latest -> oldest without skips or out-of-order rows.
    const seenBack = new Set<string>()
    let page = await readNavigationWindow(f.db, f.scope, { kind: "latest" }, signal(), referenceFiles, filter)
    assert.equal(page.status, "window")
    if (page.status !== "window") return
    assert.equal(page.newer, null)
    assert.equal(page.messages.at(-1)!.id, "big-24")
    assert.ok(page.messages.length < 24 && page.older)
    page.messages.forEach(m => seenBack.add(m.id))
    let steps = 0
    while (page.older) {
      steps++
      assert.ok(steps <= 10)
      const prevFirst = page.messages[0].id
      const next = await readNavigationWindow(f.db, f.scope, page.older, signal(), referenceFiles, filter)
      assert.equal(next.status, "window")
      if (next.status !== "window") return
      assert.ok(next.messages.some(m => m.id === prevFirst), "before page must keep overlap")
      assert.ok(Buffer.byteLength(JSON.stringify({ output: next })) <= 24 * 1024 * 1024)
      next.messages.forEach(m => seenBack.add(m.id))
      page = next
    }
    assert.deepEqual([...seenBack].sort((a, b) => Number(a.slice(4)) - Number(b.slice(4))), expectedIds)

    // Full forward walk from oldest -> latest without skips.
    const seenFwd = new Set<string>()
    let fpage = await readNavigationWindow(f.db, f.scope, { kind: "oldest" }, signal(), referenceFiles, filter)
    assert.equal(fpage.status, "window")
    if (fpage.status !== "window") return
    assert.equal(fpage.older, null)
    assert.equal(fpage.messages[0].id, "big-1")
    assert.ok(fpage.messages.length < 24 && fpage.newer)
    fpage.messages.forEach(m => seenFwd.add(m.id))
    let fsteps = 0
    while (fpage.newer) {
      fsteps++
      assert.ok(fsteps <= 10)
      const prevLast = fpage.messages.at(-1)!.id
      const next = await readNavigationWindow(f.db, f.scope, fpage.newer, signal(), referenceFiles, filter)
      assert.equal(next.status, "window")
      if (next.status !== "window") return
      assert.ok(next.messages.some(m => m.id === prevLast), "after page must keep overlap")
      assert.ok(Buffer.byteLength(JSON.stringify({ output: next })) <= 24 * 1024 * 1024)
      next.messages.forEach(m => seenFwd.add(m.id))
      fpage = next
    }
    assert.deepEqual([...seenFwd].sort((a, b) => Number(a.slice(4)) - Number(b.slice(4))), expectedIds)

    // Around target in the middle fits budget and exposes both older and newer cursors.
    const around = await readNavigationWindow(f.db, f.scope, { kind: "around", messageID: "big-10" }, signal(), referenceFiles, filter)
    assert.equal(around.status, "window")
    if (around.status === "window") {
      assert.ok(around.messages.some(m => m.id === "big-10"))
      assert.ok(around.older && around.newer)
      assert.ok(Buffer.byteLength(JSON.stringify({ output: around })) <= 24 * 1024 * 1024)
    }
  }
})

test("filtered window enforces 16 MiB per-message and exact 24 MiB window bounds with priorTurnUsage", async t => {
  const filter = { hideAllTools: true }
  const hiddenStep = JSON.stringify({
    time: { created: 1, completed: 2 },
    tokens: { input: 500, output: 100, reasoning: 0, cache: { read: 10, write: 5 } },
    cost: 0.05,
    content: [{ type: "tool", id: "t1", name: "read", state: { status: "completed", input: {}, content: [], metadata: {} }, time: { created: 1, completed: 2 } }],
  })

  // 1. A message within 16 MiB that exceeds 16 MiB once priorTurnUsage is attached must block instead of emitting >16 MiB.
  const f16 = fixture(t)
  f16.db.exec("DELETE FROM session_message")
  const ins16 = f16.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  ins16.run("h1", 1, hiddenStep)
  const near16Shell = JSON.stringify({
    time: { created: 3, completed: 4 },
    content: [{ type: "text", text: "", time: { created: 3, completed: 4 } }],
  })
  const pad16 = 16 * 1024 * 1024 - Buffer.byteLength(near16Shell) - 60
  ins16.run("a16", 2, JSON.stringify({
    time: { created: 3, completed: 4 },
    content: [{ type: "text", text: "z".repeat(pad16), time: { created: 3, completed: 4 } }],
  }))
  const res16 = await readNavigationWindow(f16.db, f16.scope, { kind: "latest" }, signal(), false, filter)
  assert.deepEqual(res16, { status: "blocked", reason: "unsupported_storage" })

  // 2. Two messages totaling just under 24 MiB (23.98 MiB, well above a 128 KiB reserve) still fit together without artificial trimming.
  const f24 = fixture(t)
  f24.db.exec("DELETE FROM session_message")
  const ins24 = f24.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  const half = Math.floor((24 * 1024 * 1024 - 16 * 1024) / 2)
  ins24.run("m1", 1, JSON.stringify({
    time: { created: 1, completed: 2 },
    content: [{ type: "text", text: "a".repeat(half), time: { created: 1, completed: 2 } }],
  }))
  ins24.run("m2", 2, JSON.stringify({
    time: { created: 3, completed: 4 },
    content: [{ type: "text", text: "b".repeat(half), time: { created: 3, completed: 4 } }],
  }))
  const res24 = await readNavigationWindow(f24.db, f24.scope, { kind: "latest" }, signal(), false, filter)
  assert.equal(res24.status, "window")
  if (res24.status === "window") {
    assert.deepEqual(res24.messages.map(m => m.id), ["m1", "m2"])
    assert.equal(res24.older, null)
    assert.ok(Buffer.byteLength(JSON.stringify({ output: res24 })) <= 24 * 1024 * 1024)
  }

  // 3. When attaching priorTurnUsage pushes total bytes past 24 MiB, trim an outer row instead of dropping usage or exceeding 24 MiB.
  const fTrim = fixture(t)
  fTrim.db.exec("DELETE FROM session_message")
  const insTrim = fTrim.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  const emptyRowBytes = Buffer.byteLength(JSON.stringify({
    time: { created: 1, completed: 2 },
    content: [{ type: "text", text: "", time: { created: 1, completed: 2 } }],
    id: "t1",
    type: "assistant",
  }))
  // Leave only ~60 bytes of slack below envelope-adjusted 24 MiB so t1+t2 fit before priorTurnUsage (~105 bytes) and trim t1 after.
  const baseHalf = Math.floor((24 * 1024 * 1024 - 240 - 2 * emptyRowBytes) / 2)
  insTrim.run("t1", 1, JSON.stringify({
    time: { created: 1, completed: 2 },
    content: [{ type: "text", text: "a".repeat(baseHalf), time: { created: 1, completed: 2 } }],
  }))
  insTrim.run("th", 2, hiddenStep)
  insTrim.run("t2", 3, JSON.stringify({
    time: { created: 3, completed: 4 },
    content: [{ type: "text", text: "b".repeat(baseHalf), time: { created: 3, completed: 4 } }],
  }))
  const resTrim = await readNavigationWindow(fTrim.db, fTrim.scope, { kind: "latest" }, signal(), false, filter)
  assert.equal(resTrim.status, "window")
  if (resTrim.status === "window") {
    assert.deepEqual(resTrim.messages.map(m => m.id), ["t2"])
    assert.ok((resTrim.messages[0] as any).priorTurnUsage, "priorTurnUsage must be preserved after trimming outer row")
    assert.ok(resTrim.older)
    assert.ok(Buffer.byteLength(JSON.stringify({ output: resTrim })) <= 24 * 1024 * 1024)
  }

  // 4. When the evicted outer row itself carries priorTurnUsage smaller than the usage delta,
  //    attachPriorUsage stops trimming immediately once evicted instead of dropping the next 12 MiB row.
  const fSelfEvict = fixture(t)
  fSelfEvict.db.exec("DELETE FROM session_message")
  const insSelf = fSelfEvict.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  insSelf.run("hs", 1, hiddenStep)
  const smallRow = JSON.stringify({ time: { created: 2, completed: 3 }, content: [{ type: "text", text: "ok" }] })
  insSelf.run("r1", 2, smallRow)
  const r1WireBytes = Buffer.byteLength(JSON.stringify({ ...JSON.parse(smallRow), id: "r1", type: "assistant" }))
  const r2Shell = Buffer.byteLength(JSON.stringify({ time: { created: 4, completed: 5 }, content: [{ type: "text", text: "" }], id: "r2", type: "assistant" }))
  const r3Shell = Buffer.byteLength(JSON.stringify({ time: { created: 6, completed: 7 }, content: [{ type: "text", text: "" }], id: "r3", type: "assistant" }))
  const latestEnvelope = Buffer.byteLength(JSON.stringify({
    output: { status: "window", messages: [], older: { kind: "before", messageID: "r1" }, newer: null, resume: { kind: "latest" }, latest: false },
  }))
  const pairPayload = 24 * 1024 * 1024 - latestEnvelope - r1WireBytes - r2Shell - r3Shell - 2 - 20
  const halfPair = Math.floor(pairPayload / 2)
  insSelf.run("r2", 3, JSON.stringify({ time: { created: 4, completed: 5 }, content: [{ type: "text", text: "a".repeat(halfPair) }] }))
  insSelf.run("r3", 4, JSON.stringify({ time: { created: 6, completed: 7 }, content: [{ type: "text", text: "b".repeat(pairPayload - halfPair) }] }))
  const resSelf = await readNavigationWindow(fSelfEvict.db, fSelfEvict.scope, { kind: "latest" }, signal(), false, filter)
  assert.equal(resSelf.status, "window")
  if (resSelf.status === "window") {
    assert.deepEqual(resSelf.messages.map(m => m.id), ["r2", "r3"])
    assert.ok(resSelf.older)
    assert.ok(Buffer.byteLength(JSON.stringify({ output: resSelf })) <= 24 * 1024 * 1024)
  }

  // 5. Envelope reserve accounts for JSON-escaped row IDs and exact null cursor on latest/oldest.
  const fEsc = fixture(t)
  fEsc.db.exec("DELETE FROM session_message")
  const insEsc = fEsc.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  const escapedId = 'id"with\\many"quotes\\and\\slashes'.repeat(4)
  const escRowShell = Buffer.byteLength(JSON.stringify({ time: { created: 1, completed: 2 }, content: [{ type: "text", text: "" }], id: escapedId, type: "assistant" }))
  const escExactEnv = Buffer.byteLength(JSON.stringify({
    output: { status: "window", messages: [], older: { kind: "before", messageID: escapedId }, newer: null, resume: { kind: "latest" }, latest: false },
  }))
  const escHalf = Math.floor((24 * 1024 * 1024 - escExactEnv - 2 * escRowShell - 1) / 2)
  insEsc.run(escapedId, 1, JSON.stringify({ time: { created: 1, completed: 2 }, content: [{ type: "text", text: "a".repeat(escHalf) }] }))
  insEsc.run("m-end", 2, JSON.stringify({ time: { created: 3, completed: 4 }, content: [{ type: "text", text: "b".repeat(escHalf) }] }))
  const resEsc = await readNavigationWindow(fEsc.db, fEsc.scope, { kind: "latest" }, signal(), false, filter)
  assert.equal(resEsc.status, "window")
  if (resEsc.status === "window") {
    assert.deepEqual(resEsc.messages.map(m => m.id), [escapedId, "m-end"])
    assert.ok(Buffer.byteLength(JSON.stringify({ output: resEsc })) <= 24 * 1024 * 1024)
  }

  // 6. Anchor + sole neighbor exceeding 24 MiB blocks cleanly with unsupported_storage on before/after.
  const fBlock = fixture(t)
  fBlock.db.exec("DELETE FROM session_message")
  const insBlock = fBlock.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  const big13 = "m".repeat(13 * 1024 * 1024)
  insBlock.run("b1", 1, JSON.stringify({ time: { created: 1, completed: 2 }, content: [{ type: "text", text: big13 }] }))
  insBlock.run("b2", 2, JSON.stringify({ time: { created: 3, completed: 4 }, content: [{ type: "text", text: big13 }] }))
  assert.deepEqual(
    await readNavigationWindow(fBlock.db, fBlock.scope, { kind: "before", messageID: "b2" }, signal(), false, filter),
    { status: "blocked", reason: "unsupported_storage" },
  )
  assert.deepEqual(
    await readNavigationWindow(fBlock.db, fBlock.scope, { kind: "after", messageID: "b1" }, signal(), false, filter),
    { status: "blocked", reason: "unsupported_storage" },
  )

  // 7. referenceFiles before/after reserves rows[cut] first over the 64 MiB input budget, returning
  //    unsupported_storage (never conflict) when earlier/later rows cannot also fit.
  const fRef = fixture(t)
  fRef.db.exec("DELETE FROM session_message")
  const insRef = fRef.db.prepare("INSERT INTO session_message VALUES(?, 's', 'user', ?, 1, 1, ?)")
  const bigUser35 = JSON.stringify({
    time: { created: 1 },
    text: "u",
    files: [{ name: "a.bin", mime: "application/octet-stream", data: "A".repeat(35 * 1024 * 1024) }],
  })
  insRef.run("u1", 1, bigUser35)
  insRef.run("u2", 2, bigUser35)
  assert.deepEqual(
    await readNavigationWindow(fRef.db, fRef.scope, { kind: "before", messageID: "u2" }, signal(), true, filter),
    { status: "blocked", reason: "unsupported_storage" },
  )
  assert.deepEqual(
    await readNavigationWindow(fRef.db, fRef.scope, { kind: "after", messageID: "u1" }, signal(), true, filter),
    { status: "blocked", reason: "unsupported_storage" },
  )
})

test("messageStorage caches schema across separate DatabaseSync openings and invalidates on schema_version change", t => {
  const dir = mkdtempSync(path.join(tmpdir(), "cn-ms-cache-"))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  const dbPath = path.join(dir, "store.sqlite")

  const spy = (db: DatabaseSync) => {
    const queries: string[] = []
    const proxy = new Proxy(db, {
      get(target, prop) {
        if (prop === "prepare") {
          return (sql: string) => {
            queries.push(sql)
            return target.prepare(sql)
          }
        }
        const value = Reflect.get(target, prop, target)
        return typeof value === "function" ? value.bind(target) : value
      },
    })
    return { proxy, queries }
  }

  // First open: schema with session_part -> cold miss inspects sqlite_schema and table_info.
  const db1 = new DatabaseSync(dbPath)
  try {
    db1.exec(`CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT); ${partTable}`)
    const s1 = spy(db1)
    const st1 = messageStorage(s1.proxy)
    assert.equal(st1.split, true)
    assert.ok(s1.queries.some(q => q.includes("sqlite_schema")), "first open must inspect sqlite_schema")
    assert.ok(s1.queries.some(q => q.includes("PRAGMA table_info(session_part)")), "first open must inspect session_part")
    assert.ok(s1.queries.some(q => q.includes("PRAGMA table_info(session_message)")), "first open must inspect session_message")
  } finally {
    db1.close()
  }

  // Second open (new DatabaseSync handle for same file + unchanged schema_version): cache hit!
  const db2 = new DatabaseSync(dbPath, { readOnly: true })
  try {
    const s2 = spy(db2)
    const st2 = messageStorage(s2.proxy)
    assert.equal(st2.split, true)
    assert.deepEqual(s2.queries, ["PRAGMA schema_version"], "second open must hit cache with only PRAGMA schema_version")
  } finally {
    db2.close()
  }

  // Mutate schema (DROP TABLE session_part bumps schema_version): next open must invalidate and re-inspect.
  const db3 = new DatabaseSync(dbPath)
  try {
    db3.exec("DROP TABLE session_part")
    const s3 = spy(db3)
    const st3 = messageStorage(s3.proxy)
    assert.equal(st3.split, false)
    assert.equal(st3.table, "session_message")
    assert.ok(s3.queries.some(q => q.includes("sqlite_schema")), "schema_version change must invalidate cache")
  } finally {
    db3.close()
  }

  // Fourth open with updated schema_version: hits updated non-split cache entry.
  const db4 = new DatabaseSync(dbPath, { readOnly: true })
  try {
    const s4 = spy(db4)
    const st4 = messageStorage(s4.proxy)
    assert.equal(st4.split, false)
    assert.deepEqual(s4.queries, ["PRAGMA schema_version"], "updated schema_version entry must be cached")
  } finally {
    db4.close()
  }
})

test("unfiltered readNavigationWindow without referenceFiles fetches rows and data in a single SQL pass", async t => {
  const f = fixture(t)
  split(f.db, 2)
  const queries: string[] = []
  const proxy = new Proxy(f.db, {
    get(target, prop) {
      if (prop === "prepare") {
        return (sql: string) => {
          queries.push(sql)
          return target.prepare(sql)
        }
      }
      const value = Reflect.get(target, prop, target)
      return typeof value === "function" ? value.bind(target) : value
    },
  })

  const res = await readNavigationWindow(proxy, f.scope, { kind: "latest" }, signal())
  assert.equal(res.status, "window")
  if (res.status === "window") {
    assert.equal(res.messages.length, 1)
    assert.deepEqual(res.messages[0].content, content)
  }
  const storageSelects = queries.filter(q => q.includes("FROM (SELECT raw.rowid AS rowid"))
  assert.equal(storageSelects.length, 1, `expected single SQL pass over storage view, got ${storageSelects.length}: ${storageSelects.join(" | ")}`)
})

test("unfiltered singlePass guards inline MESSAGE_BYTES in SQL and stops stepping on WINDOW_BYTES overflow", async t => {
  // 1. Oversized inline row (>16 MiB) in a split-schema DB yields NULL data in SQL and blocks.
  const fBig = fixture(t)
  fBig.db.exec("DELETE FROM session_message")
  const over16 = JSON.stringify({ time: { created: 1 }, text: "x".repeat(16 * 1024 * 1024 + 64) })
  fBig.db.prepare("INSERT INTO session_message VALUES('u_big','s','user',1,1,1,?)").run(over16)
  const storage = messageStorage(fBig.db)
  const rawRow = fBig.db.prepare(`SELECT ${storage.bytes()} AS bytes, data FROM ${storage.table} WHERE id='u_big'`).get()!
  assert.ok(Number(rawRow.bytes) > 16 * 1024 * 1024)
  assert.equal(rawRow.data, null, "oversized inline row must not materialize data in SQL")
  assert.deepEqual(
    await readNavigationWindow(fBig.db, fBig.scope, { kind: "latest" }, signal()),
    { status: "blocked", reason: "unsupported_storage" },
  )

  // 2. Four 9 MiB inline rows (36 MiB > 24 MiB WINDOW_BYTES): cursor must stop at row 3 and never step row 4.
  const fWin = fixture(t)
  fWin.db.exec("DELETE FROM session_message")
  const nineMiB = JSON.stringify({
    time: { created: 1, completed: 2 },
    content: [{ type: "text", text: "y".repeat(9 * 1024 * 1024) }],
  })
  const ins = fWin.db.prepare("INSERT INTO session_message VALUES(?,'s','assistant',?,1,1,?)")
  for (let i = 1; i <= 4; i++) ins.run(`m${i}`, i, nineMiB)

  let yieldedRows = 0
  const proxy = new Proxy(fWin.db, {
    get(target, prop) {
      if (prop === "prepare") {
        return (sql: string) => {
          const stmt = target.prepare(sql)
          if (!sql.includes("FROM (SELECT raw.rowid AS rowid")) return stmt
          return new Proxy(stmt, {
            get(s, sProp) {
              if (sProp === "iterate") {
                return (...args: any[]) => {
                  const inner = s.iterate(...args)
                  return (function* () {
                    try {
                      for (const row of inner) {
                        yieldedRows++
                        yield row
                      }
                    } finally {
                      inner.return?.()
                    }
                  })()
                }
              }
              const val = Reflect.get(s, sProp, s)
              return typeof val === "function" ? val.bind(s) : val
            },
          })
        }
      }
      const value = Reflect.get(target, prop, target)
      return typeof value === "function" ? value.bind(target) : value
    },
  })

  assert.deepEqual(
    await readNavigationWindow(proxy, fWin.scope, { kind: "latest" }, signal()),
    { status: "blocked", reason: "unsupported_storage" },
  )
  assert.equal(yieldedRows, 3, `expected cursor to stop at 3rd 9 MiB row (27 MiB > 24 MiB), got ${yieldedRows}`)
})
