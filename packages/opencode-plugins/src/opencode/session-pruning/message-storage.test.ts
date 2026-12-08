import assert from "node:assert/strict"
import { test } from "node:test"
import { DatabaseSync } from "node:sqlite"
import path from "node:path"
import { createHash } from "node:crypto"
import { messageStorage } from "./message-storage"
import { queryHistoryPage } from "./history-store"
import { queryRankedHistory } from "./history-ranked-store"
import { readNavigationWindow } from "./navigation-store"
import { readSessionOutline } from "./outline-index"
import { readOutlinePreviews } from "./outline-preview"
import { listSessionAssets } from "./assets-store"
import { pruneTransaction } from "./transaction"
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

test("filtered pagination advances past >16384 consecutive hidden rows without repeating cursors", async t => {
  const f = fixture(t)
  f.db.exec("DELETE FROM session_message")
  const hiddenData = JSON.stringify({
    time: { created: 1, completed: 2 },
    content: [{ type: "tool", id: "c", name: "read", state: { status: "completed", input: {}, content: [], metadata: {} }, time: { created: 1, completed: 2 } }],
  })
  const visibleData = (text: string) => JSON.stringify({
    time: { created: 1, completed: 2 },
    content: [{ type: "text", text, time: { created: 1, completed: 2 } }],
  })
  const insert = f.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  f.db.exec("BEGIN")
  insert.run("old-visible", 1, visibleData("Old visible"))
  for (let seq = 2; seq <= 16501; seq++) {
    insert.run(`h-${seq}`, seq, hiddenData)
  }
  insert.run("new-visible", 16502, visibleData("New visible"))
  f.db.exec("COMMIT")

  const filter = { hideAllTools: true }
  // Paging before new-visible across 16,500 hidden rows must advance the older cursor past new-visible
  // while keeping overlap with new-visible, and a second page must reach old-visible.
  const page1 = await readNavigationWindow(f.db, f.scope, { kind: "before", messageID: "new-visible" }, signal(), false, filter)
  assert.equal(page1.status, "window")
  if (page1.status === "window") {
    assert.ok(page1.messages.some(m => m.id === "new-visible"))
    assert.ok(page1.older && "messageID" in page1.older && page1.older.messageID !== "new-visible", "older cursor must advance past the requested anchor")
    const page2 = await readNavigationWindow(f.db, f.scope, page1.older, signal(), false, filter)
    assert.equal(page2.status, "window")
    if (page2.status === "window") {
      assert.ok(page2.messages.some(m => m.id === page1.messages[0].id), "second page must overlap previous first row")
      assert.ok(page2.messages.some(m => m.id === "old-visible"), "second page must reach old-visible")
      assert.equal(page2.older, null)
    }
  }

  // Symmetrically, paging after old-visible across 16,500 hidden rows must advance and reach new-visible.
  const fwd1 = await readNavigationWindow(f.db, f.scope, { kind: "after", messageID: "old-visible" }, signal(), false, filter)
  assert.equal(fwd1.status, "window")
  if (fwd1.status === "window") {
    assert.ok(fwd1.messages.some(m => m.id === "old-visible"))
    assert.ok(fwd1.newer && "messageID" in fwd1.newer && fwd1.newer.messageID !== "old-visible", "newer cursor must advance past the requested anchor")
    const fwd2 = await readNavigationWindow(f.db, f.scope, fwd1.newer, signal(), false, filter)
    assert.equal(fwd2.status, "window")
    if (fwd2.status === "window") {
      assert.ok(fwd2.messages.some(m => m.id === fwd1.messages.at(-1)!.id), "second forward page must overlap previous last row")
      assert.ok(fwd2.messages.some(m => m.id === "new-visible"), "second forward page must reach new-visible")
      assert.equal(fwd2.newer, null)
    }
  }
})

test("filtered window trims assistant rows to the 24 MiB window budget instead of blocking", async t => {
  const f = fixture(t)
  f.db.exec("DELETE FROM session_message")
  const chunk = "x".repeat(1024 * 1024)
  const insert = f.db.prepare("INSERT INTO session_message VALUES(?, 's', 'assistant', ?, 1, 1, ?)")
  f.db.exec("BEGIN")
  for (let seq = 1; seq <= 30; seq++) {
    insert.run(`big-${seq}`, seq, JSON.stringify({
      time: { created: seq, completed: seq + 1 },
      content: [{ type: "text", text: chunk, time: { created: seq, completed: seq + 1 } }],
    }))
  }
  f.db.exec("COMMIT")

  const filter = { hideAllTools: true }
  const latest = await readNavigationWindow(f.db, f.scope, { kind: "latest" }, signal(), true, filter)
  assert.equal(latest.status, "window")
  if (latest.status === "window") {
    assert.ok(latest.messages.length > 0 && latest.messages.length < 30)
    assert.equal(latest.messages.at(-1)!.id, "big-30")
    assert.ok(latest.older, "trimmed latest filtered window must expose an older cursor")
    assert.equal(latest.newer, null)
  }
})
