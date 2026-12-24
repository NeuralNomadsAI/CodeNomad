//! Brings the Missions of CodeNomad 1.x that the plugin never converted: nobody opened their project since. The record
//! takes them straight from OpenCode's database, so their folder can be closed, or gone.
use std::{
    collections::{BTreeSet, HashSet},
    path::Path,
    sync::Arc,
};

use codenomad_missions::{Old, Store};
use serde_json::Value;

use super::{Engine, now, switch};
use crate::{App, host::log_file, opencode_wire::Endpoint, sessions::history};

/// Next to the record, once this was done: a Mission removed since must not come back.
pub(super) const DONE: &str = "missions-1x.done";
const DAY: i64 = 24 * 60 * 60 * 1000;

pub(super) struct Found {
    pub documents: Vec<Value>,
    /// Those that 1.x still ran before this start. After weeks with a later version, nothing starts by itself.
    pub live: BTreeSet<String>,
}

/// `known` are the documents of the plugin: it converted these ones.
pub(super) async fn read(
    app: &App,
    endpoint: &Arc<Endpoint>,
    database: &Path,
    known: &[Value],
) -> Result<Found, String> {
    let rules = switch::rules(app, endpoint).await?;
    let known: HashSet<String> = known.iter().map(|doc| switch::text(doc, "id").to_owned()).collect();
    let database = database.to_owned();
    let (documents, left, recent) = switch::blocking(move || {
        let (mut old, first) = rows(&database).map_err(|err| format!("the Missions of 1.x cannot be read: {err}"))?;
        old.rules = rules;
        let mut documents = old.convert(now());
        documents.retain(|doc| !known.contains(switch::text(doc, "id")));
        let documents: Vec<String> = documents.iter().map(Value::to_string).collect();
        let (documents, left) = Store::readable(&documents).map_err(|err| err.to_string())?;
        Ok((documents, left, first.is_none_or(|first| first > now() - DAY)))
    })
    .await?;
    for cause in left {
        log_file::warn("missions", &format!("Left in OpenCode, from CodeNomad 1.x: {cause}"));
    }
    let home = |doc: &Value| switch::text(doc, "projectCanonical").to_owned();
    let gone: BTreeSet<String> = documents.iter().map(home).filter(|home| !Path::new(home).is_dir()).collect();
    for home in &gone {
        log_file::warn(
            "missions",
            &format!("The Missions of CodeNomad 1.x of {home} wait there: this folder is not here"),
        );
    }
    let live = documents.iter().filter(|doc| recent && switch::moves(doc) && !gone.contains(&home(doc)));
    let live = live.map(|doc| switch::text(doc, "id").to_owned()).collect();
    Ok(Found { documents, live })
}

/// For a record that an earlier version made without them. They all arrive paused.
pub(super) async fn late(app: &App, endpoint: &Arc<Endpoint>, engine: &Engine) -> Result<(), String> {
    let database = switch::database(app, endpoint).await?;
    // Another CodeNomad runs the Missions of this OpenCode.
    let owner = match std::fs::read_to_string(database.with_extension(switch::OWNER)) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => return Err(err.to_string()),
        Ok(owner) => owner.is_empty() || switch::owns(&owner, &app.data),
    };
    if owner {
        let documents = read(app, endpoint, &database, &[]).await?.documents;
        let count = engine.record(move |store| store.take_over(&documents, &HashSet::new(), now())).await?;
        if count > 0 {
            log_file::info("missions", &format!("{count} Missions of CodeNomad 1.x joined the others, paused"));
        }
        // Trying this again would bring back a Mission removed since.
        let _ = switch::drop_rules(app, endpoint).await;
    }
    std::fs::write(app.data.join(DONE), "").map_err(|err| err.to_string())
}

/// What the plugin left, and when it first converted a project.
fn rows(database: &Path) -> rusqlite::Result<(Old, Option<i64>)> {
    let db = history::open_readonly(database)?;
    if !db.table_exists(None::<&str>, "kv")? {
        return Ok(Default::default());
    }
    let old = switch::key("codenomad-missions/");
    let mut find =
        db.prepare("SELECT substr(key, length(?1) + 1), value FROM kv WHERE key >= ?1 AND key < ?1 || x'7f'")?;
    let rows = find.query_map([old], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut find = db.prepare(
        "SELECT substr(key, length(?1) + 1), CASE WHEN json_valid(value) THEN value ->> 'migratedAt' END
         FROM kv WHERE key >= ?1 AND key < ?1 || x'7f' AND substr(key, length(?1) + 25, 2) = '/_'",
    )?;
    let marks = find.query_map([switch::key("missions-v3/")], |row| Ok((row.get(0)?, row.get(1).unwrap_or(None))))?;
    let marks: Vec<(String, Option<i64>)> = marks.collect::<rusqlite::Result<_>>()?;
    let first = marks.iter().filter_map(|mark| mark.1).min();
    let projects = match db.table_exists(None::<&str>, "project")? {
        true => {
            let mut find = db.prepare("SELECT id, worktree FROM project")?;
            // The plugin names a folder as the system does.
            let folder = |path: String| if cfg!(windows) { path.replace('/', "\\") } else { path };
            let projects = find.query_map([], |row| Ok((row.get(0)?, folder(row.get(1)?))))?;
            projects.collect::<rusqlite::Result<_>>()?
        }
        false => Default::default(),
    };
    let marks = marks.into_iter().map(|mark| mark.0).collect();
    Ok((Old { rows, marks, projects, ..Default::default() }, first))
}
