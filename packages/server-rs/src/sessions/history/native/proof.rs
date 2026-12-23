//! Proof that the resolved file is the database its daemon writes: the daemon stores a fresh random
//! value (`POST /api/experimental/space/write`), which another database or a copy made before the
//! write cannot hold. One key is overwritten, so a database keeps one row and no deletion marker.
use super::{
    BlockingError,
    binding::{EndpointKey, FileIdentity},
    binding_cache, in_snapshot,
};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const SPACE: &str = "codenomad.database-proof";
const KEY: &str = "database";
pub(super) const TIMEOUT: Duration = Duration::from_secs(3);

/// Binds `path` to this daemon, once per daemon generation and file. `Err` names why the read goes
/// to the plugin.
pub(super) async fn ensure(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    endpoint_key: &EndpointKey,
    path: &Path,
    file_id: &FileIdentity,
    deadline: Instant,
) -> Result<(), &'static str> {
    // The key holds one value: a second write would replace the one the first is still looking for.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let bound = || binding_cache().lock().unwrap_or_else(|e| e.into_inner()).contains(endpoint_key, path, file_id);
    if bound() {
        return Ok(());
    }
    let proof = async {
        let _one = ONE.lock().await;
        if bound() {
            return Ok(());
        }
        let value = uuid::Uuid::new_v4().to_string();
        let revision = write(app, endpoint, &value).await?;
        let (native, daemon) = (app.native.clone(), Arc::clone(endpoint));
        let (file, id) = (path.to_path_buf(), file_id.clone());
        tokio::task::spawn_blocking(move || {
            in_snapshot(&native, &daemon, &file, &id, &CancellationToken::new(), &Arc::default(), |conn| {
                if holds(conn, &value, revision) { Ok(()) } else { Err(BlockingError::Fallback("database_not_proven")) }
            })
        })
        .await
        .map_err(|_| "proof_join")?
        .map_err(|error| match error {
            BlockingError::Fallback(cause) => cause,
            BlockingError::Cancelled => "proof_cancelled",
        })?;
        binding_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
            endpoint_key.clone(),
            path.to_path_buf(),
            file_id.clone(),
        );
        Ok::<_, &'static str>(())
    };
    tokio::time::timeout_at(deadline.min(Instant::now() + TIMEOUT), proof).await.map_err(|_| "proof_timeout")?
}

/// Has the daemon store `value` in its database, and returns the revision it gave it.
async fn write(app: &crate::App, endpoint: &crate::opencode::Endpoint, value: &str) -> Result<i64, &'static str> {
    const FAILED: &str = "proof_write_failed";
    let mut url = endpoint.url.clone();
    url.path_segments_mut().map_err(|()| FAILED)?.clear().extend(["api", "experimental", "space", "write"]);
    let response = app
        .native
        .client_for(endpoint)
        .post(url)
        .basic_auth("opencode", Some(&endpoint.password))
        .json(&json!({ "changes": [{ "space": SPACE, "key": KEY, "value": value }] }))
        .send()
        .await
        .map_err(|_| FAILED)?;
    if matches!(response.status().as_u16(), 404 | 405) {
        return Err("proof_route_missing");
    }
    if !response.status().is_success() {
        return Err(FAILED);
    }
    let reply: Value = response.json().await.map_err(|_| FAILED)?;
    reply["spaces"][0]["revision"].as_i64().ok_or(FAILED)
}

fn holds(conn: &rusqlite::Connection, value: &str, revision: i64) -> bool {
    conn.query_row(
        r#"SELECT "value", "revision" FROM "space" WHERE "space" = ?1 AND "key" = ?2"#,
        [SPACE, KEY],
        |row| Ok(row.get::<_, Option<String>>(0)?.as_deref() == Some(value) && row.get::<_, i64>(1)? == revision),
    )
    .unwrap_or(false)
}
