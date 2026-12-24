//! Native answers to the plugin's `history` (literal search) and `historyRanked` RPCs, with the
//! same output. `None` sends the request to the plugin.
mod content;
mod literal;
mod ownership;
mod ranked;
mod ranking;

pub(super) use content::Stored;

use super::{
    js::without_lone_surrogates,
    project::ReadError,
    storage::{BEFORE_SESSION_REVERT, storage_directory},
    window_rows::{bytes_expr, parts_sql},
};
use rusqlite::{Connection, Statement, types::Value as Sql};
use serde_json::Value;
use std::sync::Arc;
use tokio::time::Instant;

/// The rows of a location, as `historyScopeSQL` selects them.
struct Scope {
    /// The location's directory as OpenCode names it.
    directory: String,
    project: String,
    session: Option<String>,
}

impl Scope {
    /// Condition on `session_v2 s`, without the sessions' undone messages.
    fn filter(&self) -> (String, Vec<Sql>) {
        let directory = storage_directory(&self.directory);
        let (condition, params) = match &self.session {
            Some(session) => (
                "s.directory = ? AND s.workspace_id IS NULL AND s.id = ? AND s.project_id = ?",
                vec![directory.into(), session.clone().into(), self.project.clone().into()],
            ),
            None => {
                let prefix = if directory.ends_with('/') { directory.clone() } else { format!("{directory}/") };
                (
                    "(s.directory = ? OR substr(s.directory,1,length(?)) = ?) AND s.workspace_id IS NULL \
                     AND s.project_id IN (?, 'global')",
                    vec![directory.into(), prefix.clone().into(), prefix.into(), self.project.clone().into()],
                )
            }
        };
        (format!("{condition}{BEFORE_SESSION_REVERT}"), params)
    }
}

/// Stored size of `session_message raw`, split parts included.
fn row_bytes(split: bool) -> String {
    if split { bytes_expr(true) } else { "length(CAST(raw.data AS BLOB))".into() }
}

fn parts_statement(conn: &Connection, split: bool) -> Result<Option<Statement<'_>>, ReadError> {
    if !split {
        return Ok(None);
    }
    conn.prepare(&parts_sql()).map(Some).map_err(|_| ReadError::Fallback("search_parts_prepare"))
}

/// Answers the RPC `method` for the location `directory`, once this daemon's database is proven.
/// `project` is only awaited then. With `alone`, no plugin can answer instead: `proven_by` waits longer.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn answer(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    method: &str,
    input: &Value,
    directory: &str,
    project: impl Future<Output = Option<String>>,
    deadline: Instant,
    alone: bool,
) -> Option<Value> {
    let label = match method {
        "history" if input["purpose"] == "search" => "search",
        "historyRanked" => "rankedSearch",
        _ => return None,
    };
    let database = super::proven_by(app, endpoint, label, deadline, !alone).await?;
    let text = |key: &str| input[key].as_str().map(str::to_owned);
    let query = text("query")?;
    let technical = input["includeTechnical"].as_bool()?;
    let token = text("cursor");
    let Some(project) = project.await else {
        super::log_fallback_once(app.native.generation(), label, "search_project_unknown");
        return None;
    };
    let mut scope = Scope { directory: directory.to_owned(), project, session: None };
    if method == "history" {
        scope.session = text("sessionID");
        super::read_proven(app, endpoint, database, label, move |conn, split, cancelled| {
            literal::read(conn, split, &scope, &query, technical, token.as_deref(), cancelled)
        })
        .await
    } else {
        let request = ranked::Request {
            query,
            technical,
            since: text("since"),
            until: text("until"),
            limit: usize::try_from(input["limit"].as_u64()?).ok()?,
            token,
        };
        super::read_proven(app, endpoint, database, label, move |conn, split, cancelled| {
            ranked::read(conn, split, &scope, &request, cancelled)
        })
        .await
    }
}
