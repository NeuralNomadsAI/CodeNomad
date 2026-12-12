import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { test } from "node:test"
import { previewTrim, trimTransaction } from "./trim"
import { storageKey, validateClaimFence } from "./claim-fence"

test("trim freezes the complete prefix before pruning and preserves the crossing turn, other sessions and shared blobs", async () => {
  const db = new DatabaseSync(":memory:")
  const scope = { directory: "/repo", projectID: "p", sessionID: "s" }
  const binding = { ...scope, key: storageKey("binding"), nonce: "probe" }
  const read = () => previewTrim(db, scope, new AbortController().signal)
  try {
    db.exec(`PRAGMA foreign_keys=ON;
      CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,time_suspended INTEGER,time_compacting INTEGER,revert TEXT);
      INSERT INTO session_v2 VALUES('s','/repo','p',NULL,NULL,NULL,NULL);
      CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY,owner_id TEXT);
      INSERT INTO event_sequence VALUES('s',NULL);
      CREATE TABLE event(aggregate_id TEXT);
      CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
      CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT);
      CREATE TABLE session_part(message_id TEXT NOT NULL REFERENCES session_message(id) ON DELETE CASCADE,
        session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,type TEXT NOT NULL,call_id TEXT,
        time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(message_id,ordinal));
      CREATE TABLE blob(hash TEXT PRIMARY KEY, data BLOB);
      CREATE TABLE blob_ref(session_id TEXT, message_id TEXT, hash TEXT REFERENCES blob(hash) ON DELETE CASCADE);
      INSERT INTO blob VALUES ('private',X'00'),('shared',X'01');
      INSERT INTO blob_ref VALUES ('s','old','private'),('s','old','shared'),('fork','copy','shared');
      INSERT INTO session_message VALUES ('old','s','user',1,'{"text":"old"}'),('reply','s','assistant',2,'{}'),
        ('copy','fork','user',1,'{}'),('keep','s','user',3,'{"text":"keep"}'),('large','s','assistant',4,'{}');
      INSERT INTO session_part VALUES ('reply','s',0,'text',NULL,0,0,'{"type":"text","text":"old"}');`)
    db.prepare("INSERT INTO kv VALUES(?,?,0,0)").run(binding.key, JSON.stringify(binding.nonce))
    const insert = db.prepare("INSERT INTO session_part VALUES ('large','s',?,'text',NULL,0,0,?)")
    const part = JSON.stringify({ type: "text", text: "x".repeat(8 * 1024 * 1024) })
    for (let i = 0; i < 7; i++) insert.run(i, part)
    assert.equal((await read()).count, 0)
    insert.run(7, part)
    db.exec("INSERT INTO session_message VALUES ('new','s','user',5,'{}')")
    const { revision, count, keepID } = await read()
    assert.equal(count, 2)
    assert.equal(keepID, "keep")
    const apply = () => trimTransaction(db, { sessionID: "s", revision, count, keepID: "keep" },
      () => validateClaimFence(db, "s", binding), storageKey("receipt/"))
    db.exec("UPDATE session_v2 SET time_suspended=1")
    assert.deepEqual(apply(), { status: "blocked", reason: "maintenance_required" })
    db.exec(`UPDATE session_v2 SET time_suspended=NULL;
      UPDATE session_message SET data='{"text":"NEW"}' WHERE id='old'`)
    assert.deepEqual(apply(), { status: "blocked", reason: "conflict" })
    assert.equal(db.prepare("SELECT count(*) AS n FROM session_message").get()!.n, 6)
    db.exec(`UPDATE session_message SET data='{"text":"old"}' WHERE id='old';
      CREATE TABLE unexpected(source TEXT REFERENCES session_message(id) ON DELETE CASCADE)`)
    assert.throws(apply, /cascade/)
    db.exec("DROP TABLE unexpected")
    const result = apply()
    assert.equal(result.status, "pruned")
    assert.deepEqual(apply(), result)
    assert.deepEqual(db.prepare("SELECT id FROM session_message ORDER BY seq").all().map(row => row.id), ["copy", "keep", "large", "new"])
    assert.equal(db.prepare("SELECT count(*) AS n FROM session_part").get()!.n, 8)
    assert.deepEqual(db.prepare("SELECT hash FROM blob").all().map(row => row.hash), ["shared"])
    assert.equal((await read()).revision, result.revision)
  } finally { db.close() }
})
