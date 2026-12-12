import assert from "node:assert/strict"
import { DatabaseSync } from "node:sqlite"
import { test } from "node:test"
import { previewTrim, trimTransaction } from "./trim"
import { storageKey, validateClaimFence } from "./claim-fence"

test("a retained summary keeps its replay anchor and active instruction updates survive prefix deletion", async () => {
  const db = new DatabaseSync(":memory:")
  const scope = { directory: "/repo", projectID: "p", sessionID: "s" }
  const read = () => previewTrim(db, scope, new AbortController().signal)
  try {
    db.exec(`CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,revert TEXT);
      INSERT INTO session_v2 VALUES('s','/repo','p',NULL,NULL);
      CREATE TABLE instruction_state(session_id TEXT PRIMARY KEY,epoch_start INTEGER);
      INSERT INTO instruction_state VALUES('s',3);
      CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
      CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT);
      INSERT INTO session_message VALUES
        ('running','s','shell',0,'{"status":"running","time":{"created":1}}'),
        ('obsolete','s','system',1,'{"metadata":{"notice":"instructions"}}'),
        ('old','s','user',2,'{}'),
        ('update','s','system',3,'{"metadata":{"notice":"instructions"},"text":"new rules"}'),
        ('ordinary','s','system',4,'{"text":"ordinary"}'),
        ('a','s','user',5,'{}'),('answer','s','assistant',6,'{}'),
        ('b','s','user',7,'{}'),
        ('summary','s','compaction',20,'{"status":"completed","metadata":{"keepID":"answer"}}');`)
    for (let seq = 8; seq < 16; seq++) {
      db.prepare(`INSERT INTO session_message VALUES(?,'s','assistant',?,json_object('text',printf('%*s',8388608,'')))`)
        .run(`body${seq}`, seq)
    }
    const { revision, count, keepID } = await read()
    assert.equal(keepID, "a")
    assert.equal(count, 3)
    const apply = () => trimTransaction(db, { sessionID: "s", revision, count, keepID: "a" }, () => undefined, "receipt/")
    db.exec("UPDATE instruction_state SET epoch_start=4")
    assert.deepEqual(apply(), { status: "blocked", reason: "conflict" })
    db.exec("UPDATE instruction_state SET epoch_start=3")
    const result = apply()
    assert.equal(result.status, "pruned")
    assert.deepEqual(db.prepare("SELECT id FROM session_message WHERE seq<=7 ORDER BY seq").all().map(row => row.id),
      ["running", "update", "a", "answer", "b"])
    assert.equal((await read()).revision, result.revision)
    db.exec(`DELETE FROM session_message WHERE id='summary';
      INSERT INTO session_message VALUES ('idle','s','idle',4,'{}'),('end','s','idle',21,'{}')`)
    assert.equal((await read()).count, 0, "an idle marker alone is not a message")
    db.exec("INSERT INTO session_message VALUES ('prior','s','user',2,'{}')")
    // Both prompts are in one busy period: b steered the turn that a began.
    const steered = await read()
    assert.equal(steered.keepID, "a")
    assert.equal(steered.count, 1)
    db.exec("UPDATE session_message SET type='synthetic' WHERE id='a'")
    assert.equal((await read()).keepID, "a")
    db.exec("UPDATE session_message SET type='synthetic' WHERE id='b'")
    assert.equal((await read()).keepID, "a")
    db.exec("UPDATE session_message SET type='user' WHERE id IN ('a','b')")
    // A fork can end before the final idle. A second cleanup must still
    // recognize b as a follow-up, including when a is the first kept prompt.
    db.exec("DELETE FROM session_message WHERE id='end'")
    const fork = await read()
    assert.equal(fork.keepID, "a")
    const trimmed = trimTransaction(db, { sessionID: "s", revision: fork.revision, count: fork.count, keepID: "a" },
      () => undefined, "receipt/")
    assert.equal(trimmed.status, "pruned")
    const again = await read()
    assert.equal(again.count, 0)
    assert.equal(again.revision, trimmed.revision)
    // A copy made within the first busy period has no idle marker at all.
    db.exec(`DELETE FROM session_message WHERE type='idle';
      ALTER TABLE session_v2 ADD COLUMN fork_session_id TEXT;
      UPDATE session_v2 SET fork_session_id='original'`)
    assert.equal((await read()).count, 0)
  } finally { db.close() }
})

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
    db.exec(`UPDATE session_message SET seq=seq+10 WHERE seq>=3;
      INSERT INTO session_message VALUES ('before','s','idle',3,'{"outcome":"succeeded"}'),
        ('after','s','idle',16,'{"outcome":"succeeded"}');
      UPDATE session_message SET data=json_object('text',printf('%*s',
        67108864-12-(SELECT sum(octet_length(data)) FROM session_part WHERE message_id='large')
        -(SELECT octet_length(data) FROM session_message WHERE id='keep'),'')) WHERE id='large'`)
    assert.equal((await read()).count, 0, "internal markers cannot push messages past the cutoff")
    db.exec(`DELETE FROM session_message WHERE type='idle';
      UPDATE session_message SET data='{}' WHERE id='large';
      UPDATE session_message SET seq=seq-10 WHERE seq>=13`)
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
