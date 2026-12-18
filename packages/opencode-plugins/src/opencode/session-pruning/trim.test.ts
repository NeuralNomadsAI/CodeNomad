import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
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

test("prefix trim cleans session_asset, releases blob_v2/blob_ref_v2, preserves shared/standalone blobs and reclaims disk files post-COMMIT", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "codenomad-trim-v2-"))
  const blobsDir = path.join(dir, "blobs")
  mkdirSync(blobsDir, { recursive: true })
  const db = new DatabaseSync(path.join(dir, "opencode.db"))
  const scope = { directory: "/repo", projectID: "p", sessionID: "s" }
  const binding = { key: storageKey("binding"), nonce: "n", directory: "/repo", workspaceID: undefined, projectID: "p" }
  const read = () => previewTrim(db, scope, new AbortController().signal)
  const writeBlob = (label: string) => {
    const bytes = Buffer.from(label)
    const hash = createHash("sha256").update(bytes).digest("hex")
    const file = path.join(blobsDir, hash)
    writeFileSync(file, bytes)
    chmodSync(file, 0o400)
    return { hash, file, bytes: bytes.byteLength }
  }
  try {
    const priv = writeBlob("trim-private-v2")
    const shared = writeBlob("trim-shared-v2")
    const standalone = writeBlob("trim-standalone-v2")
    db.exec(`PRAGMA foreign_keys = ON;
      CREATE TABLE session_v2(id TEXT PRIMARY KEY,directory TEXT,project_id TEXT,workspace_id TEXT,revert TEXT,time_suspended INTEGER,time_compacting INTEGER);
      INSERT INTO session_v2 VALUES('s','/repo','p',NULL,NULL,NULL,NULL),('fork','/repo','p',NULL,NULL,NULL,NULL);
      CREATE TABLE session_inbox(session_id TEXT);
      CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY,owner_id TEXT);
      INSERT INTO event_sequence VALUES('s',NULL);
      CREATE TABLE event(aggregate_id TEXT);
      CREATE TABLE kv(key TEXT PRIMARY KEY,value TEXT,time_created INTEGER,time_updated INTEGER);
      CREATE TABLE session_message(id TEXT PRIMARY KEY,session_id TEXT,type TEXT,seq INTEGER,data TEXT);
      CREATE TABLE session_part(message_id TEXT NOT NULL REFERENCES session_message(id) ON DELETE CASCADE,
        session_id TEXT NOT NULL,ordinal INTEGER NOT NULL,type TEXT NOT NULL,call_id TEXT,
        time_created INTEGER NOT NULL,time_updated INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(message_id,ordinal));
      CREATE TABLE blob_v2(id TEXT PRIMARY KEY,session_id TEXT,hash TEXT NOT NULL,mime TEXT NOT NULL,bytes INTEGER NOT NULL);
      CREATE TABLE blob_ref_v2(session_id TEXT NOT NULL REFERENCES session_v2(id) ON DELETE CASCADE,
        message_id TEXT NOT NULL,blob_id TEXT NOT NULL REFERENCES blob_v2(id) ON DELETE CASCADE,seq INTEGER NOT NULL,
        PRIMARY KEY(session_id,message_id,blob_id));
      CREATE TABLE session_asset(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES session_v2(id) ON DELETE CASCADE,
        message_id TEXT NOT NULL,seq INTEGER NOT NULL,position INTEGER NOT NULL,
        blob_id TEXT REFERENCES blob_v2(id) ON DELETE SET NULL);
      INSERT INTO session_message VALUES ('old','s','user',1,'{"text":"old"}'),('reply','s','assistant',2,'{}'),
        ('copy','fork','user',1,'{}'),('keep','s','user',3,'{"text":"keep"}'),('large','s','assistant',4,'{}'),('new','s','user',5,'{}');
      INSERT INTO session_part VALUES ('reply','s',0,'text',NULL,0,0,'{"type":"text","text":"old"}');`)
    db.prepare("INSERT INTO kv VALUES(?,?,0,0)").run(binding.key, JSON.stringify(binding.nonce))
    db.prepare("INSERT INTO blob_v2 VALUES (?,?,?,'image/png',?)").run("b_priv", "s", priv.hash, priv.bytes)
    db.prepare("INSERT INTO blob_v2 VALUES (?,?,?,'image/png',?)").run("b_shared_s", "s", shared.hash, shared.bytes)
    db.prepare("INSERT INTO blob_v2 VALUES (?,?,?,'image/png',?)").run("b_shared_fork", "fork", shared.hash, shared.bytes)
    db.prepare("INSERT INTO blob_v2 VALUES (?,?,?,'image/png',?)").run("b_stand_ref", "s", standalone.hash, standalone.bytes)
    db.prepare("INSERT INTO blob_v2 VALUES (?,?,?,'image/png',?)").run("b_standalone", "s", standalone.hash, standalone.bytes)
    db.prepare("INSERT INTO blob_ref_v2 VALUES ('s','old','b_priv',1),('s','old','b_shared_s',1),('fork','copy','b_shared_fork',1),('s','old','b_stand_ref',1)").run()
    db.prepare("INSERT INTO session_asset VALUES ('a_old','s','old',1,0,'b_priv'),('a_reply','s','reply',2,0,NULL),('a_keep','s','keep',3,0,NULL),('a_fork','fork','copy',1,0,'b_shared_fork')").run()
    const insertPart = db.prepare("INSERT INTO session_part VALUES ('large','s',?,'text',NULL,0,0,?)")
    const part = JSON.stringify({ type: "text", text: "x".repeat(8 * 1024 * 1024) })
    for (let i = 0; i < 8; i++) insertPart.run(i, part)

    const { revision, count, keepID } = await read()
    assert.equal(count, 2)
    assert.equal(keepID, "keep")
    const apply = () => trimTransaction(db, { sessionID: "s", revision, count, keepID: "keep" },
      () => validateClaimFence(db, "s", binding), storageKey("receipt/"))

    // Blocked trim rolls back and leaves disk files and session_asset intact.
    db.exec("UPDATE session_message SET data='{\"text\":\"changed\"}' WHERE id='old'")
    assert.deepEqual(apply(), { status: "blocked", reason: "conflict" })
    assert.equal(existsSync(priv.file), true)
    assert.equal(db.prepare("SELECT count(*) AS n FROM session_asset").get()!.n, 4)
    db.exec("UPDATE session_message SET data='{\"text\":\"old\"}' WHERE id='old'")

    const result = apply()
    assert.equal(result.status, "pruned")
    assert.deepEqual(db.prepare("SELECT id FROM session_asset ORDER BY id").all().map(r => r.id), ["a_fork", "a_keep"])
    assert.deepEqual(db.prepare("SELECT id FROM blob_v2 ORDER BY id").all().map(r => r.id), ["b_shared_fork", "b_standalone"])
    assert.equal(existsSync(priv.file), false, "unreferenced private blob_v2 file is reclaimed post-COMMIT")
    assert.equal(existsSync(shared.file), true, "shared hash disk file stays for fork's blob_v2 row")
    assert.equal(existsSync(standalone.file), true, "standalone blob_v2 disk file stays intact")
  } finally {
    db.close()
    rmSync(dir, { recursive: true, force: true })
  }
})
