//! Read-only SQLite connection setup, OpenCode storage-layout validation, header chunk
//! reading and byte-identical checkpoint digests.
use super::layout::message_type;
use rusqlite::{Connection, OpenFlags, OptionalExtension, types::ValueRef};
use serde::{Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

pub(super) const MESSAGE_LIMIT: i64 = 16 * 1024 * 1024;
pub(super) const USER_WINDOW_INPUT: i64 = 64 * 1024 * 1024;
pub(super) const MAX_PARTS: i64 = 100_001;
pub(super) const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
pub(super) const READ_BUSY_TIMEOUT: Duration = Duration::from_millis(1000);

pub(super) const BEFORE_REVERT: &str = " AND seq <= coalesce((SELECT revert_at.seq - 1 FROM session_message revert_at WHERE revert_at.id=?), 9223372036854775807)";
/// `BEFORE_REVERT` for a search joining `session_message raw` with `session_v2 s`.
pub(super) const BEFORE_SESSION_REVERT: &str = concat!(
    " AND (s.revert IS NULL OR json_valid(s.revert)=0 OR json_type(s.revert,'$.messageID')!='text'",
    " OR raw.seq <= coalesce((SELECT revert_at.seq - 1 FROM session_message revert_at ",
    "WHERE revert_at.id=json_extract(s.revert,'$.messageID') AND revert_at.session_id=s.id), 9223372036854775807))"
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StorageError {
    /// Known unsupported native storage shape reported as `blocked/unsupported_storage`.
    Unsupported,
    /// Unexpected schema or SQLite error -> no answer.
    Fallback(&'static str),
}

#[derive(Clone, Debug)]
pub(super) enum SqlScalar {
    Null,
    Int(i64),
    Text(String),
}

impl Serialize for SqlScalar {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            SqlScalar::Null => serializer.serialize_none(),
            SqlScalar::Int(v) => serializer.serialize_i64(*v),
            SqlScalar::Text(v) => serializer.serialize_str(v),
        }
    }
}

impl SqlScalar {
    /// Converts SQLite scalar types whose JSON representation matches JS `JSON.stringify`
    /// identically. `Real` (where `1.0` serializes differently) and `Blob` give no answer.
    pub(super) fn from_value_ref(v: ValueRef<'_>) -> Option<Self> {
        match v {
            ValueRef::Null => Some(SqlScalar::Null),
            ValueRef::Integer(i) => Some(SqlScalar::Int(i)),
            ValueRef::Text(b) => std::str::from_utf8(b).ok().map(|s| SqlScalar::Text(s.to_owned())),
            ValueRef::Real(_) | ValueRef::Blob(_) => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub(super) struct HeaderRow {
    pub(super) id: Box<str>,
    #[serde(rename = "type")]
    pub(super) kind: &'static str,
    pub(super) seq: i64,
    pub(super) time_updated: SqlScalar,
    pub(super) bytes: i64,
}

/// A directory as OpenCode stores it.
pub(super) fn storage_directory(directory: &str) -> String {
    if cfg!(windows) { directory.replace('\\', "/") } else { directory.to_owned() }
}

/// Opens an existing local SQLite database strictly read-only (`SQLITE_OPEN_READ_ONLY`, never
/// `SQLITE_OPEN_CREATE`), with `busy_timeout = 1000 ms` and `PRAGMA query_only=ON`.
pub(crate) fn open_readonly(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(READ_BUSY_TIMEOUT)?;
    conn.execute_batch("PRAGMA query_only=ON;")?;
    Ok(conn)
}

/// Verifies that `session_v2` and `session_message` expose the columns required by the native
/// reader. Unknown schemas give no answer.
pub(super) fn verify_base_schema(conn: &Connection) -> Result<(), StorageError> {
    let col_names = |table: &str| -> Result<Vec<String>, StorageError> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(|_| StorageError::Fallback("schema_inspect"))?;
        let rows =
            stmt.query_map([], |r| r.get::<_, String>(1)).map_err(|_| StorageError::Fallback("schema_inspect"))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|_| StorageError::Fallback("schema_inspect"))
    };

    let sess_cols = col_names("session_v2")?;
    for req in ["id", "project_id", "workspace_id", "directory", "revert", "time_created", "time_updated"] {
        if !sess_cols.iter().any(|c| c == req) {
            return Err(StorageError::Fallback("unknown_session_schema"));
        }
    }

    let msg_cols = col_names("session_message")?;
    for req in ["id", "session_id", "type", "seq", "time_updated", "data"] {
        if !msg_cols.iter().any(|c| c == req) {
            return Err(StorageError::Fallback("unknown_message_schema"));
        }
    }
    Ok(())
}

/// Validates `session_message` reserved column names and optional `session_part` storage layout
/// against `message-storage.ts`. Call only after `verify_session_row` proves this is the daemon's
/// database. Returns `Ok(true)` for split storage and `Ok(false)` for inline storage.
pub(super) fn detect_split_storage(conn: &Connection) -> Result<bool, StorageError> {
    struct Col {
        name: String,
        col_type: String,
        notnull: i64,
        pk: i64,
    }
    let table_cols = |table: &str| -> Result<Vec<Col>, StorageError> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(|_| StorageError::Fallback("schema_inspect"))?;
        let rows = stmt
            .query_map([], |r| Ok(Col { name: r.get(1)?, col_type: r.get(2)?, notnull: r.get(3)?, pk: r.get(5)? }))
            .map_err(|_| StorageError::Fallback("schema_inspect"))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|_| StorageError::Fallback("schema_inspect"))
    };

    let msg_cols = table_cols("session_message")?;
    if msg_cols.iter().any(|c| {
        let lower = c.name.to_ascii_lowercase();
        lower == "codenomad_stored_bytes" || lower == "codenomad_envelope"
    }) {
        return Err(StorageError::Unsupported);
    }

    let found: Option<String> = conn
        .query_row("SELECT type FROM sqlite_schema WHERE name='session_part'", [], |r| r.get(0))
        .optional()
        .map_err(|_| StorageError::Fallback("schema_inspect"))?;
    let Some(obj_type) = found else {
        return Ok(false);
    };
    if obj_type != "table" {
        return Err(StorageError::Unsupported);
    }
    let part_cols = table_cols("session_part")?;
    let required = ["message_id", "session_id", "ordinal", "type", "call_id", "time_created", "time_updated", "data"];
    for req in required {
        if !part_cols.iter().any(|c| c.name == req) {
            return Err(StorageError::Unsupported);
        }
    }
    for c in &part_cols {
        if required.contains(&c.name.as_str()) {
            let expected =
                if matches!(c.name.as_str(), "ordinal" | "time_created" | "time_updated") { "INTEGER" } else { "TEXT" };
            if c.col_type.to_uppercase() != expected || (c.name != "call_id" && c.notnull != 1) {
                return Err(StorageError::Unsupported);
            }
        }
    }
    if !part_cols.iter().any(|c| c.name == "message_id" && c.pk == 1)
        || !part_cols.iter().any(|c| c.name == "ordinal" && c.pk == 2)
    {
        return Err(StorageError::Unsupported);
    }
    Ok(true)
}

pub(super) fn headers_sql(split: bool, where_clause: &str) -> String {
    if !split {
        format!(
            "SELECT id,type,seq,time_updated,octet_length(data) AS bytes \
             FROM session_message WHERE {where_clause} AND seq>? AND seq<=? ORDER BY seq LIMIT 512"
        )
    } else {
        format!(
            "SELECT raw.id,raw.type,raw.seq,raw.time_updated,octet_length(raw.data) AS bytes,\
             (SELECT CASE WHEN count(*)>0 THEN \
               CASE WHEN count(*)>{MAX_PARTS} OR raw.type<>'assistant' THEN '!' \
               ELSE json_array(coalesce(sum(b),0)+count(*),max(raw.time_updated,coalesce(max(u),raw.time_updated))) END \
             END FROM (SELECT octet_length(data) AS b,time_updated AS u \
               FROM session_part p WHERE p.message_id=raw.id ORDER BY ordinal LIMIT {})) AS split \
             FROM session_message raw WHERE {where_clause} AND seq>? AND seq<=? ORDER BY seq LIMIT 512",
            MAX_PARTS + 1
        )
    }
}

pub(super) enum HeaderRead {
    Ok,
    BlockedUnsupported,
    Cancelled,
    Error(&'static str),
}

pub(super) fn read_headers_chunk(
    stmt: &mut rusqlite::Statement<'_>,
    session_id: &str,
    after: i64,
    end: i64,
    split: bool,
    out: &mut Vec<HeaderRow>,
    cancelled: &dyn Fn() -> bool,
) -> HeaderRead {
    out.clear();
    let mut rows = match stmt.query(rusqlite::params![session_id, after, end]) {
        Ok(r) => r,
        Err(_) => return if cancelled() { HeaderRead::Cancelled } else { HeaderRead::Error("headers_query") },
    };

    loop {
        if cancelled() {
            return HeaderRead::Cancelled;
        }
        let row = match rows.next() {
            Ok(Some(r)) => r,
            Ok(None) => return HeaderRead::Ok,
            Err(_) => return if cancelled() { HeaderRead::Cancelled } else { HeaderRead::Error("headers_step") },
        };
        let text_col = |idx: usize| match row.get_ref(idx).ok()? {
            ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok(),
            _ => None,
        };
        let (Some(id), Some(kind), Ok(seq), Ok(tu_ref), Ok(bytes_opt)) =
            (text_col(0), text_col(1), row.get::<_, i64>(2), row.get_ref(3), row.get::<_, Option<i64>>(4))
        else {
            return HeaderRead::Error("headers_column");
        };
        let id_u16 = if id.is_ascii() { id.len() } else { id.encode_utf16().count() };
        if !(1..=256).contains(&id_u16) {
            return HeaderRead::Error("headers_id_bounds");
        }
        if !(0..=MAX_SAFE_INTEGER).contains(&seq) {
            return HeaderRead::Error("headers_seq_bounds");
        }
        let Some(mut time_updated) = SqlScalar::from_value_ref(tu_ref) else {
            return HeaderRead::Error("non_integer_time_updated");
        };
        let Some(mut row_bytes) = bytes_opt else {
            return HeaderRead::BlockedUnsupported;
        };
        if split {
            let Ok(split_ref) = row.get_ref(5) else {
                return HeaderRead::Error("headers_split_col");
            };
            if let ValueRef::Text(raw_bytes) = split_ref {
                if raw_bytes == b"!" {
                    return HeaderRead::BlockedUnsupported;
                }
                let Ok((extra_bytes, merged_updated)) = serde_json::from_slice::<(i64, SplitUpdated)>(raw_bytes) else {
                    return HeaderRead::Error("headers_split_json");
                };
                row_bytes = match row_bytes.checked_add(extra_bytes) {
                    Some(v) => v,
                    None => return HeaderRead::BlockedUnsupported,
                };
                time_updated = match merged_updated {
                    SplitUpdated::Valid(scalar) => scalar,
                    SplitUpdated::Invalid => return HeaderRead::Error("non_integer_time_updated"),
                };
            }
        }
        let Some(kind) = message_type(kind) else {
            return HeaderRead::Error("unknown_message_type");
        };
        out.push(HeaderRow { id: Box::from(id), kind, seq, time_updated, bytes: row_bytes });
    }
}

/// Byte-identical to `checkpointDigest` in `outline-index.ts`.
pub(super) fn checkpoint_digest(
    rows: &[HeaderRow],
    mode_tag: &str,
    scratch: &mut Vec<u8>,
) -> Result<String, &'static str> {
    scratch.clear();
    scratch.extend_from_slice(b"displayPartsV4:");
    scratch.extend_from_slice(mode_tag.as_bytes());
    scratch.push(b':');
    serde_json::to_writer(&mut *scratch, rows).map_err(|_| "digest_serialize")?;
    let digest = Sha256::digest(&*scratch);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in &digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    Ok(out)
}

enum SplitUpdated {
    Valid(SqlScalar),
    Invalid,
}

impl<'de> serde::Deserialize<'de> for SplitUpdated {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = SplitUpdated;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("split time_updated value")
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(SplitUpdated::Valid(SqlScalar::Null))
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(SplitUpdated::Valid(SqlScalar::Null))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(SplitUpdated::Invalid)
            }
            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(SplitUpdated::Valid(SqlScalar::Int(v)))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(i64::try_from(v).map_or(SplitUpdated::Invalid, |i| SplitUpdated::Valid(SqlScalar::Int(i))))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(SplitUpdated::Invalid)
            }
            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(SplitUpdated::Valid(SqlScalar::Text(v.to_owned())))
            }
            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(SplitUpdated::Valid(SqlScalar::Text(v)))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(SplitUpdated::Invalid)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
                Ok(SplitUpdated::Invalid)
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::{SplitUpdated, SqlScalar};

    fn decode(raw: &[u8]) -> Result<(i64, SplitUpdated), serde_json::Error> {
        serde_json::from_slice(raw)
    }

    #[test]
    fn split_updated_matches_scalar_rules_without_dom() {
        assert!(matches!(decode(br#"[1,null]"#), Ok((1, SplitUpdated::Valid(SqlScalar::Null)))));
        assert!(matches!(decode(br#"[2,-5]"#), Ok((2, SplitUpdated::Valid(SqlScalar::Int(-5))))));
        assert!(matches!(decode(br#"[3,123]"#), Ok((3, SplitUpdated::Valid(SqlScalar::Int(123))))));
        assert!(matches!(
            decode(format!("[4,{}]", i64::MAX).as_bytes()),
            Ok((4, SplitUpdated::Valid(SqlScalar::Int(i64::MAX))))
        ));
        assert!(matches!(decode(format!("[5,{}]", i64::MAX as u64 + 1).as_bytes()), Ok((5, SplitUpdated::Invalid))));
        assert!(matches!(decode(br#"[6,1.0]"#), Ok((6, SplitUpdated::Invalid))));
        assert!(matches!(decode(br#"[7,1.5]"#), Ok((7, SplitUpdated::Invalid))));
        assert!(matches!(decode(br#"[8,"str"]"#), Ok((8, SplitUpdated::Valid(SqlScalar::Text(ref s)))) if s == "str"));
        assert!(matches!(decode(br#"[9,true]"#), Ok((9, SplitUpdated::Invalid))));
        assert!(matches!(decode(br#"[10,[1]]"#), Ok((10, SplitUpdated::Invalid))));
        assert!(matches!(decode(br#"[11,{"a":1}]"#), Ok((11, SplitUpdated::Invalid))));
        assert!(decode(br#"[12"#).is_err());
        assert!(decode(br#"[12]"#).is_err());
    }
}
