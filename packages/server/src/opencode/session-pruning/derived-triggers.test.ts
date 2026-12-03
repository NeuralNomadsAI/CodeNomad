import assert from "node:assert/strict"
import { test } from "node:test"
import { DatabaseSync } from "node:sqlite"
import { hasUnknownTrigger } from "./derived-triggers"
import { previewContent } from "./planner"
import { pruneTransaction } from "./transaction"
import { SEARCH_INDEX_AND_JOURNAL_HEAD } from "./search-index.fixture"

const content = [
  { type: "text", text: "Split needle answer", time: { created: 1, completed: 2 } },
  { type: "tool", id: "call_read", name: "read", state: { status: "completed", input: {}, content: [{ type: "text", text: "technical" }], metadata: {} }, time: { created: 3, completed: 4 } },
  { type: "reasoning", text: "private reasoning", time: { created: 5, completed: 6 } },
  { type: "text", text: "Inline tail", time: { created: 7, completed: 8 } },
]

// A message whose first three parts are split rows and whose last stays inline, indexed by
// OpenCode's search triggers as it would be in a real database.
function fixture(t: test.TestContext) {
  const db = new DatabaseSync(":memory:")
  t.after(() => db.close())
  db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,title TEXT);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT);
    CREATE TABLE session_part(message_id TEXT NOT NULL,session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,type TEXT NOT NULL,call_id TEXT,
      time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(message_id,ordinal));
    CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
    INSERT INTO session_v2 VALUES('s','');
    ${SEARCH_INDEX_AND_JOURNAL_HEAD}`)
  const insert = db.prepare("INSERT INTO session_part VALUES('m','s',?,?,?,1,1,?)")
  const time = { created: 1, completed: 9 }
  db.prepare("INSERT INTO session_message VALUES('m','s','assistant',1,1,1,?)").run(JSON.stringify({ time, content: content.slice(3) }))
  content.slice(0, 3).forEach((part, index) => insert.run(index, part.type, (part as { id?: string }).id ?? null, JSON.stringify(part)))
  const preview = previewContent({ time, content })
  assert.equal(preview.status, "preview")
  const request = { sessionID: "s", messageID: "m", revision: preview.status === "preview" ? preview.revision : "", indexes: [1, 2] }
  const prune = (authorize = () => hasUnknownTrigger(db) ? "unsupported_storage" as const : undefined) =>
    pruneTransaction(db, request, authorize, "receipt/")
  const state = () => ({
    message: db.prepare("SELECT data FROM session_message").get()!.data,
    parts: db.prepare("SELECT ordinal FROM session_part ORDER BY ordinal").all().map(row => row.ordinal),
    receipts: db.prepare("SELECT count(*) AS n FROM kv WHERE key LIKE 'receipt/%'").get()!.n,
  })
  const matches = (query: string) => db.prepare("SELECT d.source_id FROM session_search s JOIN session_search_document d ON d.id=s.rowid WHERE session_search MATCH ?")
    .all(query).map(row => row.source_id)
  return { db, prune, state, matches }
}

test("pruning a mixed inline and split message passes the audited triggers and keeps the search index in step", t => {
  const f = fixture(t)
  assert.equal(hasUnknownTrigger(f.db), false)
  assert.deepEqual(f.matches("needle"), ["m"])
  assert.equal(f.prune().status, "pruned")
  assert.deepEqual(f.state().parts, [0])
  assert.equal(f.state().receipts, 1)
  assert.deepEqual(f.matches("needle"), ["m"])
  assert.deepEqual(f.matches("tail"), ["m"])
})

test("a failing index write rolls back the content and the receipt together", t => {
  const f = fixture(t)
  f.db.exec("DROP VIEW session_search_source")
  const before = f.state()
  assert.throws(() => f.prune())
  assert.deepEqual(f.state(), before)
  assert.equal(f.db.isTransaction, false)
})

test("a receipt a trigger silently drops never commits the content change", t => {
  const f = fixture(t)
  f.db.exec("CREATE TRIGGER drop_receipts BEFORE INSERT ON kv BEGIN SELECT RAISE(IGNORE); END")
  const before = f.state()
  // Past the fence, which would refuse this trigger: the receipt check must hold on its own.
  assert.deepEqual(f.prune(() => undefined), { status: "blocked", reason: "unsupported_storage" })
  assert.deepEqual(f.state(), before)
})

for (const [label, sql] of [
  ["an audited trigger name with another body", `DROP TRIGGER session_search_message_update; CREATE TABLE mirror(id TEXT);
    CREATE TRIGGER session_search_message_update AFTER UPDATE OF type, data ON session_message BEGIN INSERT INTO mirror VALUES(NEW.id); END`],
  ["an unaudited trigger quoting an audited one", "CREATE TRIGGER other AFTER UPDATE ON session_message BEGIN SELECT 'DELETE FROM session_search_document'; END"],
  ["a cascade from a derived table", "CREATE TABLE mirror(id INTEGER REFERENCES session_search_document(id) ON DELETE CASCADE)"],
] as const) test(`refuses ${label}`, t => {
  const f = fixture(t)
  f.db.exec(sql)
  const before = f.state()
  assert.deepEqual(f.prune(), { status: "blocked", reason: "unsupported_storage" })
  assert.deepEqual(f.state(), before)
})
