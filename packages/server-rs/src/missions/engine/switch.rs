//! Moves the Missions of the plugin to the record of this server, once. Nothing runs twice: the plugin pauses its
//! Missions before it leaves, so its copies stay still even if an older CodeNomad installs it again.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io::{ErrorKind, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::http::Method;
use codenomad_missions::Store;
use reqwest::Response;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{now, old};
use crate::{
    App, Error, Shared,
    automation::older_runs,
    fs_util::{node_path::Style, private_io::write_private},
    host::log_file,
    mission_files::{self, FILE},
    missions::v3_rpc,
    older_install,
    opencode_wire::{Endpoint, read_json},
    plugin_controls::matches_selector,
    sessions::history,
};

const PLUGIN: &str = "codenomad.missions";
/// What its calendars run in OpenCode (`MISSION_TICK_CODE`).
const TICK_CODE: &str = "return { state: { last: await tools.codenomad.mission_tick(args) } }";
/// Next to OpenCode's database: names the data folder of the CodeNomad that took them, and is held while it does.
/// Another CodeNomad can use the same OpenCode with its own data folder.
pub(super) const OWNER: &str = "codenomad-missions";
/// Whether each Mission goes on after the move. Written before the plugin pauses them, for a server that stops halfway:
/// once the plugin has left, nothing else tells which ones it did not run.
const LIVE: &str = "missions-live.json";
const PAUSE: Duration = Duration::from_secs(45);
const READ: Duration = Duration::from_secs(15);
const LEAVES: Duration = Duration::from_secs(30);
/// For a plugin that OpenCode is still loading.
const LOADS: Duration = Duration::from_secs(10);
const MAX_BYTES: usize = 4 * 1024 * 1024;
/// An older CodeNomad still works through the plugin: nothing moves, and the plugin stays, until it is closed.
const OLDER: &str = "an older CodeNomad is still running, close it";

pub(super) async fn run(app: &Shared, endpoint: &Arc<Endpoint>) -> Result<(), String> {
    // A change asked by the application waits, then reaches the record.
    let _slot = v3_rpc::acquire_slot(&app.mission_control_slot).await.map_err(|_| "Missions are closing")?;
    if older_runs(app).await {
        return Err(OLDER.into());
    }
    let database = database(app, endpoint).await?;
    let mut options = std::fs::File::options();
    let owner = options.read(true).write(true).create(true).truncate(false).open(database.with_extension(OWNER));
    let mut owner = owner.map_err(|err| err.to_string())?;
    owner.try_lock().map_err(|_| "another CodeNomad server is moving them")?;
    if app.data.join(FILE).exists() {
        return Ok(());
    }
    let (own, mut taken) = (app.data.to_string_lossy().into_owned(), String::new());
    owner.read_to_string(&mut taken).map_err(|err| err.to_string())?;
    let other = !taken.is_empty() && !owns(&taken, &app.data);
    if other && Path::new(&taken).join(FILE).exists() {
        // Two engines, or the plugin, would work on the same conversations: this server starts switched off, without any.
        older_install::leave(app, endpoint, true).await?;
        mission_files::switch_off(app, &format!("The Missions of this OpenCode run in {taken}"))
            .map_err(|err| err.to_string())?;
        let data = app.data.clone();
        blocking(move || save(&data, &[], &BTreeSet::new())).await?;
        log_file::info("missions", &format!("The Missions of this OpenCode run in {taken}"));
        return Ok(());
    }
    if other && Path::new(&taken).join(LIVE).exists() {
        return Err(format!("the CodeNomad server of {taken} has not finished moving them"));
    }
    let mark = owner.set_len(0).and_then(|()| owner.rewind()).and_then(|()| owner.write_all(own.as_bytes()));
    mark.map_err(|err| err.to_string())?;
    let (mut documents, _) = read(&database).await?;
    let file = app.data.join(LIVE);
    let known: BTreeMap<String, bool> = match tokio::fs::read(&file).await {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|err| format!("{LIVE} cannot be read: {err}"))?,
        Err(err) if err.kind() == ErrorKind::NotFound => BTreeMap::new(),
        Err(err) => return Err(format!("{LIVE} cannot be read: {err}")),
    };
    let ids = |goes: bool| known.iter().filter(move |known| *known.1 == goes).map(|known| known.0.clone());
    let (mut live, mut unseen): (BTreeSet<String>, BTreeSet<String>) = (ids(true).collect(), ids(false).collect());
    let ids_moving = |documents: &[Value]| -> Vec<String> {
        documents.iter().filter(|doc| moves(doc)).map(|doc| text(doc, "id").to_owned()).collect()
    };
    live.extend(ids_moving(&documents));
    live.retain(|id| !unseen.contains(id));

    // Whatever can fail comes before the first pause: until then, the plugin goes on as if nothing happened.
    let global = switched_off(app, endpoint, &app.data.to_string_lossy()).await?.elsewhere;
    let mut rules = BTreeMap::new();
    survey(app, endpoint, homes(&documents, &live), &mut rules).await?;
    // Those of CodeNomad 1.x that the plugin does not run: there is nothing to pause.
    let mut old = old::read(app, endpoint, &database, &documents).await?;
    let mut old_homes = homes(&old.documents, &old.live);
    for home in old_homes.clone() {
        // A folder that nobody opened for long must not hold the others.
        if let Err(why) = survey(app, endpoint, [home.clone()].into(), &mut rules).await {
            log_file::warn("missions", &format!("The Missions of CodeNomad 1.x of {home} arrive paused: {why}"));
            let here = old.documents.iter().filter(|doc| text(doc, "projectCanonical") == home);
            for doc in here {
                old.live.remove(text(doc, "id"));
            }
            old_homes.remove(&home);
        }
    }
    let (data, trial, going) = (app.data.clone(), [&documents[..], &old.documents].concat(), live.clone());
    blocking(move || convert(&data, &trial, &going)).await?;

    // Pausing a Mission pauses its parts, except those with their own calendar.
    let (mut refused, mut silent) = (HashMap::new(), HashMap::new());
    for round in 0..3 {
        // The plugin can have converted others since, or an agent launched one.
        live.extend(ids_moving(&documents).into_iter().filter(|id| !unseen.contains(id)));
        remember(&file, &live, &unseen).await?;
        let mut moving: Vec<&Value> = documents.iter().filter(|doc| moves(doc)).collect();
        // Nothing runs in a project that is gone.
        moving.retain(|doc| Path::new(text(doc, "projectCanonical")).is_dir() && !unseen.contains(text(doc, "id")));
        if moving.is_empty() {
            break;
        }
        if round > 0 {
            tokio::time::sleep(LOADS).await;
        }
        moving.sort_by_key(|doc| doc["parentID"].is_string());
        for doc in moving {
            let id = text(doc, "id").to_owned();
            let answer = pause(app, endpoint, doc).await;
            // Only its last answer counts.
            refused.remove(&id);
            silent.remove(&id);
            match answer {
                Paused::Yes => {}
                Paused::Unseen => drop(unseen.insert(id)),
                Paused::Refused(why) => drop(refused.insert(id, why)),
                Paused::NoAnswer(why) => drop(silent.insert(id, why)),
            }
        }
        (documents, _) = read(&database).await?;
    }
    // The plugin did not run them, so they do not start here either.
    live.retain(|id| !unseen.contains(id));
    remember(&file, &live, &unseen).await?;

    // The plugin can still be at work in the projects of these Missions, paused by an earlier try or not, and in those
    // of the windows.
    let mut homes = homes(&documents, &live);
    survey(app, endpoint, homes.clone(), &mut rules).await?;
    homes.extend(old_homes);
    // Where the user switched the plugin off, nothing runs, before or after.
    let on = !global || rules.values().any(|off| !off.here);
    let switched = if on { mission_files::switch_on(app) } else { mission_files::switch_off(app, "") };
    switched.map_err(|err| err.to_string())?;
    // Off everywhere, so is this engine: only a project with its own rule keeps its Missions paused after that.
    let off = rules.into_iter().filter(|(_, off)| if on { off.here } else { off.project }).map(|(home, _)| home);
    let off: HashSet<String> = off.collect();
    let seen = |doc: &&Value| !unseen.contains(text(doc, "id"));
    let stays = |doc: &&Value| moves(doc) && seen(doc) && homes.contains(text(doc, "projectCanonical"));
    for doc in documents.iter().filter(stays) {
        let (id, home) = (text(doc, "id"), text(doc, "projectCanonical"));
        // Without the plugin, nothing drives it: it goes on here as it is. One it refuses to pause must not stay with it
        // forever: a document of the project it cannot read, or a folder that moved, makes it refuse them all.
        if !refused.contains_key(id) && loaded(app, endpoint, home).await != Some(false) {
            let why = silent.get(id).map(String::as_str).unwrap_or("it is still working");
            return Err(format!("the plugin did not pause Mission {id} ({why})"));
        }
    }
    {
        let inner = app.inner.lock().unwrap();
        homes.extend(inner.workspaces.iter().filter_map(|open| open.location["directory"].as_str().map(str::to_owned)));
    }

    // Started since: the move takes a while.
    if older_runs(app).await {
        return Err(OLDER.into());
    }
    older_install::leave(app, endpoint, true).await?;
    for home in &homes {
        left(app, endpoint, home).await?;
    }
    for doc in documents.iter().filter(|doc| moves(doc) && seen(doc)) {
        let id = text(doc, "id");
        let why = refused.get(id).map(String::as_str).unwrap_or("it had left");
        log_file::warn("missions", &format!("Mission {id} moves without the pause of the plugin: {why}"));
        // As the pause does. The opening of its pass follows, whatever happens to this.
        for session in at_work(doc) {
            let _ = super::stop::interrupt(app, endpoint, session, &[]).await;
        }
    }
    drop_rules(app, endpoint).await?;
    let (mut documents, left) = read(&database).await?;
    // An agent may have launched one meanwhile.
    live.extend(ids_moving(&documents));
    let converted: HashSet<String> = documents.iter().map(|doc| text(doc, "id").to_owned()).collect();
    for doc in old.documents {
        let id = text(&doc, "id").to_owned();
        // The plugin converted it meanwhile, in a project with a window.
        if converted.contains(&id) {
            continue;
        }
        if old.live.contains(&id) && !off.contains(text(&doc, "projectCanonical")) {
            for session in at_work(&doc) {
                let _ = super::stop::interrupt(app, endpoint, session, &[]).await;
            }
            live.insert(id);
        }
        documents.push(doc);
    }
    live.retain(|id| !unseen.contains(id));
    for doc in documents.iter().filter(|doc| off.contains(text(doc, "projectCanonical"))) {
        live.remove(text(doc, "id"));
    }
    let data = app.data.clone();
    let count = blocking(move || {
        // Held until the record is there, even when this server stops first.
        let _owner = owner;
        save(&data, &documents, &live)
    })
    .await?;
    for cause in left {
        log_file::warn("missions", &format!("Left with the plugin: {cause}"));
    }
    log_file::info("missions", &format!("This server now runs the {count} Missions of the plugin"));
    Ok(())
}

/// The plugin has paused Missions, or was about to, and they are not in the record yet.
pub(super) fn halfway(app: &App) -> bool {
    app.data.join(LIVE).exists()
}

async fn remember(file: &Path, live: &BTreeSet<String>, unseen: &BTreeSet<String>) -> Result<(), String> {
    let all = live.iter().map(|id| (id, true)).chain(unseen.iter().map(|id| (id, false)));
    let (file, bytes) = (file.to_owned(), json!(all.collect::<BTreeMap<_, _>>()).to_string().into_bytes());
    blocking(move || write_private(&file, &bytes).map_err(|err| err.to_string())).await
}

/// The projects of these Missions that are still there.
fn homes(documents: &[Value], live: &BTreeSet<String>) -> BTreeSet<String> {
    let homes = documents.iter().filter(|doc| live.contains(text(doc, "id")));
    let homes = homes.map(|doc| text(doc, "projectCanonical").to_owned());
    homes.filter(|home| Path::new(home).is_dir()).collect()
}

/// The record appears whole, or not at all.
fn save(data: &Path, documents: &[Value], live: &BTreeSet<String>) -> Result<usize, String> {
    let count = convert(data, documents, live)?;
    std::fs::rename(data.join(format!("{FILE}.part")), data.join(FILE)).map_err(|err| err.to_string())?;
    let _ = std::fs::remove_file(data.join(LIVE));
    let _ = std::fs::write(data.join(old::DONE), "");
    Ok(count)
}

pub(super) async fn database(app: &App, endpoint: &Arc<Endpoint>) -> Result<PathBuf, String> {
    match crate::bench::fixture_root() {
        Some(root) => Ok(root.join("fixture.db")),
        // Another file would give no Mission, and this server would record that there are none.
        None => history::proven_database(app, endpoint)
            .await
            .map_err(|cause| format!("the Missions of the plugin cannot be read ({cause})")),
    }
}

/// Whether the folder that took the Missions of this OpenCode is `data`.
pub(super) fn owns(taken: &str, data: &Path) -> bool {
    same_file::is_same_file(taken, data).unwrap_or(false)
}

/// Where OpenCode keeps this entry of the plugin.
pub(super) fn key(name: &str) -> String {
    let encoded: String = PLUGIN.bytes().map(|byte| format!("{byte:04x}")).collect();
    format!("plugin:{encoded}:{name}")
}

fn convert(data: &Path, documents: &[Value], live: &BTreeSet<String>) -> Result<usize, String> {
    let part = data.join(format!("{FILE}.part"));
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(data.join(format!("{FILE}.part{end}")));
    }
    let mut store = Store::open(&part).map_err(|err| err.to_string())?;
    store.take_over(documents, &live.iter().cloned().collect(), now()).map_err(|err| err.to_string())
}

pub(super) fn moves(doc: &Value) -> bool {
    matches!(text(doc, "status"), "running" | "idle")
}

/// The conversations of its open run: the coordinator and its tasks. Without such a run, they work for the user.
fn at_work(doc: &Value) -> Vec<&str> {
    let all = |field: &str| doc[field].as_array().into_iter().flatten();
    let open = |run: &Value| run["status"] == "running" && run["shell"] != true;
    if doc["status"] != "running" || !all("runs").any(open) {
        return vec![];
    }
    let tasks = all("nodes").filter(|node| node["kind"] == "task" && node["status"] == "running");
    let mut sessions: Vec<&str> = tasks.chain([doc]).filter_map(|item| item["sessionID"].as_str()).collect();
    sessions.dedup();
    sessions
}

pub(super) fn text<'a>(doc: &'a Value, field: &str) -> &'a str {
    doc[field].as_str().unwrap_or_default()
}

/// The plugin keeps each Mission as one document in OpenCode's key-value table, under its own prefix. Also why some
/// cannot be taken.
async fn read(database: &Path) -> Result<(Vec<Value>, Vec<String>), String> {
    let database: PathBuf = database.into();
    blocking(move || {
        let read = || -> rusqlite::Result<Vec<String>> {
            let db = history::open_readonly(&database)?;
            if !db.table_exists(None::<&str>, "kv")? {
                return Ok(Vec::new());
            }
            let mut find = db.prepare("SELECT value FROM kv WHERE key >= ?1 AND key < ?1 || x'7f'")?;
            let rows = find.query_map([key("missions-v3/")], |row| row.get(0))?;
            rows.collect()
        };
        let rows = read().map_err(|err| format!("the Missions of the plugin cannot be read: {err}"))?;
        Store::readable(&rows).map_err(|err| err.to_string())
    })
    .await
}

enum Paused {
    /// Only what the plugin saved counts: its parent may have paused it since.
    Yes,
    /// The plugin does not find a Mission saved under an earlier ID of its project.
    Unseen,
    Refused(String),
    NoAnswer(String),
}

async fn pause(app: &App, endpoint: &Arc<Endpoint>, doc: &Value) -> Paused {
    let input = json!({ "input": { "missionID": doc["id"], "action": "pause", "compact": true } });
    let path = format!("/api/rpc/{PLUGIN}/control");
    let home = text(doc, "projectCanonical");
    let why = |(_, body): Error| body["error"].as_str().unwrap_or_default().to_owned();
    match v3_rpc::native_json(app, endpoint, Method::POST, &path, home, Some(input), PAUSE, MAX_BYTES).await {
        Err(err) => Paused::NoAnswer(why(err)),
        Ok((status, answer)) if status.is_success() && answer.get("error").is_none() => Paused::Yes,
        Ok((status, answer)) => {
            let own = answer.get("error").unwrap_or(&answer)["type"] == "mission.error";
            let err = v3_rpc::map_rpc_error(status, &answer);
            match err.1["code"] == "mission-not-found" {
                true => Paused::Unseen,
                false if own => Paused::Refused(why(err)),
                false => Paused::NoAnswer(why(err)),
            }
        }
    }
}

const RULES: &str = "/api/experimental/automation";

/// The automations of OpenCode, none when it does not have them.
pub(super) async fn rules(app: &App, endpoint: &Arc<Endpoint>) -> Result<Vec<Value>, String> {
    let answer = ask_rules(app, endpoint, Method::GET, RULES).await?;
    if matches!(answer.status().as_u16(), 403 | 404) {
        return Ok(vec![]);
    }
    let mut rules = read_json(answer, MAX_BYTES).await.map_err(|_| "the automations of OpenCode cannot be read")?;
    match rules["data"].take() {
        Value::Array(rules) => Ok(rules),
        _ => Err("the automations of OpenCode cannot be read".to_owned()),
    }
}

async fn ask_rules(app: &App, endpoint: &Arc<Endpoint>, method: Method, path: &str) -> Result<Response, String> {
    let url = endpoint.url.join(path).map_err(|err| err.to_string())?;
    let request = app.native.client.request(method, url).basic_auth("opencode", Some(&endpoint.password));
    request.timeout(READ).send().await.map_err(|_| "OpenCode is not available".to_owned())
}

/// What the automation of CodeNomad 1.2 and 1.3 that looks after `/goal` Missions runs, every minute and for ever.
const WATCH_CODE: &str = "await tools.codenomad.mission_goal_reconcile({}); return null";

/// The calendars of the plugin were OpenCode automations that called it.
pub(super) async fn drop_rules(app: &App, endpoint: &Arc<Endpoint>) -> Result<(), String> {
    for rule in rules(app, endpoint).await? {
        let runs = |code: &str| rule["action"]["type"] == "code" && rule["action"]["code"] == code;
        if let Some(id) = rule["id"].as_str().filter(|_| runs(TICK_CODE) || runs(WATCH_CODE)) {
            let answer = ask_rules(app, endpoint, Method::DELETE, &format!("{RULES}/{id}")).await;
            // The Missions do not wait for the other one: it calls a tool that is gone.
            if runs(TICK_CODE) {
                let status = answer?.status();
                if !status.is_success() && status.as_u16() != 404 {
                    return Err(format!("the automation {id} of the plugin stays in OpenCode"));
                }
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

/// Reads the configuration of the projects that `rules` does not have yet.
async fn survey(
    app: &App,
    endpoint: &Arc<Endpoint>,
    homes: BTreeSet<String>,
    rules: &mut BTreeMap<String, Off>,
) -> Result<(), String> {
    for home in homes {
        if !rules.contains_key(&home) {
            let off = switched_off(app, endpoint, &home).await?;
            rules.insert(home, off);
        }
    }
    Ok(())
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

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|err| Err(err.to_string()))
}
