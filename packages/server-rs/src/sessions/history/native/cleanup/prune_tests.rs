//! A wrong prune removes or rewrites history for good: these rows and receipts are what the
//! plugin's `pruneTransaction` writes on `fixture.sql`.
use super::{
    super::js::mask_lone_surrogates,
    Selection, Target,
    gate::Marker,
    prune::{Request, batch, message, slices},
    unmask_lone_surrogates,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{cell::Cell, path::Path};

const ANSWER: &str = "3a5a2239ceb5a64e0d619eb9441a17b6ba32a173271bbf9775daf8efcb2eb5b1";
const SPLIT: &str = "c1044101135bbc675432897fbac5a5aea8e7d6de3f23f3f363e2d5b69d2772d1";
const BLOB: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RECEIPT: &str = "plugin:0063006f00640065006e006f006d00610064:pruning/receipt/";

fn row(conn: &Connection, id: &str) -> String {
    conn.query_row("SELECT data FROM session_message WHERE id=?1", [id], |row| row.get(0)).unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0)).unwrap()
}

/// The fixture with what a write requires. The answer is spelled as `JSON.stringify` spells it,
/// which is how OpenCode stores a message.
fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("fixture.sql")).unwrap();
    conn.execute_batch(
        "ALTER TABLE session_v2 ADD COLUMN time_suspended INTEGER;
         ALTER TABLE session_v2 ADD COLUMN time_compacting INTEGER;
         CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY, owner_id TEXT);
         CREATE TABLE event(aggregate_id TEXT);
         CREATE TABLE space(space TEXT NOT NULL, key TEXT NOT NULL, value TEXT, revision INTEGER NOT NULL,
           PRIMARY KEY(space, key));
         CREATE TABLE kv(key TEXT PRIMARY KEY, value TEXT, time_created INTEGER, time_updated INTEGER);
         INSERT INTO space VALUES('codenomad.database-proof','write','fresh',7);
         INSERT INTO event_sequence VALUES('s', NULL);",
    )
    .unwrap();
    let stored = row(&conn, "answer");
    let clean = mask_lone_surrogates(&stored).unwrap_or_else(|| stored.clone());
    let mut written = String::new();
    super::super::js::parse(&clean, &Cell::new(usize::MAX)).unwrap().stringify(&mut written);
    conn.execute("UPDATE session_message SET data=?1 WHERE id='answer'", [unmask_lone_surrogates(written)]).unwrap();
    conn
}

fn run<T>(job: impl FnOnce(&Marker, &Target<'_>) -> T) -> T {
    let marker =
        Marker { value: "fresh".into(), revision: 7, unchanged: Box::new(|| true), contended: Default::default() };
    job(&marker, &Target { session: "s", directory: "/repo", project: "p" })
}

fn request<'a>(message: &'a str, revision: &'a str, selection: Selection<'a>) -> Request<'a> {
    Request { message, revision, selection, counts: (None, None) }
}

fn prune(conn: &mut Connection, dir: Option<&Path>, id: &str, revision: &str, selection: Selection<'_>) -> Value {
    run(|marker, target| message(conn, marker, target, dir, &request(id, revision, selection)))
}

fn pruned(id: &str, revision: &str, removed: usize) -> Value {
    json!({ "status": "pruned", "messageID": id, "revision": revision, "removedCount": removed })
}

fn receipts(conn: &Connection) -> Vec<(String, String)> {
    let mut stmt = conn.prepare("SELECT key, value FROM kv").unwrap();
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    rows.map(Result::unwrap).collect()
}

fn receipt(hash: &str, id: &str, revision: &str, removed: usize) -> Vec<(String, String)> {
    let value = format!(
        "{{\"status\":\"pruned\",\"messageID\":\"{id}\",\"revision\":\"{revision}\",\"removedCount\":{removed}}}"
    );
    vec![(format!("{RECEIPT}{hash}"), value)]
}

const TEXT: &str = "{\"type\":\"text\",\"text\":\"é \u{1f600} </script> \u{2028} \\u0001\"}";

#[test]
fn a_prune_writes_what_the_plugin_writes() {
    let after = "caaf633c78ec462a102bf24096be9dc48f68cd179dcc3c85a69e6faa2501ed3d";
    let mut conn = database();
    assert_eq!(prune(&mut conn, None, "answer", ANSWER, Selection::All), pruned("answer", after, 4));
    assert_eq!(row(&conn, "answer"), format!("{{\"time\":{{\"created\":1,\"completed\":2}},\"content\":[{TEXT}]}}"));
    let key = "e9fe0705dfb84247417f6ddd99621861f1c3dd7bd89ac0f4ec0fd8c908642202";
    assert_eq!(receipts(&conn), receipt(key, "answer", after, 4));
    assert_eq!((count(&conn, "blob_ref"), count(&conn, "blob")), (0, 0));
    // A retry is answered from the receipt.
    assert_eq!(prune(&mut conn, None, "answer", ANSWER, Selection::All), pruned("answer", after, 4));
    assert_eq!(receipts(&conn).len(), 1);

    let after = "79cead2953b4e11f8c02ac0c3f227295e832f4a16194cf73394a25b47494aa9e";
    let mut conn = database();
    assert_eq!(prune(&mut conn, None, "answer", ANSWER, Selection::Indexes(&[3, 4])), pruned("answer", after, 2));
    let kept = "{\"type\":\"reasoning\",\"text\":\"thinking\",\"state\":{\"2\":0,\"10\":1,\"b\":1e+21,\"a\":1.5e-7,\
                \"é\":true,\"\u{e000}\":null,\"\u{1f600}\":0.000001}},\
                {\"type\":\"reasoning\",\"text\":\"both\",\"state\":{\"old\":1},\"native\":{\"new\":2}}";
    assert_eq!(
        row(&conn, "answer"),
        format!("{{\"time\":{{\"created\":1,\"completed\":2}},\"content\":[{TEXT},{kept}]}}")
    );
    let key = "da57ffd83bf732e3e05ecbef5dac91b9595e1c38e57bba45b17ca4ab40aefd1f";
    assert_eq!(receipts(&conn), receipt(key, "answer", after, 2));
}

#[test]
fn a_split_answer_loses_the_parts_and_positions_asked_for() {
    let tail = "{\"time\":{\"created\":3,\"completed\":4},\"content\":[{\"type\":\"text\",\"text\":\"tail\"}]}";
    let parts = |conn: &Connection| {
        let mut stmt = conn.prepare("SELECT ordinal FROM session_part WHERE message_id='split' ORDER BY 1").unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0)).unwrap();
        rows.map(Result::unwrap).collect::<Vec<_>>()
    };
    let after = "05615a775f2571778a3b55d7abe750a03be7c5eebc1779175d833cc383b7d861";
    let mut conn = database();
    assert_eq!(prune(&mut conn, None, "split", SPLIT, Selection::Indexes(&[1])), pruned("split", after, 1));
    assert_eq!((row(&conn, "split"), parts(&conn)), (tail.to_owned(), vec![0]));
    let key = "6118fe8e86b583b0de2c481c717e4df47019496a79e864aa36243c475638f56a";
    assert_eq!(receipts(&conn), receipt(key, "split", after, 1));

    let after = "cec98eeb86d184557573b5feda68544fa707a00bd68efaba95f9778cafbfee62";
    let mut conn = database();
    assert_eq!(prune(&mut conn, None, "split", SPLIT, Selection::All), pruned("split", after, 2));
    assert_eq!((row(&conn, "split"), parts(&conn)), (tail.to_owned(), vec![]));

    let after = "f1d122f3be2ba5047c574521116d162ad51b22a677ae1b32d8b5af66475322b3";
    let mut conn = database();
    assert_eq!(prune(&mut conn, None, "split", SPLIT, Selection::Only("reasoning")), pruned("split", after, 1));
    let key = "254ebc20034dab1e575a78a17456e3edb1abe3f151e2c9c2b9e0ce3041f1f115";
    assert_eq!(receipts(&conn), receipt(key, "split", after, 1));

    // Without the first part, the second keeps its ordinal.
    let mut conn = database();
    assert_eq!(prune(&mut conn, None, "split", SPLIT, Selection::Indexes(&[0]))["status"], "pruned");
    assert_eq!((row(&conn, "split"), parts(&conn)), (tail.to_owned(), vec![1]));
}

#[test]
fn a_kept_part_comes_back_as_it_was_stored() {
    let mut conn = database();
    let before = row(&conn, "answer");
    // A number past plain spelling and half a surrogate pair, both in parts that stay.
    assert!(before.contains("1e+21") && before.contains("cut \\ud83d\""));
    assert_eq!(prune(&mut conn, None, "answer", ANSWER, Selection::Indexes(&[2, 4]))["status"], "pruned");
    let both = ",{\"type\":\"reasoning\",\"text\":\"both\",\"state\":{\"old\":1},\"native\":{\"new\":2}}";
    let shot = &before[before.find(",{\"type\":\"tool\",\"id\":\"t2\"").unwrap()..before.len() - 2];
    assert_eq!(row(&conn, "answer"), before.replace(both, "").replace(shot, ""));
}

/// A prune rewrites the message, which reindexes it: what is kept must stay searchable, once.
#[test]
fn a_pruned_answer_stays_searchable() {
    // The revision of the answer below, the same for both storages.
    let revision = "4a6fbc45b9b144b63cb806729e7ed65bdff5cb99482efd172d4076cb6dded2dd";
    let inline = "INSERT INTO session_message VALUES('m','s','assistant',1,1,1,
        '{\"time\":{\"completed\":2},\"content\":[{\"type\":\"reasoning\",\"text\":\"gone\"},
          {\"type\":\"text\",\"text\":\"kept\"}]}')";
    let split = "INSERT INTO session_message VALUES('m','s','assistant',1,1,1,
          '{\"time\":{\"completed\":2},\"content\":[]}');
        INSERT INTO session_part VALUES('m','s',0,'reasoning',NULL,1,1,'{\"type\":\"reasoning\",\"text\":\"gone\"}'),
          ('m','s',1,'text',NULL,1,1,'{\"type\":\"text\",\"text\":\"kept\"}')";
    for layout in [include_str!("audited_compact.sql"), include_str!("audited_text.sql")] {
        for answer in [inline, split] {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(layout).unwrap();
            conn.execute_batch(
                "CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY, owner_id TEXT);
                 CREATE TABLE event(aggregate_id TEXT);
                 CREATE TABLE space(space TEXT NOT NULL, key TEXT NOT NULL, value TEXT, revision INTEGER NOT NULL,
                   PRIMARY KEY(space, key));
                 INSERT INTO space VALUES('codenomad.database-proof','write','fresh',7);
                 INSERT INTO session_v2(id, directory, project_id) VALUES('s','/repo','p');
                 INSERT INTO event_sequence VALUES('s', NULL);",
            )
            .unwrap();
            conn.execute_batch(answer).unwrap();
            let found = |conn: &Connection| -> (i64, i64) {
                let count = |sql: &str| conn.query_row(sql, [], |row| row.get(0)).unwrap();
                (
                    count("SELECT count(*) FROM session_search WHERE session_search MATCH 'kept'"),
                    count("SELECT count(*) FROM session_search_document WHERE source_id='m'"),
                )
            };
            assert_eq!(found(&conn), (1, 1));
            assert_eq!(prune(&mut conn, None, "m", revision, Selection::All)["status"], "pruned");
            assert_eq!(found(&conn), (1, 1));
        }
    }
}

#[test]
fn a_slice_out_of_time_is_tried_once_more_and_two_slow_ones_end_the_batch() {
    let done = || json!({ "status": "pruned" });
    let ended = |reason: &str| json!({ "status": "blocked", "reason": reason });
    let outcomes = |mut script: Vec<(Result<Vec<Value>, &'static str>, bool)>| {
        script.reverse();
        let results = slices(3, |_| script.pop().expect("no further slice"));
        assert!(script.is_empty(), "a slice was not asked for");
        results
    };
    let out_of_time = || (Err("maintenance_required"), true);
    // Retried after time ran out, and counted afresh after a quick slice.
    assert_eq!(
        outcomes(vec![out_of_time(), (Ok(vec![done()]), false), out_of_time(), (Ok(vec![done(), done()]), false)]),
        vec![done(), done(), done()]
    );
    // Two slow ones in a row, refused or committed, end it.
    let maintenance = ended("maintenance_required");
    assert_eq!(outcomes(vec![out_of_time(), out_of_time()]), vec![maintenance.clone(); 3]);
    assert_eq!(outcomes(vec![(Ok(vec![done()]), true), (Ok(vec![done()]), true)]), vec![done(), done(), maintenance]);
    // Any other reason ends it at once, however long the slice took.
    for reason in ["unavailable", "not_deletable", "unsupported_storage"] {
        assert_eq!(outcomes(vec![(Err(reason), true)]), vec![ended(reason); 3]);
    }
}

#[test]
fn a_refused_candidate_leaves_its_message_and_not_the_others() {
    let mut conn = database();
    let (split, answer) = (row(&conn, "split"), row(&conn, "answer"));
    let results = run(|marker, target| {
        let requests = [request("split", ANSWER, Selection::All), request("answer", ANSWER, Selection::All)];
        batch(&mut conn, marker, target, None, &requests)
    });
    assert_eq!(results[0], json!({ "status": "blocked", "reason": "conflict" }));
    assert_eq!(results[1]["status"], "pruned");
    assert_eq!((row(&conn, "split"), count(&conn, "session_part WHERE message_id='split'")), (split, 2));
    assert_ne!(row(&conn, "answer"), answer);
}

#[test]
fn a_receipt_that_cannot_be_stored_rolls_the_prune_back() {
    let mut conn = database();
    conn.execute_batch(
        "DROP TABLE kv; CREATE TABLE kv(key TEXT, value TEXT, time_created INTEGER CHECK(0), time_updated INTEGER)",
    )
    .unwrap();
    let answer = row(&conn, "answer");
    assert_eq!(
        prune(&mut conn, None, "answer", ANSWER, Selection::All),
        json!({ "status": "blocked", "reason": "unsupported_storage" })
    );
    assert_eq!((row(&conn, "answer"), count(&conn, "blob_ref")), (answer, 1));
}

/// A blob file another message still names must survive.
#[test]
fn a_blob_file_goes_only_with_its_last_reference() {
    for shared in [true, false] {
        // A unique name, and `create_dir` fails where something already sits.
        // nosemgrep: rust.lang.security.temp-dir.temp-dir
        let dir = std::env::temp_dir().join(format!("codenomad-prune-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join(BLOB);
        std::fs::write(&file, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff]).unwrap();
        let mut permissions = std::fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&file, permissions).unwrap();
        let mut conn = database();
        conn.execute_batch(
            "CREATE TABLE blob_v2(id TEXT PRIMARY KEY, session_id TEXT, hash TEXT NOT NULL, mime TEXT NOT NULL,
               bytes INTEGER NOT NULL);
             CREATE TABLE blob_ref_v2(session_id TEXT NOT NULL, message_id TEXT NOT NULL, blob_id TEXT NOT NULL,
               seq INTEGER NOT NULL DEFAULT 0);",
        )
        .unwrap();
        conn.execute("INSERT INTO blob_v2 VALUES('b','s',?1,'image/png',10)", [BLOB]).unwrap();
        conn.execute_batch("INSERT INTO blob_ref_v2 VALUES('s','answer','b',0)").unwrap();
        if shared {
            conn.execute("INSERT INTO blob_ref_v2 VALUES(?1,'other','b',0)", params!["s"]).unwrap();
        }
        assert_eq!(prune(&mut conn, Some(&dir), "answer", ANSWER, Selection::All)["status"], "pruned");
        assert_eq!((file.exists(), count(&conn, "blob_v2")), (shared, i64::from(shared)));
        std::fs::remove_dir_all(&dir).ok();
    }
}

/// A file an earlier write could not delete goes with a later one, unless a reference came back.
#[test]
fn a_freed_file_left_behind_goes_with_a_later_write() {
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let dir = std::env::temp_dir().join(format!("codenomad-prune-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let [left, back, stuck] = ["1", "2", "3"].map(|letter| letter.repeat(64));
    let mut conn = database();
    conn.execute_batch(
        "CREATE TABLE blob_v2(id TEXT PRIMARY KEY, session_id TEXT, hash TEXT NOT NULL, mime TEXT NOT NULL,
           bytes INTEGER NOT NULL);
         CREATE TABLE blob_ref_v2(session_id TEXT NOT NULL, message_id TEXT NOT NULL, blob_id TEXT NOT NULL,
           seq INTEGER NOT NULL DEFAULT 0);",
    )
    .unwrap();
    conn.execute("INSERT INTO blob_v2 VALUES('b','t',?1,'image/png',1)", [&back]).unwrap();
    std::fs::write(dir.join(&left), [0]).unwrap();
    std::fs::write(dir.join(&back), [0]).unwrap();
    // A directory cannot be deleted as a file.
    std::fs::create_dir(dir.join(&stuck)).unwrap();
    for hash in [&left, &back, &stuck] {
        conn.execute("INSERT INTO kv VALUES('codenomad/freed-blob/' || ?1,'true',1,1)", [hash]).unwrap();
    }
    assert_eq!(prune(&mut conn, Some(&dir), "answer", ANSWER, Selection::All)["status"], "pruned");
    assert_eq!([&left, &back].map(|hash| dir.join(hash).exists()), [false, true]);
    let listed: String =
        conn.query_row("SELECT group_concat(key) FROM kv WHERE key LIKE 'codenomad/%'", [], |row| row.get(0)).unwrap();
    assert_eq!(listed, format!("codenomad/freed-blob/{stuck}"));
    std::fs::remove_dir_all(&dir).ok();
}
