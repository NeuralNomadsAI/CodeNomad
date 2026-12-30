//! `POST /api/workspaces/:id/session-history/:action`: history navigation through the
//! native read-only SQLite reader (`outline`, `outlinePreview`, `window`), schema-checked both ways.
mod attachment;
mod native;
mod navigation;
pub(super) use native::SLOT_WAIT;
pub(super) use native::images as native_images;
pub(super) use native::images_conversation as native_images_conversation;
#[cfg(test)]
pub(crate) use native::name_test_database;
pub(super) use native::outline_preview as native_outline_preview;
pub(super) use native::search::{RankedTarget, answer as native_search, answer_ranked_batch as native_ranked_batch};
pub(super) use native::serve as cleanup;
pub(crate) use native::{cache_directory, proven_database, storage::open_readonly};
mod payload;
mod placement;

use super::user_files;
use crate::App;
pub use attachment::attachment;
pub use navigation::handle;
pub(super) use placement::Placement;
pub use placement::PlacementFlights;
use placement::Recheck;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
pub fn pending_valid(value: &Value) -> bool {
    crate::sessions::contracts::valid(crate::sessions::contracts::get("pending", true), value)
}

/// Why the database of this daemon can never answer a history read.
async fn unanswerable(
    app: &App,
    endpoint: &std::sync::Arc<crate::opencode::Endpoint>,
    deadline: tokio::time::Instant,
) -> Option<&'static str> {
    native::unreadable(app, endpoint, deadline).await
}

async fn project<T: Send + 'static>(
    work: impl FnOnce(CancellationToken) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    // Drop aborts a queued task and signals a running projection; the worker owns its buffers.
    let cancelled = CancellationToken::new();
    let _stop = cancelled.clone().drop_guard();
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn_blocking(move || work(cancelled));
    tasks.join_next().await.expect("one history projection")
}

#[cfg(test)]
#[tokio::test]
async fn history_disconnect_releases_a_running_projection_reservation() {
    let memory = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let reservation = memory.clone().acquire_owned().await.unwrap();
    let (active, started) = tokio::sync::oneshot::channel();
    let worker = tokio::spawn(project(move |cancel| {
        let _reservation = reservation;
        active.send(()).unwrap();
        while !cancel.is_cancelled() {
            std::thread::park_timeout(std::time::Duration::from_millis(1));
        }
    }));
    started.await.unwrap();
    worker.abort();
    let _ = worker.await;
    let _next = tokio::time::timeout(std::time::Duration::from_secs(2), memory.acquire())
        .await
        .expect("cancellation must reach a running projection and release its reservation")
        .unwrap();
}

#[cfg(test)]
#[test]
fn parse_window_filter_header_accepts_valid_specs_and_rejects_malformed() {
    use axum::http::{HeaderMap, HeaderValue};
    use serde_json::json;
    let parse = |raw: &str| {
        let mut headers = HeaderMap::new();
        headers.insert("x-codenomad-window-filter", HeaderValue::from_str(raw).unwrap());
        parse_window_filter_header(&headers)
    };
    assert_eq!(
        parse("tools=all;reasoning=1;system=1"),
        Some(json!({"hideAllTools": true, "hideReasoning": true, "hideSystem": true}))
    );
    assert_eq!(
        parse("tools=read,grep;reasoning=1"),
        Some(json!({"hideTools": ["read", "grep"], "hideReasoning": true}))
    );
    assert_eq!(parse(""), None);
    assert_eq!(parse("tools=read,read"), None);
    assert_eq!(parse("tools=bogus"), None);
    assert_eq!(parse("reasoning=0"), None);
    assert_eq!(parse("tools=all;tools=read"), None);
    assert_eq!(parse("tools=all; reasoning=1"), None);
}

const WINDOW_FILTER_TOOLS: [&str; 15] = [
    "bash",
    "read",
    "write",
    "edit",
    "patch",
    "webfetch",
    "websearch",
    "glob",
    "grep",
    "task",
    "execute",
    "skill",
    "question",
    "invalid",
    "other",
];

fn parse_window_filter_header(headers: &axum::http::HeaderMap) -> Option<Value> {
    let raw = headers.get("x-codenomad-window-filter")?.to_str().ok()?;
    if raw.is_empty() || raw.len() > 256 || raw.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let mut seen_tools = false;
    let mut seen_reasoning = false;
    let mut seen_system = false;
    let mut obj = serde_json::Map::new();
    for part in raw.split(';') {
        let (key, value) = part.split_once('=')?;
        match key {
            "tools" if !seen_tools => {
                seen_tools = true;
                if value == "all" {
                    obj.insert("hideAllTools".into(), Value::Bool(true));
                } else {
                    let mut tools = Vec::new();
                    for item in value.split(',') {
                        if !WINDOW_FILTER_TOOLS.contains(&item)
                            || tools.iter().any(|t: &Value| t.as_str() == Some(item))
                        {
                            return None;
                        }
                        tools.push(Value::String(item.to_owned()));
                    }
                    if tools.is_empty() || tools.len() > WINDOW_FILTER_TOOLS.len() {
                        return None;
                    }
                    obj.insert("hideTools".into(), Value::Array(tools));
                }
            }
            "reasoning" if !seen_reasoning && value == "1" => {
                seen_reasoning = true;
                obj.insert("hideReasoning".into(), Value::Bool(true));
            }
            "system" if !seen_system && value == "1" => {
                seen_system = true;
                obj.insert("hideSystem".into(), Value::Bool(true));
            }
            _ => return None,
        }
    }
    (!obj.is_empty()).then_some(Value::Object(obj))
}

pub(crate) const OUTLINE_TOOLS_HEADER: &str = "x-codenomad-outline-tools";

pub(crate) fn wants_outline_tools(headers: &axum::http::HeaderMap) -> bool {
    let mut versions = headers.get_all(OUTLINE_TOOLS_HEADER).into_iter();
    versions.next().is_some_and(|v| v == "1") && versions.next().is_none()
}

#[test]
fn outline_tools_require_explicit_opt_in() {
    let mut headers = axum::http::HeaderMap::new();
    assert!(!wants_outline_tools(&headers));
    headers.insert(OUTLINE_TOOLS_HEADER, "2".parse().unwrap());
    assert!(!wants_outline_tools(&headers));
    headers.insert(OUTLINE_TOOLS_HEADER, "1".parse().unwrap());
    assert!(wants_outline_tools(&headers));
    headers.append(OUTLINE_TOOLS_HEADER, "1".parse().unwrap());
    assert!(!wants_outline_tools(&headers));
}

#[test]
fn directory_anchor_accepts_existing_or_missing_descendant_and_rejects_files() {
    use crate::worktrees::ownership::directory_anchor;
    let dir = crate::shared::test_dir("media-anchor");
    let file = dir.join("leaf.txt");
    std::fs::write(&file, "x").unwrap();
    assert_eq!(directory_anchor(&dir), Ok(Some(dir.as_path())));
    assert_eq!(directory_anchor(&dir.join("missing").join("nested")), Ok(Some(dir.as_path())));
    assert_eq!(directory_anchor(&file), Ok(None));
    assert_eq!(directory_anchor(&file.join("child")), Ok(None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(test)]
pub(super) static WINDOW_POOL_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn an_outline_reservation_leaves_room_for_a_maximum_deferred_window() {
    use crate::shared::{ResponsePool, reserve_response_memory};
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    let _outline = reserve_response_memory(ResponsePool::HistoryOutline, 56 * 1024 * 1024).await.unwrap();
    let _window = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        reserve_response_memory(ResponsePool::HistoryWindow, 32 * 1024 * 1024 + 64 * 1024),
    )
    .await
    .expect("outline must not block window admission")
    .unwrap();
}
