//! `hasUnknownTrigger` (`derived-triggers.ts`): a write may only fire the triggers of OpenCode's
//! search index and of the Missions journal head, as audited. Anything else under their names, a
//! missing index trigger or a cascade beyond them refuses.
use rusqlite::{Connection, OptionalExtension};
use std::{collections::HashSet, sync::OnceLock};

const HEAD_TABLE: &str = "codenomad_mission_head_v1";
const SOURCE_VIEW: &str = "session_search_source";
/// The two layouts OpenCode builds its index in.
const AUDITED: [&str; 2] = [include_str!("audited_compact.sql"), include_str!("audited_text.sql")];

/// What one audited layout looks like once this SQLite has built it: FTS5's shadow tables depend
/// on its version.
pub(super) struct Reference {
    index: String,
    view: String,
    search: HashSet<String>,
    head: HashSet<String>,
    /// Derived tables and indexes, without and with the journal head.
    schema: [Vec<String>; 2],
}

/// Built once, and before a write takes the lock.
pub(super) fn references() -> rusqlite::Result<&'static [Reference]> {
    static BUILT: OnceLock<Vec<Reference>> = OnceLock::new();
    if let Some(built) = BUILT.get() {
        return Ok(built);
    }
    let mut built = Vec::new();
    for sql in AUDITED {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(sql)?;
        let triggers = |on_kv: bool| -> rusqlite::Result<HashSet<String>> {
            let mut stmt = conn.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger' AND (tbl_name='kv')=?")?;
            let rows = stmt.query_map([on_kv], |row| row.get::<_, String>(0))?;
            rows.map(|sql| sql.map(|sql| canonical(&sql).unwrap_or_default())).collect()
        };
        let schema = derived_schema(&conn)?;
        let without_head = schema.iter().filter(|line| !line.contains(HEAD_TABLE)).cloned().collect();
        built.push(Reference {
            index: object_sql(&conn, "session_search")?.unwrap_or_default(),
            view: object_sql(&conn, SOURCE_VIEW)?.unwrap_or_default(),
            search: triggers(false)?,
            head: triggers(true)?,
            schema: [without_head, schema],
        });
    }
    Ok(BUILT.get_or_init(|| built))
}

fn object_sql(conn: &Connection, name: &str) -> rusqlite::Result<Option<String>> {
    let sql = conn
        .query_row("SELECT sql FROM sqlite_schema WHERE type IN ('table','view') AND name=?", [name], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()?;
    Ok(sql.flatten().and_then(|sql| canonical(&sql)))
}

/// The tables and indexes, implicit ones included, behind the derived names (in any case).
fn derived_schema(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT type, name, tbl_name, sql FROM sqlite_schema WHERE type IN ('table','index') AND {}",
        derived("tbl_name")
    ))?;
    let rows = stmt.query_map([], |row| {
        let sql = row.get::<_, Option<String>>(3)?.map(|sql| canonical(&sql).unwrap_or_else(|| "-".into()));
        Ok(format!(
            "{} {} {} {}",
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            sql.unwrap_or_default()
        ))
    })?;
    let mut lines = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    lines.sort();
    Ok(lines)
}

/// Names compare case-insensitively, as SQLite resolves them.
fn derived(column: &str) -> String {
    format!("(lower({column}) GLOB 'session_search*' OR lower({column}) = '{HEAD_TABLE}')")
}

/// Collapses SQLite's own token separators outside quoted literals and identifiers; `None` for
/// SQL with a comment, which could hide a line break.
fn canonical(sql: &str) -> Option<String> {
    let mut out = String::with_capacity(sql.len());
    let mut quote = None;
    let mut chars = sql.chars().peekable();
    while let Some(char) = chars.next() {
        if let Some(close) = quote {
            out.push(char);
            if char != close {
                continue;
            }
            // A doubled quote is an escaped one and keeps the literal open.
            match chars.next_if(|next| close != ']' && *next == close) {
                Some(next) => out.push(next),
                None => quote = None,
            }
        } else if matches!(char, ' ' | '\t' | '\n' | '\x0c' | '\r') {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else if (char == '-' && chars.peek() == Some(&'-')) || (char == '/' && chars.peek() == Some(&'*')) {
            return None;
        } else {
            out.push(char);
            quote = match char {
                '\'' | '"' | '`' => Some(char),
                '[' => Some(']'),
                _ => None,
            };
        }
    }
    // Only the separators collapsed above: a Unicode space at either end is part of a name.
    let out = out.strip_prefix(' ').unwrap_or(&out);
    Some(out.strip_suffix(' ').unwrap_or(out).to_owned())
}

/// Whether the triggers and derived objects of `conn` are the audited ones. A database without
/// any passes.
pub(super) fn audited(conn: &Connection) -> rusqlite::Result<bool> {
    let references = references()?;
    let index = conn
        .query_row("SELECT sql FROM sqlite_schema WHERE type='table' AND name='session_search'", [], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()?;
    let layout = match index {
        None => None,
        Some(sql) => {
            let sql = sql.and_then(|sql| canonical(&sql));
            match references.iter().find(|reference| sql.as_ref() == Some(&reference.index)) {
                Some(reference) => Some(reference),
                None => return Ok(false),
            }
        }
    };
    // The index's triggers read the source view; it exists exactly when the index does.
    let view = conn
        .query_row(
            "SELECT name, sql FROM sqlite_schema WHERE type='view' AND name COLLATE NOCASE = ?",
            [SOURCE_VIEW],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let view_matches = match (&view, layout) {
        (None, None) => true,
        (Some((name, sql)), Some(reference)) => {
            name == SOURCE_VIEW && sql.as_deref().and_then(canonical).as_ref() == Some(&reference.view)
        }
        _ => false,
    };
    // The head's name belongs to its table: any other object under it, in any case, is refused.
    let head_object = conn
        .query_row("SELECT type, name FROM sqlite_schema WHERE lower(name)=? AND type<>'index'", [HEAD_TABLE], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .optional()?;
    if !view_matches || head_object.as_ref().is_some_and(|(kind, name)| kind != "table" || name != HEAD_TABLE) {
        return Ok(false);
    }
    let head = head_object.is_some();
    // Both layouts share the head and, without an index, expect no search object.
    let reference = layout.unwrap_or(&references[0]);
    let expected: Vec<&String> = reference.schema[usize::from(head)]
        .iter()
        .filter(|line| layout.is_some() || line.contains(HEAD_TABLE))
        .collect();
    if derived_schema(conn)?.iter().collect::<Vec<_>>() != expected {
        return Ok(false);
    }
    let mut stmt = conn.prepare("SELECT sql FROM sqlite_schema WHERE type='trigger'")?;
    let triggers = stmt
        .query_map([], |row| row.get::<_, Option<String>>(0))?
        .map(|sql| sql.map(|sql| sql.and_then(|sql| canonical(&sql))))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut found = HashSet::new();
    for trigger in &triggers {
        let Some(sql) = trigger else { return Ok(false) };
        // Head triggers write the head table, which must then exist.
        if layout.is_some_and(|reference| reference.search.contains(sql)) {
            found.insert(sql);
        } else if !(head && reference.head.contains(sql)) {
            return Ok(false);
        }
    }
    // Without one of them, removed text would stay searchable or kept text would drop out.
    if layout.is_some_and(|reference| found.len() != reference.search.len()) {
        return Ok(false);
    }
    // A row a write or the audited triggers delete (split parts, FTS5 shadow rows included) must
    // not cascade elsewhere; OpenCode declares no foreign key to them. Keys toward the message and
    // blob tables are checked for a trim only ([`trim_cascades`]), as the plugin does: a prune
    // follows OpenCode's own cascades. Do not refuse them for a prune.
    let cascades = conn
        .query_row(
            &format!(
                "SELECT 1 FROM sqlite_schema AS s, pragma_foreign_key_list(s.name) AS f \
                 WHERE s.type='table' AND ({} OR lower(f.\"table\") = 'session_part') LIMIT 1",
                derived("f.\"table\"")
            ),
            [],
            |_| Ok(()),
        )
        .optional()?;
    Ok(cascades.is_none())
}

/// `checkCascades` (`trim.ts`): only these keys may follow a message, media or asset deletion, and
/// split parts must go with their message.
pub(super) fn trim_cascades(conn: &Connection, split: bool) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(
        "SELECT s.name, f.\"table\", f.\"from\", f.\"to\", f.on_delete \
         FROM sqlite_schema AS s, pragma_foreign_key_list(s.name) AS f WHERE s.type='table' AND lower(f.\"table\") \
         IN ('session_message','blob_ref','blob','blob_ref_v2','blob_v2','session_asset')",
    )?;
    let mut rows = stmt.query([])?;
    let mut parts = false;
    while let Some(row) = rows.next()? {
        let key: [Option<String>; 5] = [row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?];
        match key.each_ref().map(|field| field.as_deref().unwrap_or("")) {
            ["session_part", "session_message", "message_id", "id", "CASCADE"] => parts = true,
            ["blob_ref", "blob", "hash", "hash", _]
            | ["blob_ref_v2", "blob_v2", "blob_id", "id", _]
            | ["session_asset", "blob_v2", "blob_id", "id", "SET NULL"] => {}
            _ => return Ok(false),
        }
    }
    let enforced: bool = conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
    Ok(!split || (parts && enforced))
}
