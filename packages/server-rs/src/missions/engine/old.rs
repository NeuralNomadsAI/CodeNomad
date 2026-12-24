//! The Missions of CodeNomad 1.x. Only the plugin converts them, when OpenCode opens their project: before it leaves,
//! this opens the projects that nobody opened since.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::Duration,
};

use axum::http::Method;
use rusqlite::OptionalExtension;
use serde_json::Value;
use tokio::time::Instant;

use super::switch::{MAX_BYTES, PLUGIN, READ, blocking, rules};
use crate::{
    App, bundled_plugins::artifact::sha256_hex, host::log_file, missions::v3_rpc, opencode_wire::Endpoint,
    sessions::history,
};

/// What their calendars run in OpenCode (`LEGACY_CALENDAR_CODE`).
const CALENDAR: &str = "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }";
/// OpenCode up to 2.4 gave this ID to every folder without a commit.
const GLOBAL: &str = "global";
const CONVERTS: Duration = Duration::from_secs(45);

/// An OpenCode that does not answer is an error, tried again later. A project it cannot open is left behind.
pub(super) async fn convert(app: &App, endpoint: &Arc<Endpoint>, database: &Path) -> Result<(), String> {
    let mut homes = homes(database).await?;
    let calendars = rules(app, endpoint).await?;
    let calendars = calendars.iter().filter(|rule| rule["action"]["code"] == CALENDAR);
    homes.extend(calendars.filter_map(|rule| rule["directory"].as_str().map(str::to_owned)));
    homes.retain(|home| Path::new(home).is_dir());

    let mut waiting = BTreeMap::new();
    for home in homes {
        let project = get(app, endpoint, "/api/location", &home).await?.map(|at| at["project"].clone());
        let named = project.as_ref().and_then(|at| Some((at["id"].as_str()?, at["canonical"].as_str()?)));
        let Some((id, canonical)) = named else {
            log_file::warn("missions", &format!("OpenCode cannot open {home}: its Missions of CodeNomad 1.x stay there"));
            continue;
        };
        let token = sha256_hex(format!("{id}\0{canonical}").as_bytes())[..24].to_owned();
        waiting.insert(home, (token, id == GLOBAL));
    }
    let until = Instant::now() + CONVERTS;
    loop {
        for (home, (token, global)) in std::mem::take(&mut waiting) {
            if !converted(database, &token, global).await? {
                waiting.insert(home, (token, global));
            }
        }
        if waiting.is_empty() || Instant::now() >= until {
            break;
        }
        for home in waiting.keys() {
            // Asking for its plugins loads them.
            get(app, endpoint, "/api/plugin", home).await?;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    for home in waiting.keys() {
        log_file::warn("missions", &format!("The plugin did not convert the Missions of CodeNomad 1.x of {home}"));
    }
    Ok(())
}

/// None when OpenCode refuses this folder.
async fn get(app: &App, endpoint: &Arc<Endpoint>, path: &str, home: &str) -> Result<Option<Value>, String> {
    match v3_rpc::native_json(app, endpoint, Method::GET, path, home, None, READ, MAX_BYTES).await {
        Ok((status, answer)) => Ok(status.is_success().then_some(answer)),
        Err((_, body)) => Err(body["error"].as_str().unwrap_or_default().to_owned()),
    }
}

/// The folders whose Missions of 1.x were never converted, as those records name them.
async fn homes(database: &Path) -> Result<BTreeSet<String>, String> {
    query(database, |db| {
        let mut find = db.prepare(
            "WITH old AS (
               SELECT CASE WHEN substr(key, length(?1) + 1, 3) = 'v2/' THEN substr(key, length(?1) + 4, 24)
                           ELSE substr(key, length(?1 || 'documents-v1/project/') + 1, 24) END AS token,
                 CASE WHEN json_valid(value) THEN json_extract(value, '$.projectCanonical') END AS home
               FROM kv WHERE key >= ?1 AND key < ?1 || x'7f')
             SELECT DISTINCT home FROM old WHERE typeof(home) = 'text'
               AND NOT EXISTS (SELECT 1 FROM kv WHERE key = ?2 || token || '/_migrated')",
        )?;
        let rows = find.query_map([key("codenomad-missions/"), key("missions-v3/")], |row| row.get(0))?;
        rows.collect()
    })
    .await
}

/// The plugin marks a project once it looked for its Missions of 1.x, then for those of its folder.
async fn converted(database: &Path, token: &str, global: bool) -> Result<bool, String> {
    let mark = if global { "_migrated" } else { "_recovered_global" };
    let mark = key(&format!("missions-v3/{token}/{mark}"));
    query(database, move |db| {
        Ok(db.query_row("SELECT 1 FROM kv WHERE key = ?1", [mark], |_| Ok(())).optional()?.is_some())
    })
    .await
}

/// Where OpenCode keeps this entry of the plugin.
pub(super) fn key(name: &str) -> String {
    let encoded: String = PLUGIN.bytes().map(|byte| format!("{byte:04x}")).collect();
    format!("plugin:{encoded}:{name}")
}

async fn query<T: Default + Send + 'static>(
    database: &Path,
    read: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, String> {
    let database = database.to_owned();
    blocking(move || {
        let read = || {
            let db = history::open_readonly(&database)?;
            if db.table_exists(None::<&str>, "kv")? { read(&db) } else { Ok(T::default()) }
        };
        read().map_err(|err| format!("the Missions of the plugin cannot be read: {err}"))
    })
    .await
}
