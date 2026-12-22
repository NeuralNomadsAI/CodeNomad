import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { test } from "node:test"
import { messageStorage } from "./message-storage"
import { readNavigationWindow } from "./navigation-store"
import { FILTER_FETCH_BATCH, MESSAGE_BYTES, WINDOW_BYTES } from "./navigation-store/constants"
import { createRowProjector } from "./navigation-store/projection"

const scope = { directory: "/repo", projectID: "p", sessionID: "s" }
const signal = () => new AbortController().signal
const hiddenTool = {
  type: "tool",
  id: "c1",
  name: "read",
  state: { status: "completed", input: {}, content: [], metadata: {} },
  time: { created: 1, completed: 2 },
}

function fixture(t: test.TestContext, withParts = false) {
  const db = new DatabaseSync(":memory:")
  t.after(() => db.close())
  db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,revert TEXT);
    INSERT INTO session_v2 VALUES ('s','/repo','p',NULL,NULL);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT);
    CREATE UNIQUE INDEX session_seq ON session_message(session_id,seq);`)
  if (withParts) {
    db.exec(`CREATE TABLE session_part(message_id TEXT NOT NULL,session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,
      type TEXT NOT NULL,call_id TEXT,time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,
      PRIMARY KEY(message_id,ordinal));`)
  }
  const insertMsg = db.prepare("INSERT INTO session_message VALUES (?, 's', ?, ?, 1, 1, ?)")
  const insertPart = withParts
    ? db.prepare("INSERT INTO session_part VALUES (?, 's', ?, ?, ?, 1, 1, ?)")
    : undefined
  const put = (seq: number, type: string, data: object) =>
    insertMsg.run(`m${seq}`, type, seq, JSON.stringify({ time: { created: seq, completed: seq + 1 }, ...data }))
  const putPart = (seq: number, ordinal: number, part: { type: string; id?: string; [key: string]: unknown }) =>
    insertPart!.run(`m${seq}`, ordinal, part.type, part.id ?? null, JSON.stringify(part))
  return { db, put, putPart }
}

function spyDatabase(db: DatabaseSync) {
  const prepared: string[] = []
  const executions: Array<{ sql: string; method: "all" | "get"; args: unknown[] }> = []
  const proxy = new Proxy(db, {
    get(target, prop) {
      if (prop === "prepare") {
        return (sql: string) => {
          prepared.push(sql)
          const stmt = target.prepare(sql)
          return new Proxy(stmt, {
            get(s, sProp) {
              if (sProp === "all" || sProp === "get") {
                return (...args: unknown[]) => {
                  executions.push({ sql, method: sProp, args })
                  return (s[sProp] as (...a: unknown[]) => unknown)(...args)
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
  return { proxy, prepared, executions }
}

test("filtered windows batch data reads by traversal direction and reuse prepared statements", async t => {
  const { db, put, putPart } = fixture(t, true)
  for (let seq = 1; seq <= 100; seq++) {
    if (seq % 10 === 1 || seq % 10 === 4 || seq % 10 === 7) {
      put(seq, "user", { text: `prompt ${seq}` })
    } else {
      put(seq, "assistant", {
        content: [
          { type: "reasoning", text: `thought ${seq}` },
          { type: "text", text: `answer ${seq}` },
        ],
      })
      putPart(seq, 0, hiddenTool)
    }
  }
  const filter = { hideAllTools: true, hideReasoning: true }
  const targets: Array<{ target: Parameters<typeof readNavigationWindow>[2]; expectedCount: number }> = [
    { target: { kind: "latest" }, expectedCount: 100 },
    { target: { kind: "oldest" }, expectedCount: 100 },
    { target: { kind: "around", messageID: "m50" }, expectedCount: 100 },
    { target: { kind: "before", messageID: "m80" }, expectedCount: 95 },
    { target: { kind: "after", messageID: "m20" }, expectedCount: 96 },
  ]
  for (const { target, expectedCount } of targets) {
    const spy = spyDatabase(db)
    const res = await readNavigationWindow(spy.proxy, scope, target, signal(), true, filter)
    assert.equal(res.status, "window")
    if (res.status !== "window") return
    assert.equal(res.messages.length, expectedCount)
    for (const msg of res.messages) {
      if (msg.type === "assistant") {
        const parts = msg.content as Array<Record<string, unknown>>
        assert.equal(parts.length, 1)
        assert.equal(parts[0]!.partIndex, 2)
        assert.equal(parts[0]!.textRunOrdinal, 0)
      }
    }
    const singleReads = spy.executions.filter(e => e.sql.startsWith("SELECT data FROM "))
    assert.equal(singleReads.length, 0, `${target.kind} must not issue single-row SELECT data queries`)
    const batchReads = spy.executions.filter(e => e.sql.startsWith("SELECT id,data FROM "))
    assert.ok(batchReads.length > 0 && batchReads.length <= 4, `${target.kind} expected <= 4 batch reads, got ${batchReads.length}`)
    for (const call of batchReads) {
      assert.ok(call.args.length - 1 <= FILTER_FETCH_BATCH, "batch size must not exceed FILTER_FETCH_BATCH")
    }
    const batchPrepares = spy.prepared.filter(sql => sql.startsWith("SELECT id,data FROM "))
    assert.ok(batchPrepares.length <= 3, `${target.kind} should reuse batch statements, prepared ${batchPrepares.length}`)
  }
})

test("filtered batching stops on WINDOW_BYTES without loading unread rows and still admits stripped large rows", async t => {
  // 1. Five 9 MiB visible rows (45 MiB > 24 MiB WINDOW_BYTES): latest includes m4+m5, probes m3, and never fetches m1/m2.
  const f1 = fixture(t)
  const nineMiB = "a".repeat(9 * 1024 * 1024)
  for (let seq = 1; seq <= 5; seq++) {
    f1.put(seq, "assistant", { content: [{ type: "text", text: nineMiB }] })
  }
  const spy1 = spyDatabase(f1.db)
  const res1 = await readNavigationWindow(spy1.proxy, scope, { kind: "latest" }, signal(), false, { hideAllTools: true })
  assert.equal(res1.status, "window")
  if (res1.status !== "window") return
  assert.deepEqual(res1.messages.map(m => m.id), ["m4", "m5"])
  assert.deepEqual(res1.older, { kind: "before", messageID: "m4" })
  assert.ok(Buffer.byteLength(JSON.stringify({ output: res1 })) <= WINDOW_BYTES)
  const fetched1 = spy1.executions
    .filter(e => e.sql.startsWith("SELECT id,data FROM "))
    .flatMap(e => e.args.slice(1).map(String))
  assert.deepEqual(fetched1, ["m5", "m4", "m3"])

  // 2. A 12 MiB raw row with hidden tool output shrinks to < 1 KiB and still fits after a 13 MiB visible row.
  const f2 = fixture(t)
  f2.put(1, "assistant", {
    content: [
      { ...hiddenTool, state: { ...hiddenTool.state, output: "t".repeat(12 * 1024 * 1024) } },
      { type: "text", text: "kept" },
    ],
  })
  f2.put(2, "assistant", { content: [{ type: "text", text: "v".repeat(13 * 1024 * 1024) }] })
  const res2 = await readNavigationWindow(f2.db, scope, { kind: "latest" }, signal(), false, { hideAllTools: true })
  assert.equal(res2.status, "window")
  if (res2.status !== "window") return
  assert.deepEqual(res2.messages.map(m => m.id), ["m1", "m2"])
  assert.equal(res2.older, null)
  assert.ok(Buffer.byteLength(JSON.stringify({ output: res2 })) <= WINDOW_BYTES)
})

test("rows over MESSAGE_BYTES block before reading data in filtered windows and projector", async t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [{ type: "text", text: "ok" }] })
  put(2, "assistant", { content: [{ type: "text", text: "x".repeat(MESSAGE_BYTES + 128) }] })
  const spy = spyDatabase(db)
  const res = await readNavigationWindow(spy.proxy, scope, { kind: "latest" }, signal(), false, { hideAllTools: true })
  assert.deepEqual(res, { status: "blocked", reason: "unsupported_storage" })
  const dataReads = spy.executions.filter(e => e.sql.startsWith("SELECT id,data FROM ") || e.sql.startsWith("SELECT data FROM "))
  assert.equal(dataReads.length, 0)

  const spyDirect = spyDatabase(db)
  const oversizedRow = { id: "m2", type: "assistant", seq: 2, bytes: MESSAGE_BYTES + 1 }
  const projector = createRowProjector({
    db: spyDirect.proxy,
    sessionID: "s",
    storage: messageStorage(db),
    rows: [oversizedRow],
    boundarySeqs: new Set(),
    singlePass: false,
    referenceFiles: false,
    activeFilter: { hideAllTools: true },
    signal: signal(),
  })
  assert.equal(projector.needsPrefetch(oversizedRow), false)
  assert.deepEqual(projector.project(oversizedRow), { status: "blocked", reason: "unsupported_storage" })
  assert.equal(spyDirect.executions.length, 0)
})

test("filtered row projection reports exact serialized byte lengths and enforces MESSAGE_BYTES on wire metadata", t => {
  const { db, put } = fixture(t)
  put(1, "assistant", { content: [hiddenTool, { type: "text", text: "stripped answer" }] })
  put(2, "assistant", { content: [{ type: "text", text: "unchanged answer" }] })
  const shell = JSON.stringify({ time: { created: 3, completed: 4 }, content: [{ type: "text", text: "" }] })
  put(3, "assistant", { content: [{ type: "text", text: "z".repeat(MESSAGE_BYTES - Buffer.byteLength(shell) - 8) }] })
  const storage = messageStorage(db)
  const rows = db.prepare(`SELECT id,type,seq,${storage.bytes()} AS bytes FROM ${storage.table} WHERE session_id='s' ORDER BY seq ASC`).all()
  const projector = createRowProjector({
    db,
    sessionID: "s",
    storage,
    rows,
    boundarySeqs: new Set(),
    singlePass: false,
    referenceFiles: false,
    activeFilter: { hideAllTools: true },
    signal: signal(),
  })
  projector.prefetchRange(0, rows.length - 1, 1, WINDOW_BYTES)
  const p1 = projector.project(rows[0]!)
  assert.equal(p1.status, "ok")
  if (p1.status !== "ok") return
  assert.equal(p1.bytes, Buffer.byteLength(JSON.stringify(p1.message)))
  const p2 = projector.project(rows[1]!)
  assert.equal(p2.status, "ok")
  if (p2.status !== "ok") return
  assert.equal(p2.bytes, Buffer.byteLength(JSON.stringify(p2.message)))
  projector.prefetchRange(2, 2, 1, WINDOW_BYTES)
  const p3 = projector.project(rows[2]!)
  assert.deepEqual(p3, { status: "blocked", reason: "unsupported_storage" })
})

test("filtered priorTurnUsage reuses prepared statements across many gaps", async t => {
  const { db, put } = fixture(t)
  for (let i = 0; i < 40; i++) {
    put(i * 2 + 1, "assistant", { content: [hiddenTool], tokens: { input: 5 }, cost: 0.01 })
    put(i * 2 + 2, "assistant", { content: [{ type: "text", text: `answer ${i}` }], tokens: { input: 1 } })
  }
  const spy = spyDatabase(db)
  const res = await readNavigationWindow(spy.proxy, scope, { kind: "latest" }, signal(), false, { hideAllTools: true })
  assert.equal(res.status, "window")
  if (res.status !== "window") return
  assert.equal(res.messages.length, 40)
  for (const msg of res.messages) {
    assert.equal((msg.priorTurnUsage as { tokens: { input: number } }).tokens.input, 5)
  }
  const usagePrepares = spy.prepared.filter(sql => sql.includes("AS usage FROM"))
  assert.ok(usagePrepares.length <= 2, `expected at most 2 prepared usage statements, got ${usagePrepares.length}`)
})
