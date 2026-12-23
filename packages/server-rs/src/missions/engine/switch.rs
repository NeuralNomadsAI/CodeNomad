//! Moves the Missions of the plugin to the record of this server, once. Nothing runs twice: the plugin pauses its
//! Missions before it leaves, so its copies stay still even if an older CodeNomad installs it again.
use std::{
    collections::{BTreeSet, HashSet},
    io::{ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::http::Method;
use codenomad_missions::Store;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::now;
use crate::{
    App, Shared,
    bundled_plugins::lifecycle,
    fs_util::{node_path::Style, private_io::write_private},
    mission_files::{self, FILE},
    missions::v3_rpc,
    opencode_wire::{Endpoint, read_json},
    plugin_controls::matches_selector,
    sessions::history,
};

const PLUGIN: &str = "codenomad.missions";
/// What its calendars run in OpenCode (`MISSION_TICK_CODE`).
const TICK_CODE: &str = "return { state: { last: await tools.codenomad.mission_tick(args) } }";
/// Next to OpenCode's database: names the data folder of the CodeNomad that took them, and is held while it does.
/// Another CodeNomad can use the same OpenCode with its own data folder.
const OWNER: &str = "codenomad-missions";
/// The Missions to set going again. Written before the plugin pauses them, for a server that stops halfway.
const LIVE: &str = "missions-live.json";
const PAUSE: Duration = Duration::from_secs(45);
const READ: Duration = Duration::from_secs(15);
const LEAVES: Duration = Duration::from_secs(30);
/// For a plugin that OpenCode is still loading.
const LOADS: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 4 * 1024 * 1024;

pub(super) async fn run(app: &Shared, endpoint: &Arc<Endpoint>) -> Result<(), String> {
    // A change asked by the application waits, then reaches the record.
    let _slot = v3_rpc::acquire_slot(&app.mission_control_slot).await.map_err(|_| "Missions are closing")?;
    let database = match crate::bench::fixture_root() {
        Some(root) => root.join("fixture.db"),
        None => history::database(app, endpoint)
            .await
            .map_err(|cause| format!("the Missions of the plugin cannot be read ({cause})"))?,
    };
    let mut options = std::fs::File::options();
    let owner = options.read(true).write(true).create(true).truncate(false).open(database.with_extension(OWNER));
    let mut owner = owner.map_err(|err| err.to_string())?;
    owner.try_lock().map_err(|_| "another CodeNomad server is moving them")?;
    if app.data.join(FILE).exists() {
        return Ok(());
    }
    let (own, mut taken) = (app.data.to_string_lossy().into_owned(), String::new());
    owner.read_to_string(&mut taken).map_err(|err| err.to_string())?;
    let other = !taken.is_empty() && !same_file::is_same_file(&taken, &app.data).unwrap_or(false);
    if other && Path::new(&taken).join(FILE).exists() {
        // Two engines, or the plugin, would work on the same conversations: this server starts switched off, without any.
        lifecycle::retire_missions(app, endpoint).await?;
        mission_files::switch(app, false).map_err(|err| err.to_string())?;
        let data = app.data.clone();
        blocking(move || save(&data, &[], &HashSet::new())).await?;
        crate::host::log_file::info("missions", &format!("The Missions of this OpenCode run in {taken}"));
        return Ok(());
    }
    if other && Path::new(&taken).join(LIVE).exists() {
        return Err(format!("the CodeNomad server of {taken} has not finished moving them"));
    }
    let mark = owner.set_len(0).and_then(|()| owner.rewind()).and_then(|()| owner.write_all(own.as_bytes()));
    mark.map_err(|err| err.to_string())?;
    lifecycle::prepare(app, endpoint).await;
    let mut documents = read(&database).await?;
    let file = app.data.join(LIVE);
    let mut live: BTreeSet<String> = match tokio::fs::read(&file).await {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|err| format!("{LIVE} cannot be read: {err}"))?,
        Err(err) if err.kind() == ErrorKind::NotFound => BTreeSet::new(),
        Err(err) => return Err(format!("{LIVE} cannot be read: {err}")),
    };
    let moving = |documents: &[Value]| -> Vec<String> {
        documents.iter().filter(|doc| moves(doc)).map(|doc| text(doc, "id").to_owned()).collect()
    };
    live.extend(moving(&documents));
    let bytes = json!(live).to_string().into_bytes();
    blocking(move || write_private(&file, &bytes).map_err(|err| err.to_string())).await?;

    // Pausing a Mission pauses its parts, except those with their own calendar.
    for round in 0..3 {
        let mut moving: Vec<&Value> = documents.iter().filter(|doc| moves(doc)).collect();
        // Nothing runs in a project that is gone.
        moving.retain(|doc| Path::new(text(doc, "projectCanonical")).is_dir());
        if moving.is_empty() {
            break;
        }
        if round > 0 {
            tokio::time::sleep(LOADS).await;
        }
        moving.sort_by_key(|doc| doc["parentID"].is_string());
        for doc in moving {
            pause(app, endpoint, doc).await;
        }
        documents = read(&database).await?;
    }

    // The plugin can still be at work in the projects of these Missions, paused by an earlier try or not, and in those
    // of the windows.
    let mut homes: BTreeSet<String> = documents
        .iter()
        .filter(|doc| live.contains(text(doc, "id")))
        .map(|doc| text(doc, "projectCanonical").to_owned())
        .filter(|home| Path::new(home).is_dir())
        .collect();
    // Where the user switched the plugin off, nothing runs, before or after.
    let global = switched_off(app, endpoint, &app.data.to_string_lossy()).await?.elsewhere;
    let mut found = Vec::new();
    for home in &homes {
        found.push((home.clone(), switched_off(app, endpoint, home).await?));
    }
    let on = !global || found.iter().any(|(_, off)| !off.here);
    mission_files::switch(app, on).map_err(|err| err.to_string())?;
    // Off everywhere, so is this engine: only a project with its own rule keeps its Missions paused after that.
    let off = found.into_iter().filter(|(_, off)| if on { off.here } else { off.project }).map(|(home, _)| home);
    let off: HashSet<String> = off.collect();
    let stays = |doc: &&Value| moves(doc) && homes.contains(text(doc, "projectCanonical"));
    for doc in documents.iter().filter(stays) {
        // Without the plugin, nothing drives it: it goes on here as it is.
        if loaded(app, endpoint, text(doc, "projectCanonical")).await != Some(false) {
            return Err(format!("the plugin did not pause Mission {}", text(doc, "id")));
        }
    }
    {
        let inner = app.inner.lock().unwrap();
        homes.extend(inner.workspaces.iter().filter_map(|open| open.location["directory"].as_str().map(str::to_owned)));
    }

    lifecycle::retire_missions(app, endpoint).await?;
    for home in &homes {
        left(app, endpoint, home).await?;
    }
    drop_rules(app, endpoint).await?;
    documents = read(&database).await?;
    // An agent may have launched one meanwhile.
    live.extend(moving(&documents));
    for doc in documents.iter().filter(|doc| off.contains(text(doc, "projectCanonical"))) {
        live.remove(text(doc, "id"));
    }
    let data = app.data.clone();
    let count = blocking(move || {
        // Held until the record is there, even when this server stops first.
        let _owner = owner;
        save(&data, &documents, &live.into_iter().collect())
    })
    .await?;
    crate::host::log_file::info("missions", &format!("This server now runs the {count} Missions of the plugin"));
    Ok(())
}

/// The record appears whole, or not at all.
fn save(data: &Path, documents: &[Value], live: &HashSet<String>) -> Result<usize, String> {
    let part = data.join(format!("{FILE}.part"));
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(data.join(format!("{FILE}.part{end}")));
    }
    let count = {
        let mut store = Store::open(&part).map_err(|err| err.to_string())?;
        store.take_over(documents, live, now()).map_err(|err| err.to_string())?
    };
    std::fs::rename(&part, data.join(FILE)).map_err(|err| err.to_string())?;
    let _ = std::fs::remove_file(data.join(LIVE));
    Ok(count)
}

fn moves(doc: &Value) -> bool {
    matches!(text(doc, "status"), "running" | "idle")
}

fn text<'a>(doc: &'a Value, field: &str) -> &'a str {
    doc[field].as_str().unwrap_or_default()
}

/// The plugin keeps each Mission as one document in OpenCode's key-value table, under its own prefix.
async fn read(database: &Path) -> Result<Vec<Value>, String> {
    let database: PathBuf = database.into();
    blocking(move || {
        let read = || -> rusqlite::Result<Vec<String>> {
            let db = history::open_readonly(&database)?;
            if !db.table_exists(None::<&str>, "kv")? {
                return Ok(Vec::new());
            }
            let encoded: String = PLUGIN.bytes().map(|byte| format!("{byte:04x}")).collect();
            let mut find = db.prepare("SELECT value FROM kv WHERE key >= ?1 AND key < ?1 || x'7f'")?;
            let rows = find.query_map([format!("plugin:{encoded}:missions-v3/")], |row| row.get(0))?;
            rows.collect()
        };
        let rows = read().map_err(|err| format!("the Missions of the plugin cannot be read: {err}"))?;
        let documents = rows.iter().map(|row| serde_json::from_str::<Value>(row).map_err(|err| err.to_string()));
        let documents = documents.collect::<Result<Vec<_>, _>>()?;
        // Its other rows are marks and counters.
        Ok(documents.into_iter().filter(|doc| doc["version"] == 3 && doc["nodes"].is_array()).collect())
    })
    .await
}

async fn pause(app: &App, endpoint: &Arc<Endpoint>, doc: &Value) {
    let input = json!({ "input": { "missionID": doc["id"], "action": "pause", "compact": true } });
    let path = format!("/api/rpc/{PLUGIN}/control");
    let home = text(doc, "projectCanonical");
    // Its parent may have paused it since: only what the plugin saved counts.
    let _ = v3_rpc::native_json(app, endpoint, Method::POST, &path, home, Some(input), PAUSE, MAX_BYTES).await;
}

/// The calendars of the plugin were OpenCode automations that called it.
async fn drop_rules(app: &App, endpoint: &Arc<Endpoint>) -> Result<(), String> {
    let path = "/api/experimental/automation";
    let request = async |method, path: &str| {
        let url = endpoint.url.join(path).map_err(|err| err.to_string())?;
        let request = app.native.client.request(method, url).basic_auth("opencode", Some(&endpoint.password));
        request.timeout(READ).send().await.map_err(|_| "OpenCode is not available".to_owned())
    };
    let answer = request(Method::GET, path).await?;
    if matches!(answer.status().as_u16(), 403 | 404) {
        return Ok(()); // This OpenCode has no automations.
    }
    let rules = read_json(answer, MAX_BYTES).await.map_err(|_| "the automations of OpenCode cannot be read")?;
    let rules = rules["data"].as_array().ok_or("the automations of OpenCode cannot be read")?;
    for rule in rules {
        let ours = rule["action"]["type"] == "code" && rule["action"]["code"] == TICK_CODE;
        if let Some(id) = rule["id"].as_str().filter(|_| ours) {
            let answer = request(Method::DELETE, &format!("{path}/{id}")).await?;
            if !answer.status().is_success() && answer.status().as_u16() != 404 {
                return Err(format!("the automation {id} of the plugin stays in OpenCode"));
            }
        }
    }
    Ok(())
}

/// Whether the configuration switches the plugin off: as a whole, by the files of the project, by the others.
struct Off {
    here: bool,
    project: bool,
    elsewhere: bool,
}

async fn switched_off(app: &App, endpoint: &Arc<Endpoint>, home: &str) -> Result<Off, String> {
    let unread = || "the configuration of OpenCode cannot be read".to_owned();
    let read = v3_rpc::native_json(app, endpoint, Method::GET, "/api/config", home, None, READ, MAX_BYTES).await;
    let (_, config) = read.ok().filter(|(status, _)| status.is_success()).ok_or_else(unread)?;
    let entries = config.as_array().or_else(|| config["data"].as_array()).ok_or_else(unread)?;
    let style = Style::host();
    let global = entries.iter().find(|entry| entry["type"] == "directory").and_then(|entry| entry["path"].as_str());
    let global = global.ok_or_else(unread)?;
    let of_project = |entry: &&Value| {
        entry["path"].as_str().is_some_and(|path| {
            let folder = style.dirname(path);
            let root = if style.basename(&folder) == ".opencode" { style.dirname(&folder) } else { folder.clone() };
            !style.same(&folder, global) && style.contains(&root, home)
        })
    };
    let (project, elsewhere): (Vec<&Value>, Vec<&Value>) = entries.iter().partition(of_project);
    Ok(Off { here: removed(entries.iter()), project: removed(project), elsewhere: removed(elsewhere) })
}

/// The last rule about the plugin decides.
fn removed<'a>(entries: impl IntoIterator<Item = &'a Value>) -> bool {
    let mut off = false;
    let rules = entries.into_iter().filter_map(|entry| entry["info"]["plugins"].as_array()).flatten();
    for named in rules.filter_map(Value::as_str) {
        let (removes, selector) = named.strip_prefix('-').map_or((false, named), |selector| (true, selector));
        if matches_selector(selector, PLUGIN) {
            off = removes;
        }
    }
    off
}

/// None when OpenCode does not say.
async fn loaded(app: &App, endpoint: &Arc<Endpoint>, home: &str) -> Option<bool> {
    let plugins = v3_rpc::native_json(app, endpoint, Method::GET, "/api/plugin", home, None, READ, MAX_BYTES).await;
    let (_, plugins) = plugins.ok().filter(|(status, _)| status.is_success())?;
    Some(plugins["data"].as_array()?.iter().any(|plugin| plugin["id"] == PLUGIN))
}

/// Waits until OpenCode has unloaded the plugin.
async fn left(app: &App, endpoint: &Arc<Endpoint>, home: &str) -> Result<(), String> {
    let until = Instant::now() + LEAVES;
    loop {
        if loaded(app, endpoint, home).await == Some(false) {
            return Ok(());
        }
        if Instant::now() >= until {
            return Err("OpenCode still runs the Missions plugin".to_owned());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|err| Err(err.to_string()))
}
