import assert from "node:assert/strict"
import { test } from "node:test"
import { DatabaseSync } from "node:sqlite"
import { canonicalSQL, hasUnknownTrigger } from "./derived-triggers"
import { validateClaimFence } from "./claim-fence"
import { previewContent } from "./planner"
import { pruneTransaction } from "./transaction"
import { searchIndexAndJournalHead } from "./search-index.fixture"

const content = [
  { type: "text", text: "Split needle answer", time: { created: 1, completed: 2 } },
  { type: "tool", id: "call_read", name: "read", state: { status: "completed", input: {}, content: [{ type: "text", text: "technical" }], metadata: {} }, time: { created: 3, completed: 4 } },
  { type: "reasoning", text: "private reasoning", time: { created: 5, completed: 6 } },
  { type: "text", text: "Inline tail", time: { created: 7, completed: 8 } },
]

// A message whose first three parts are split rows and whose last stays inline, indexed by
// OpenCode's search triggers as it would be in a real database.
function fixture(t: test.TestContext, layout: "compact" | "text" = "compact") {
  const db = new DatabaseSync(":memory:")
  t.after(() => db.close())
  db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,title TEXT,directory TEXT,project_id TEXT,workspace_id TEXT,
      time_suspended INTEGER,time_compacting INTEGER,revert TEXT);
    CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY,owner_id TEXT);
    CREATE TABLE event(aggregate_id TEXT);
    INSERT INTO event_sequence VALUES('s',NULL);
    CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,time_created INTEGER,time_updated INTEGER,data TEXT);
    CREATE TABLE session_part(message_id TEXT NOT NULL,session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,type TEXT NOT NULL,call_id TEXT,
      time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(message_id,ordinal));
    CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
    INSERT INTO session_v2 VALUES('s','','/work','p',NULL,NULL,NULL,NULL);
    INSERT INTO kv VALUES('binding','"fresh"',1,1);
    ${searchIndexAndJournalHead(layout)}`)
  const insert = db.prepare("INSERT INTO session_part VALUES('m','s',?,?,?,1,1,?)")
  const time = { created: 1, completed: 9 }
  db.prepare("INSERT INTO session_message VALUES('m','s','assistant',1,1,1,?)").run(JSON.stringify({ time, content: content.slice(3) }))
  content.slice(0, 3).forEach((part, index) => insert.run(index, part.type, (part as { id?: string }).id ?? null, JSON.stringify(part)))
  const preview = previewContent({ time, content })
  assert.equal(preview.status, "preview")
  const request = { sessionID: "s", messageID: "m", revision: preview.status === "preview" ? preview.revision : "", indexes: [1, 2] }
  const prune = (authorize: Parameters<typeof pruneTransaction>[2] = () => hasUnknownTrigger(db) ? "unsupported_storage" : undefined) =>
    pruneTransaction(db, request, authorize, "receipt/")
  const state = () => ({
    message: db.prepare("SELECT data FROM session_message WHERE id='m'").get()!.data,
    parts: db.prepare("SELECT ordinal FROM session_part ORDER BY ordinal").all().map(row => row.ordinal),
    receipts: db.prepare("SELECT count(*) AS n FROM kv WHERE key LIKE 'receipt/%'").get()!.n,
  })
  const matches = (query: string) => db.prepare("SELECT d.source_id FROM session_search s JOIN session_search_document d ON d.id=s.rowid WHERE session_search MATCH ?")
    .all(query).map(row => row.source_id)
  // Drops the message's index entry: by rowid when contentless; with its document otherwise,
  // whose trigger removes the entry with the text it was indexed with.
  const unindex = () => db.exec(layout === "compact"
    ? "DELETE FROM session_search WHERE rowid=(SELECT id FROM session_search_document WHERE source_id='m')"
    : "DELETE FROM session_search_document WHERE source_id='m'")
  return { db, prune, state, matches, unindex }
}

for (const layout of ["compact", "text"] as const) {
  test(`the production claim fence prunes over the ${layout} index and keeps other messages searchable`, t => {
    const f = fixture(t, layout)
    f.db.prepare("INSERT INTO session_message VALUES('m2','s','assistant',2,1,1,?)")
      .run(JSON.stringify({ time: { created: 2, completed: 3 }, content: [{ type: "text", text: "Another needle" }] }))
    assert.deepEqual(f.matches("needle").sort(), ["m", "m2"])
    const identity = { directory: "/work", projectID: "p", key: "binding", nonce: "fresh" }
    assert.equal(f.prune(() => validateClaimFence(f.db, "s", identity)).status, "pruned")
    assert.deepEqual(f.state().parts, [0])
    assert.deepEqual(f.matches("needle").sort(), ["m", "m2"])
    assert.deepEqual(f.matches("another"), ["m2"])
    assert.deepEqual(f.matches("tail"), ["m"])
  })

  test(`pruning a mixed inline and split message passes the audited ${layout} index and reindexes it`, t => {
    const f = fixture(t, layout)
    assert.equal(hasUnknownTrigger(f.db), false)
    // A missing index entry shows the prune's own update rebuilt it.
    f.unindex()
    assert.deepEqual(f.matches("needle"), [])
    assert.equal(f.prune().status, "pruned")
    assert.deepEqual(f.state().parts, [0])
    assert.equal(f.state().receipts, 1)
    assert.deepEqual(f.matches("needle"), ["m"])
    assert.deepEqual(f.matches("tail"), ["m"])
  })

  test(`a ${layout} index write failing after the part removal rolls everything back`, t => {
    const f = fixture(t, layout)
    // A source view that fails when read: the reindex fails after the parts and the old document
    // are gone.
    f.db.exec(`DROP VIEW session_search_source; CREATE VIEW session_search_source AS
      SELECT id AS source_id, session_id, NULL AS title, NULL AS summary, NULL AS user_text, json_extract('x', '$') AS assistant_text FROM session_message`)
    const before = { ...f.state(), needle: f.matches("needle") }
    // Past the fence, which refuses the replaced view: the transaction must hold on its own.
    assert.throws(() => f.prune(() => undefined), /malformed JSON/)
    assert.deepEqual({ ...f.state(), needle: f.matches("needle") }, before)
    assert.equal(f.db.isTransaction, false)
  })
}

for (const [label, sql] of [
  ["a missing trigger the text index needs", "DROP TRIGGER session_search_document_insert"],
  ["a missing reindex trigger", "DROP TRIGGER session_search_message_update"],
  ["a constraint added to an FTS5 shadow table", `DROP TABLE session_search_docsize;
    CREATE TABLE session_search_docsize(id INTEGER PRIMARY KEY, sz BLOB UNIQUE)`],
] as const) test(`refuses ${label}`, t => {
  const f = fixture(t, "text")
  if (sql.includes("DROP TABLE session_search_docsize")) (f.db as { enableDefensive?: (enabled: boolean) => void }).enableDefensive?.(false)
  f.db.exec(sql)
  assert.equal(hasUnknownTrigger(f.db), true)
})

test("one layout's triggers over the other layout's tables are refused", t => {
  const f = fixture(t, "text")
  f.db.exec(`DROP TRIGGER session_search_document_insert; DROP TRIGGER session_search_document_delete;
    DROP TRIGGER session_search_session_delete;
    CREATE TRIGGER session_search_session_delete AFTER DELETE ON session_v2 BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = OLD.id);
       DELETE FROM session_search_document WHERE source_id = OLD.id; END`)
  assert.equal(hasUnknownTrigger(f.db), true)
})

test("canonical SQL collapses separators between tokens only", () => {
  assert.equal(canonicalSQL(" SELECT\t'a  b',\n\"x  y\" ,[p  q]  FROM `t  u`\r\n"), "SELECT 'a  b', \"x  y\" ,[p  q] FROM `t  u`")
  assert.equal(canonicalSQL("SELECT 'it''s  here'  , x"), "SELECT 'it''s  here' , x")
  assert.notEqual(canonicalSQL("DELETE FROM t  WHERE 1"), canonicalSQL("DELETE FROM t WHERE 1"))
})

test("canonical SQL refuses comments, which could hide a line break", () => {
  assert.equal(canonicalSQL("SELECT 1 + -- two\n 3"), undefined)
  assert.equal(canonicalSQL("SELECT 1 /* two */ + 3"), undefined)
  assert.equal(canonicalSQL("SELECT '-- kept', \"/* kept */\""), "SELECT '-- kept', \"/* kept */\"")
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
  ["a cascade from a derived table named in another case", "CREATE TABLE mirror(id INTEGER REFERENCES Session_Search_Document(id) ON DELETE CASCADE)"],
  ["a cascade named in another case on a connection with case-sensitive LIKE", `PRAGMA case_sensitive_like=ON;
    CREATE TABLE mirror(id INTEGER REFERENCES Session_Search_Document(id) ON DELETE CASCADE)`],
  ["a view under the Missions head table's name", `DROP TABLE codenomad_mission_head_v1;
    CREATE VIEW codenomad_mission_head_v1 AS SELECT 1 AS range`],
  ["Missions head triggers without their table", "DROP TABLE codenomad_mission_head_v1"],
  ["a cascade from the split parts pruning deletes", `CREATE TABLE mirror(message_id TEXT, ordinal INTEGER,
    FOREIGN KEY(message_id, ordinal) REFERENCES session_part(message_id, ordinal) ON DELETE CASCADE);
    INSERT INTO mirror VALUES('m', 1)`],
  ["a cascade from an FTS5 shadow table", "CREATE TABLE mirror(id INTEGER REFERENCES session_search_docsize(id) ON DELETE CASCADE)"],
  ["an index added to an FTS5 shadow table", "CREATE UNIQUE INDEX shadow ON session_search_docsize(sz)"],
  ["an index added to the document table", "CREATE INDEX by_session ON session_search_document(session_id)"],
  ["a source view that indexes nothing", `DROP VIEW session_search_source;
    CREATE VIEW session_search_source AS SELECT NULL AS source_id, NULL AS session_id, NULL AS title, NULL AS summary, NULL AS user_text, NULL AS assistant_text WHERE 0`],
  ["a replaced document table", `DROP TABLE session_search_document;
    CREATE TABLE session_search_document (id INTEGER PRIMARY KEY, source_id TEXT NOT NULL, session_id TEXT NOT NULL)`],
  // SQLite reads U+00A0 as an identifier character: this writes the table "session_search_document ".
  ["an audited trigger whose target carries a non-ASCII space", `DROP TRIGGER session_search_message_delete;
    CREATE TRIGGER session_search_message_delete AFTER DELETE ON session_message WHEN OLD.type IN ('user', 'assistant', 'compaction') BEGIN DELETE FROM session_search WHERE rowid = (SELECT id FROM session_search_document WHERE source_id = OLD.id);
       DELETE FROM session_search_document  WHERE source_id = OLD.id; END`],
] as const) test(`refuses ${label}`, t => {
  const f = fixture(t)
  f.db.exec(sql)
  const before = f.state()
  assert.deepEqual(f.prune(), { status: "blocked", reason: "unsupported_storage" })
  assert.deepEqual(f.state(), before)
})
