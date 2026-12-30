use super::{
    media::{BlobSource, BlobStorage, MediaError, base64_decoded_len},
    media_stream::write_message_with_media,
    preview::{OutlinePreviewRequest, read_outline_previews_in_tx},
    project::ReadError,
    window::{NavigationTarget, WindowRequest, read_window_in_tx},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::PathBuf};

const BASE_DDL: &str = "
CREATE TABLE session_v2(
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL, workspace_id TEXT,
  directory TEXT NOT NULL, revert TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL
);
CREATE TABLE session_message(
  id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL,
  time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL
);
CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);
CREATE TABLE blob_v2(
  id TEXT PRIMARY KEY, session_id TEXT, hash TEXT NOT NULL, mime TEXT NOT NULL, bytes INTEGER NOT NULL
);
CREATE TABLE blob_ref_v2(
  session_id TEXT NOT NULL, message_id TEXT NOT NULL, blob_id TEXT NOT NULL, seq INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE blob(hash TEXT PRIMARY KEY, data BLOB NOT NULL);
CREATE TABLE blob_ref(session_id TEXT NOT NULL, message_id TEXT NOT NULL, hash TEXT NOT NULL);
";

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> Self {
        let dir = crate::shared::test_dir(&format!("cn-native-media-{label}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dunce::canonicalize(&dir).unwrap())
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn deterministic_bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| seed.wrapping_add((i.wrapping_mul(31) ^ (i >> 5)) as u8)).collect()
}

#[test]
fn streaming_base64_covers_chunk_boundaries_escaped_mime_and_duplicate_data_key() {
    let dir = TempDir::new("stream-b64");
    let blobs_dir = dir.0.join("blobs");
    fs::create_dir_all(&blobs_dir).unwrap();

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();

    // Exact chunk-size boundaries (49152, 49153, 49154) plus multi-block (150000) for both
    // blob_v2 (disk) and legacy SQLite `blob`.
    let sizes = [49_152usize, 49_153, 49_154, 150_000];
    let mut v2_expected = Vec::new();
    let mut legacy_expected = Vec::new();
    let mut tool_items = Vec::new();

    for (idx, &sz) in sizes.iter().enumerate() {
        let v2_bytes = deterministic_bytes(sz, 0x10 + idx as u8);
        let v2_hash = sha256_hex(&v2_bytes);
        fs::write(blobs_dir.join(&v2_hash), &v2_bytes).unwrap();
        conn.execute(
            "INSERT INTO blob_v2 VALUES(?,'s1',?,'application/octet-stream',?)",
            rusqlite::params![format!("v2_{idx}"), &v2_hash, sz as i64],
        )
        .unwrap();
        conn.execute("INSERT INTO blob_ref_v2 VALUES('s1','m_tool',?,0)", [format!("v2_{idx}")]).unwrap();
        let mime = if idx == 0 { r#"image/x-"quoted"\png"# } else { "image/png" };
        let expected_uri = format!("data:{mime};base64,{}", STANDARD.encode(&v2_bytes));
        v2_expected.push(expected_uri);
        tool_items.push(
            json!({ "type": "file", "mime": mime, "name": format!("v2_{sz}.bin"), "uri": format!("media:{v2_hash}") }),
        );

        let leg_bytes = deterministic_bytes(sz, 0x80 + idx as u8);
        let leg_hash = sha256_hex(&leg_bytes);
        conn.execute("INSERT INTO blob VALUES(?,?)", rusqlite::params![&leg_hash, &leg_bytes]).unwrap();
        conn.execute("INSERT INTO blob_ref VALUES('s1','m_tool',?)", [&leg_hash]).unwrap();
        legacy_expected.push(format!("data:image/png;base64,{}", STANDARD.encode(&leg_bytes)));
        tool_items.push(json!({ "type": "file", "mime": "image/png", "name": format!("leg_{sz}.bin"), "uri": format!("media:{leg_hash}") }));
    }

    // User file that already carries a stale `"data"` key alongside `"uri": "media:<hash>"`.
    let user_bytes = deterministic_bytes(49_153, 0xCC);
    let user_hash = sha256_hex(&user_bytes);
    fs::write(blobs_dir.join(&user_hash), &user_bytes).unwrap();
    conn.execute(
        "INSERT INTO blob_v2 VALUES('v2_u','s1',?,'application/pdf',?)",
        rusqlite::params![&user_hash, user_bytes.len() as i64],
    )
    .unwrap();
    conn.execute("INSERT INTO blob_ref_v2 VALUES('s1','m_user','v2_u',0)", []).unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m_user','s1','user',1,100,100,?)",
        [json!({
            "time": { "created": 100 },
            "text": "with stale data key",
            "files": [{
                "name": "doc.pdf",
                "mime": "application/pdf",
                "data": "STALE_VALUE_MUST_BE_REPLACED",
                "uri": format!("media:{user_hash}")
            }]
        })
        .to_string()],
    )
    .unwrap();

    conn.execute(
        "INSERT INTO session_message VALUES('m_tool','s1','assistant',2,101,102,?)",
        [json!({
            "time": { "created": 101, "completed": 102 },
            "content": [{
                "type": "tool",
                "id": "call_1",
                "name": "img",
                "state": { "status": "completed", "content": tool_items }
            }]
        })
        .to_string()],
    )
    .unwrap();

    let req = WindowRequest {
        session_id: "s1".into(),
        target: NavigationTarget::Latest,
        reference_files: false,
        filter: None,
    };
    let raw_out = read_window_in_tx(&conn, &req, None, false, Some(&blobs_dir), &|| false).unwrap();
    let raw_text = std::str::from_utf8(&raw_out).unwrap();
    assert!(!raw_text.contains("STALE_VALUE_MUST_BE_REPLACED"), "existing data key must not be duplicated");

    let parsed: Value = serde_json::from_slice(&raw_out).unwrap();
    assert_eq!(parsed["status"], "window");
    let msgs = parsed["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["files"][0]["data"], STANDARD.encode(&user_bytes));
    assert!(msgs[0]["files"][0].get("uri").is_none());

    let out_items = msgs[1]["content"][0]["state"]["content"].as_array().unwrap();
    for (idx, expected) in v2_expected.iter().enumerate() {
        assert_eq!(out_items[idx * 2]["uri"].as_str().unwrap(), expected.as_str(), "v2 mismatch at idx={idx}");
    }
    for (idx, expected) in legacy_expected.iter().enumerate() {
        assert_eq!(out_items[idx * 2 + 1]["uri"].as_str().unwrap(), expected.as_str(), "legacy mismatch at idx={idx}");
    }
}

#[test]
fn stream_blob_base64_rejects_size_change_and_non_regular_entry() {
    let dir = TempDir::new("stream-guards");
    let blobs_dir = dir.0.join("blobs");
    fs::create_dir_all(&blobs_dir).unwrap();

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    let storage = BlobStorage::inspect(&conn, Some(&blobs_dir), &|| false).unwrap();

    // 1. Disk file whose actual size differs from expected `BlobSource::Disk(expected)` (grew or shrank).
    let actual = b"actual-file-bytes-1234";
    let hash = sha256_hex(actual);
    fs::write(blobs_dir.join(&hash), actual).unwrap();
    let msg = json!({
        "id": "m1",
        "type": "user",
        "time": { "created": 1 },
        "files": [{ "name": "a.bin", "mime": "application/octet-stream", "uri": format!("media:{hash}") }]
    });
    for wrong_expected in [actual.len() as u64 - 4, actual.len() as u64 + 4] {
        let mut sources = HashMap::new();
        sources.insert(hash.clone(), BlobSource::Disk(wrong_expected));
        let mut out = Vec::new();
        let err = write_message_with_media(&mut out, &msg, &conn, &storage, true, &sources, 1024 * 1024, &|| false);
        assert!(matches!(err, Err(MediaError::Fallback("blob_size_changed"))), "expected size-change fallback");
    }

    // 2. Non-regular entry (directory) reached directly inside `stream_blob_base64`.
    let dir_hash = sha256_hex(b"non-regular-in-stream");
    fs::create_dir_all(blobs_dir.join(&dir_hash)).unwrap();
    let dir_msg = json!({
        "id": "m2",
        "type": "user",
        "time": { "created": 1 },
        "files": [{ "name": "b.bin", "mime": "application/octet-stream", "uri": format!("media:{dir_hash}") }]
    });
    let mut sources = HashMap::new();
    sources.insert(dir_hash, BlobSource::Disk(16));
    let mut out = Vec::new();
    let err = write_message_with_media(&mut out, &dir_msg, &conn, &storage, true, &sources, 1024 * 1024, &|| false);
    assert!(matches!(err, Err(MediaError::Fallback(_))), "expected non-regular fallback in stream_blob_base64");
}

#[test]
fn preview_invalid_json_without_split_parts_falls_back_instead_of_blocking() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
    conn.execute("INSERT INTO session_message VALUES('m_bad','s1','assistant',1,1,1,'{not valid json')", []).unwrap();

    let res = read_outline_previews_in_tx(
        &conn,
        &OutlinePreviewRequest { session_id: "s1".into(), message_ids: vec!["m_bad".into()] },
        None,
        false,
        &|| false,
    );
    assert_eq!(res, Err(ReadError::Fallback("preview_json_parse")));
}

#[test]
fn hash_canonical_inline_user_file_matches_plugin_contract() {
    use super::user_files::{USER_FILE_BYTES, hash_canonical_inline_user_file};

    let mut decode_buf = Vec::new();
    let mut encode_buf = String::new();
    let check = |input: &str, decode_buf: &mut Vec<u8>, encode_buf: &mut String| {
        hash_canonical_inline_user_file(input, decode_buf, encode_buf)
    };

    // Empty string is canonical base64 for 0 bytes (same as plugin `Buffer.from("", "base64")`).
    assert_eq!(check("", &mut decode_buf, &mut encode_buf), Some(sha256_hex(b"")));

    // Chunk boundary sizes and multi-block payloads.
    for size in [49_152usize, 49_153, 49_154, 150_000] {
        let raw: Vec<u8> = (0..size).map(|i| ((i.wrapping_mul(31) ^ (i >> 5)) & 0xff) as u8).collect();
        let b64 = STANDARD.encode(&raw);
        assert_eq!(check(&b64, &mut decode_buf, &mut encode_buf), Some(sha256_hex(&raw)), "failed for raw len {size}");
    }

    // Exact 8 MiB raw limit accepted; 8 MiB + 1 raw bytes refused (even though base64 length matches).
    let exact_limit = vec![0x5au8; USER_FILE_BYTES as usize];
    assert_eq!(check(&STANDARD.encode(&exact_limit), &mut decode_buf, &mut encode_buf), Some(sha256_hex(&exact_limit)));
    let over_limit = vec![0x5au8; (USER_FILE_BYTES as usize) + 1];
    assert_eq!(check(&STANDARD.encode(&over_limit), &mut decode_buf, &mut encode_buf), None);

    // "=" padding at the end of a non-final 64 KiB block must be refused.
    let mid_pad_one = format!("{}={}AAAA", "A".repeat(65_535), "");
    assert_eq!(check(&mid_pad_one, &mut decode_buf, &mut encode_buf), None);
    let mid_pad_two = format!("{}==AAAA", "A".repeat(65_534));
    assert_eq!(check(&mid_pad_two, &mut decode_buf, &mut encode_buf), None);

    // Non-canonical trailing bits ("AB==" decodes to [0] which re-encodes to "AA==").
    assert_eq!(check("AB==", &mut decode_buf, &mut encode_buf), None);

    // Embedded newlines (both 4-aligned and unaligned lengths) must be refused.
    assert_eq!(check("AAAA\nAAAA", &mut decode_buf, &mut encode_buf), None);
    assert_eq!(check("AAA\nAAAA", &mut decode_buf, &mut encode_buf), None);
    assert_eq!(check("AA\nAA", &mut decode_buf, &mut encode_buf), None);
}

#[test]
fn media_visible_checks_undo_boundary_session_scope_and_large_rows() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo','m_rev',10,20)", []).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s2','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m_tool','s1','assistant',1,1,1,?)",
        [json!({ "time": { "created": 1 }, "content": [{ "type": "tool", "id": "t", "name": "read", "state": { "status": "completed" } }] }).to_string()],
    )
    .unwrap();
    let huge = "x".repeat(16 * 1024 * 1024 + 32);
    conn.execute(
        "INSERT INTO session_message VALUES('m_huge','s1','user',2,2,2,?)",
        [format!(r#"{{"time":{{"created":2}},"text":"{huge}"}}"#)],
    )
    .unwrap();
    conn.execute("INSERT INTO session_message VALUES('m_rev','s1','user',3,3,3,'{}')", []).unwrap();
    conn.execute("INSERT INTO session_message VALUES('m_after','s1','user',4,4,4,'{}')", []).unwrap();
    conn.execute("INSERT INTO session_message VALUES('m_other','s2','user',1,1,1,'{}')", []).unwrap();

    assert_eq!(super::lookup::media_visible_in_tx(&conn, "s1", "m_rev", "m_tool", &|| false), Ok(true));
    assert_eq!(super::lookup::media_visible_in_tx(&conn, "s1", "m_rev", "m_huge", &|| false), Ok(true));
    assert_eq!(super::lookup::media_visible_in_tx(&conn, "s1", "m_rev", "m_rev", &|| false), Ok(false));
    assert_eq!(super::lookup::media_visible_in_tx(&conn, "s1", "m_rev", "m_after", &|| false), Ok(false));
    assert_eq!(super::lookup::media_visible_in_tx(&conn, "s1", "m_rev", "missing", &|| false), Ok(false));
    assert_eq!(super::lookup::media_visible_in_tx(&conn, "s1", "m_rev", "m_other", &|| false), Ok(false));
    assert_eq!(super::lookup::media_visible_in_tx(&conn, "s1", "missing_boundary", "m_after", &|| false), Ok(true));
}

/// A wrong answer here would refuse or serve a file without any sign of it.
#[test]
fn base64_lengths_are_the_decoder_s() {
    const ALPHABET: &[u8] = b"AEIQUYgw8B+/=-_ ";
    let mut quantum = [0usize; 4];
    for _ in 0..ALPHABET.len().pow(4) {
        let tail: String = quantum.iter().map(|&at| ALPHABET[at] as char).collect();
        for text in [format!("QUJD{tail}"), tail.clone(), tail[..3].to_owned()] {
            assert_eq!(base64_decoded_len(&text), STANDARD.decode(&text).ok().map(|bytes| bytes.len()), "{text:?}");
        }
        for digit in &mut quantum {
            *digit = (*digit + 1) % ALPHABET.len();
            if *digit != 0 {
                break;
            }
        }
    }
}
