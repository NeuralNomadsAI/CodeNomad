//! Answers `history` (literal search) and `historyRanked`. `None` when the database gives no answer.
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
use rusqlite::{Connection, Statement, params_from_iter, types::Value as Sql};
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
    fn session_filter(&self) -> (String, Vec<Sql>) {
        let directory = storage_directory(&self.directory);
        match &self.session {
            Some(session) => (
                "s.directory = ? AND s.workspace_id IS NULL AND s.id = ? AND s.project_id = ?".into(),
                vec![directory.into(), session.clone().into(), self.project.clone().into()],
            ),
            None => {
                let prefix = if directory.ends_with('/') { directory.clone() } else { format!("{directory}/") };
                (
                    "(s.directory = ? OR substr(s.directory,1,length(?)) = ?) AND s.workspace_id IS NULL \
                     AND s.project_id IN (?, 'global')"
                        .into(),
                    vec![directory.into(), prefix.clone().into(), prefix.into(), self.project.clone().into()],
                )
            }
        }
    }

    /// Condition on `session_v2 s`, without the sessions' undone messages.
    fn filter(&self) -> (String, Vec<Sql>) {
        let (condition, params) = self.session_filter();
        (format!("{condition}{BEFORE_SESSION_REVERT}"), params)
    }

    /// Whether any session in this scope owns at least one stored message.
    pub(super) fn has_messages(&self, conn: &Connection, cancelled: &dyn Fn() -> bool) -> Result<bool, ReadError> {
        let (condition, params) = self.session_filter();
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM session_v2 s WHERE {condition} \
             AND EXISTS(SELECT 1 FROM session_message m WHERE m.session_id = s.id))"
        );
        conn.query_row(&sql, params_from_iter(params), |row| Ok(row.get::<_, i64>(0)? != 0))
            .map_err(|_| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback("search_sessions") })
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

const RANKED_BATCH_SLICE: std::time::Duration = std::time::Duration::from_millis(500);

pub(crate) struct RankedTarget {
    pub(crate) directory: String,
    pub(crate) project: String,
    pub(crate) token: Option<String>,
}

struct RankedBatchParams {
    query: String,
    technical: bool,
    since: Option<String>,
    until: Option<String>,
    limit: usize,
}

struct SliceOutcome {
    outputs: Vec<Value>,
    consumed: usize,
    stopped: bool,
}

/// Runs ranked searches sequentially within one SQLite snapshot until all targets finish,
/// a non-`ranked` status stops the request, cancellation fires, or `max_slice` elapses after
/// completing at least one target.
fn read_ranked_slice(
    conn: &Connection,
    split: bool,
    params: &RankedBatchParams,
    targets: &[RankedTarget],
    built_terms: &Option<Option<ranking::Terms>>,
    max_slice: std::time::Duration,
    cancelled: &dyn Fn() -> bool,
) -> Result<SliceOutcome, ReadError> {
    let slice_started = std::time::Instant::now();
    let mut outputs = Vec::with_capacity(targets.len());
    for (idx, target) in targets.iter().enumerate() {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        if idx > 0 && slice_started.elapsed() >= max_slice {
            return Ok(SliceOutcome { outputs, consumed: idx, stopped: false });
        }
        let scope = Scope { directory: target.directory.clone(), project: target.project.clone(), session: None };
        let request = ranked::Request {
            query: params.query.clone(),
            technical: params.technical,
            since: params.since.clone(),
            until: params.until.clone(),
            limit: params.limit,
            token: target.token.clone(),
        };
        let output = ranked::read_with_terms(conn, split, &scope, &request, built_terms, cancelled)?;
        let stop = output["status"] != "ranked";
        outputs.push(output);
        if stop {
            return Ok(SliceOutcome { outputs, consumed: idx + 1, stopped: true });
        }
    }
    Ok(SliceOutcome { outputs, consumed: targets.len(), stopped: true })
}

/// Answers a ranked search across multiple verified locations with shared compiled terms,
/// yielding the shared reader slot between bounded slices (`RANKED_BATCH_SLICE`).
/// Stops after the first non-`ranked` result (such as `restart_required`).
pub(crate) async fn answer_ranked_batch(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    input: &Value,
    targets: Vec<RankedTarget>,
    deadline: Instant,
) -> Option<Vec<Value>> {
    if targets.is_empty() {
        return Some(Vec::new());
    }
    let text = |key: &str| input[key].as_str().map(str::to_owned);
    let params = Arc::new(RankedBatchParams {
        query: text("query")?,
        technical: input["includeTechnical"].as_bool()?,
        since: text("since"),
        until: text("until"),
        limit: usize::try_from(input["limit"].as_u64()?).ok()?,
    });
    let targets = Arc::new(targets);
    let mut first_db = Some(super::proven(app, endpoint, "rankedSearch", deadline).await?);
    let built_terms = Arc::new(ranking::Terms::new(&params.query, params.technical));
    let mut all_outputs = Vec::with_capacity(targets.len());
    let mut offset = 0;
    while offset < targets.len() {
        if Instant::now() >= deadline {
            return None;
        }
        let database = match first_db.take() {
            Some(db) => db,
            None => super::proven(app, endpoint, "rankedSearch", deadline).await?,
        };
        let params_ref = Arc::clone(&params);
        let targets_ref = Arc::clone(&targets);
        let terms_ref = Arc::clone(&built_terms);
        let result = super::read_proven(app, endpoint, database, "rankedSearch", move |conn, split, cancelled| {
            let slice = read_ranked_slice(
                conn,
                split,
                &params_ref,
                &targets_ref[offset..],
                &terms_ref,
                RANKED_BATCH_SLICE,
                cancelled,
            )?;
            Ok(serde_json::json!({
                "outputs": slice.outputs,
                "consumed": slice.consumed,
                "stopped": slice.stopped,
            }))
        })
        .await?;
        let Value::Object(mut map) = result else { return None };
        let Some(Value::Array(mut items)) = map.remove("outputs") else { return None };
        let consumed = map.get("consumed").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok())?;
        let stopped = map.get("stopped").and_then(Value::as_bool)?;
        all_outputs.append(&mut items);
        offset += consumed;
        if stopped || consumed == 0 {
            break;
        }
    }
    Some(all_outputs)
}

/// Answers `method` for the location `directory`, once this daemon's database is proven.
/// `project` is only awaited then.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn answer(
    app: &crate::App,
    endpoint: &Arc<crate::opencode::Endpoint>,
    method: &str,
    input: &Value,
    directory: &str,
    project: impl Future<Output = Option<String>>,
    deadline: Instant,
) -> Option<Value> {
    let label = match method {
        "history" if input["purpose"] == "search" => "search",
        "historyRanked" => "rankedSearch",
        _ => return None,
    };
    let database = super::proven(app, endpoint, label, deadline).await?;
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
