import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { test } from "node:test"
import { outlineLayoutResultSchema, outlineLayoutToolsResultSchema, outlineResultSchema } from "./navigation-contract"
import { readSessionOutline } from "./outline-index"

const scope = { directory: "/repo", projectID: "p", sessionID: "s" }
const signal = new AbortController().signal
const tool = (name?: string) => ({ type: "tool", name })

function fixture(t: test.TestContext) {
  const db = new DatabaseSync(":memory:")
  t.after(() => db.close())
  db.exec(`CREATE TABLE session_v2(id TEXT,directory TEXT,project_id TEXT,workspace_id TEXT,revert TEXT);
    INSERT INTO session_v2 VALUES ('s','/repo','p',NULL,NULL);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT,time_updated INTEGER);
    CREATE UNIQUE INDEX session_seq ON session_message(session_id,seq);`)
  const put = db.prepare("INSERT OR REPLACE INTO session_message VALUES (?,'s','assistant',?,?,1)")
  return { db, write: (seq: number, content: object[]) => put.run(`m${seq}`, seq, JSON.stringify({ content })) }
}

test("only the negotiated outline distinguishes read+edit from read+grep", async t => {
  const { db, write } = fixture(t)
  const probe = async (second: string) => {
    write(0, [tool("read"), tool(second)])
    const layout = await readSessionOutline(db, scope, undefined, signal, -1, [], true)
    const named = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
    assert.equal(layout.status, "outline")
    assert.equal(named.status, "outline")
    assert.equal(layout.entries[0]!.layout, "XX")
    assert.equal(layout.entries[0]!.toolName, "read")
    outlineLayoutResultSchema.parse(layout)
    outlineResultSchema.parse(await readSessionOutline(db, scope, undefined, signal))
    return { layout, named }
  }
  const edit = await probe("edit"), grep = await probe("grep")
  assert.deepEqual(edit.layout, grep.layout)
  assert.deepEqual(edit.named.entries[0]!.toolNames, ["read", "edit"])
  assert.deepEqual(grep.named.entries[0]!.toolNames, ["read", "grep"])
  outlineLayoutToolsResultSchema.parse(grep.named)
  assert.equal(outlineLayoutResultSchema.safeParse(grep.named).success, false)
  assert.equal(outlineLayoutToolsResultSchema.safeParse(grep.layout).success, false)
})

test("names follow visible markers across a gap, preserve blanks and fit UTF-16", async t => {
  const { db, write } = fixture(t)
  const custom = "a".repeat(255)
  const blank = { type: "text", text: "" }
  write(0, [tool("read"), ...Array(499).fill(blank), tool("edit"), ...Array(499).fill(blank), tool("grep")])
  write(1, [tool(), { type: "tool", tool: "custom.🧪" }, tool(custom + "🧪"), tool("🧪".repeat(129))])
  write(2, [tool("grep")])
  const page = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
  assert.equal(page.status, "outline")
  outlineLayoutToolsResultSchema.parse(page)
  assert.equal(page.entries[0]!.layout, "X-X")
  assert.equal(page.entries[0]!.tools, 3)
  assert.deepEqual(page.entries.map(e => e.toolNames), [
    ["read", "grep"], ["", "custom.🧪", custom, "🧪".repeat(128)], undefined,
  ])
})

test("a named scan rebuilds legacy checkpoints before reusing them", async t => {
  const { db, write } = fixture(t)
  for (let i = 0; i < 513; i++) write(i, [tool("read"), tool("grep")])
  const legacy = await readSessionOutline(db, scope, undefined, signal, -1, [], true)
  assert.equal(legacy.status, "outline")
  const rebuilt = await readSessionOutline(db, scope, undefined, signal, -1, legacy.checkpoints, "tools")
  assert.equal(rebuilt.status, "outline")
  assert.equal(rebuilt.entries.length, 513)
  assert.deepEqual(rebuilt.entries[0]!.toolNames, ["read", "grep"])
  const reused = await readSessionOutline(db, scope, undefined, signal, -1, rebuilt.checkpoints, "tools")
  assert.equal(reused.status, "outline")
  assert.deepEqual(reused.entries.map(e => e.seq), [512])
})

test("the split prefix precedes inline tools and error metadata leaves all 1000 slots visible", async t => {
  const { db, write } = fixture(t)
  const blank = { type: "reasoning", text: "" }
  write(0, [...Array(499).fill(blank), tool("edit"), ...Array(498).fill(blank), tool("grep")])
  db.exec(`CREATE TABLE session_part(message_id TEXT NOT NULL,session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,
    type TEXT NOT NULL,call_id TEXT,time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,
    PRIMARY KEY(message_id,ordinal));
    INSERT INTO session_part VALUES('m0','s',4,'tool','c',1,1,'{"type":"tool","id":"c","name":"read"}');`)
  const names = async () => {
    const page = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
    assert.equal(page.status, "outline")
    return page.entries[0]!.toolNames
  }
  assert.deepEqual(await names(), ["read", "edit", "grep"])
  db.exec("UPDATE session_message SET data=json_set(data,'$.error',json_object('message','failed'))")
  assert.deepEqual(await names(), ["read", "edit", "grep"])
})

for (const [budget, name, count] of [["nodes", "x", 400], ["bytes", "\u0001".repeat(256), 18]] as const) {
  test(`dense tools split a checkpoint at the ${budget} bound without skipping rows`, async t => {
    const { db, write } = fixture(t)
    const parts = Array(1000).fill(tool(name))
    for (let i = 0; i < count; i++) write(i, parts)
    const first = await readSessionOutline(db, scope, undefined, signal, -1, [], "tools")
    assert.equal(first.status, "outline")
    assert(first.cursor)
    assert.equal(first.cursor.after, first.entries.at(-1)!.seq)
    assert.equal(first.checkpoints.at(-1)!.through, first.cursor.after)
    const raw = JSON.stringify(first)
    assert(Buffer.byteLength(raw) < 24 * 1024 * 1024)
    assert((raw.match(/[[{,]/g)?.length ?? 0) <= 400_000)
    const rest = await readSessionOutline(db, scope, first.cursor, signal, -1, [], "tools")
    assert.equal(rest.status, "outline")
    assert.equal(rest.cursor, null)
    assert.deepEqual([...first.entries, ...rest.entries].map(e => e.seq), Array.from({ length: count }, (_, i) => i))
    const replay = await readSessionOutline(db, scope, undefined, signal, -1, [...first.checkpoints, ...rest.checkpoints], "tools")
    assert.equal(replay.status, "outline")
    assert.deepEqual(replay.entries, rest.entries)
  })
}
