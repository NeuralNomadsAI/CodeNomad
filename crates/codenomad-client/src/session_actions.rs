//! Native session row actions: workspace favorites, rename, archive/restore, and delete.
use crate::{
    backend::Backend,
    catalog::{Project, read_json, require_success},
    history::{Result, valid_id},
};
use serde_json::{Value, json};
use std::collections::HashSet;

/// A big conversation takes OpenCode minutes to delete. The request ends with its answer or with
/// the connection, which TCP keepalive watches; this cap only frees a task nothing else would.
const DELETE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3600);

/// The deletion was refused and nothing was deleted: there is nothing to read back.
#[derive(Debug)]
pub struct DeleteRefused;

impl std::fmt::Display for DeleteRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the deletion was refused")
    }
}

impl std::error::Error for DeleteRefused {}

/// Passes an answer on, unless it is a 4xx no started deletion can end in.
async fn unless_refused(response: reqwest::Response) -> Result<reqwest::Response> {
    let status = response.status();
    if !status.is_client_error() || matches!(status.as_u16(), 401 | 404 | 408 | 429) {
        return Ok(response);
    }
    // The saved-server relay answers 403 `auth` on its own, also after forwarding a request.
    if status == reqwest::StatusCode::FORBIDDEN
        && crate::backend::read_json_limited(response, 4096)
            .await
            .is_ok_and(|body| body["error"] == "auth")
    {
        return Err("the relay dropped the deletion's answer".into());
    }
    Err(DeleteRefused.into())
}

/// Returns true when a session action HTTP error came from HTTP 401 Unauthorized.
pub fn is_unauthorized(err: &(dyn std::error::Error + 'static)) -> bool {
    err.downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        == Some(reqwest::StatusCode::UNAUTHORIZED)
}

/// Classification of a `read_session_favorites` failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FavoritesReadError {
    Unauthorized,
    Transient,
    Permanent,
}

/// Classifies a session-favorites read error into unauthorized (401), transient
/// (network/transport, 408, 429, or 5xx), or permanent (other 4xx/3xx or parse errors).
pub fn classify_favorites_read_error(
    err: &(dyn std::error::Error + 'static),
) -> FavoritesReadError {
    let Some(req_err) = err.downcast_ref::<reqwest::Error>() else {
        return FavoritesReadError::Permanent;
    };
    match req_err.status() {
        Some(reqwest::StatusCode::UNAUTHORIZED) => FavoritesReadError::Unauthorized,
        Some(status)
            if status.is_server_error()
                || status == reqwest::StatusCode::REQUEST_TIMEOUT
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS =>
        {
            FavoritesReadError::Transient
        }
        Some(_) => FavoritesReadError::Permanent,
        None if !req_err.is_builder() && !req_err.is_decode() => FavoritesReadError::Transient,
        None => FavoritesReadError::Permanent,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionFavoritesSnapshot {
    pub source: String,
    pub revision: u64,
    pub records: HashSet<String>,
}

fn parse_favorites_snapshot(value: &Value) -> Result<SessionFavoritesSnapshot> {
    let source = value["source"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("invalid favorites snapshot source")?;
    let revision = value["revision"]
        .as_u64()
        .ok_or("invalid favorites snapshot revision")?;
    let map = value["records"]
        .as_object()
        .ok_or("invalid favorites snapshot records")?;
    let mut records = HashSet::with_capacity(map.len());
    for key in map.keys() {
        records.insert(key.clone());
    }
    Ok(SessionFavoritesSnapshot {
        source: source.to_owned(),
        revision,
        records,
    })
}

impl Backend {
    /// Read workspace session favorites (`GET /api/workspaces/{id}/session-favorites`).
    pub async fn read_session_favorites(
        &self,
        project: &Project,
        reconcile: bool,
    ) -> Result<SessionFavoritesSnapshot> {
        let mut url = format!(
            "{}api/workspaces/{}/session-favorites",
            self.base, project.id
        );
        if reconcile {
            url.push_str("?reconcile=1");
        }
        let request = self
            .client
            .get(url)
            .header(reqwest::header::CACHE_CONTROL, "no-store");
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request.send().await?;
        let body = read_json(response).await?;
        parse_favorites_snapshot(&body)
    }

    /// Drop the restart the server holds until the quota resets
    /// (`DELETE /api/quota-waits/{session}`).
    pub async fn cancel_quota_wait(&self, session_id: &str) -> Result<()> {
        if !valid_id(session_id) {
            return Err("invalid session id".into());
        }
        let url = format!("{}api/quota-waits/{session_id}", self.base);
        require_success(self.client.delete(url).send().await?)?;
        Ok(())
    }

    /// Persist a session favorite toggle (`PUT /api/workspaces/{id}/session-favorites/{session}`).
    pub async fn save_session_favorite(
        &self,
        project: &Project,
        session_id: &str,
        favorite: bool,
    ) -> Result<SessionFavoritesSnapshot> {
        if !valid_id(session_id) {
            return Err("invalid session id".into());
        }
        let response = self
            .client
            .put(format!(
                "{}api/workspaces/{}/session-favorites/{session_id}",
                self.base, project.id
            ))
            .json(&json!({ "favorite": favorite }))
            .send()
            .await?;
        let body = read_json(response).await?;
        parse_favorites_snapshot(&body)
    }

    /// Rename a session (`PATCH /workspaces/{id}/instance/api/session/{session}`).
    pub async fn rename_session(
        &self,
        project: &Project,
        session_id: &str,
        title: &str,
    ) -> Result<()> {
        if !valid_id(session_id) {
            return Err("invalid session id".into());
        }
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err("session title is required".into());
        }
        let response = self
            .client
            .patch(format!(
                "{}workspaces/{}/instance/api/session/{session_id}",
                self.base, project.id
            ))
            .json(&json!({ "title": trimmed }))
            .send()
            .await?;
        require_success(response)?;
        self.client
            .rename_session_node(&project.id, session_id, trimmed);
        Ok(())
    }

    /// Returns direct child sessions observed for `parent_id` on this connection.
    pub fn session_children(
        &self,
        project: &Project,
        parent_id: &str,
    ) -> Vec<crate::http::ChildSession> {
        self.client.session_children(&project.id, parent_id)
    }

    /// Monotonic version bumped whenever cached child-session edges change on this connection.
    pub fn session_children_version(&self) -> u64 {
        self.client.session_children_version()
    }

    /// Monotonic version bumped whenever cached archived-session flags change on this connection.
    pub fn archived_sessions_version(&self) -> u64 {
        self.client.archived_sessions_version()
    }

    /// Monotonic version bumped whenever cached interrupted-session boundaries change.
    pub fn interrupted_sessions_version(&self) -> u64 {
        self.client.interrupted_sessions_version()
    }

    /// Monotonic version bumped whenever cached session metadata changes.
    pub fn session_meta_version(&self) -> u64 {
        self.client.session_meta_version()
    }

    /// Returns true when `project` has at least one cached interrupted-session boundary.
    pub fn has_interrupted_sessions(&self, project: &Project) -> bool {
        self.client.has_interrupted_sessions(&project.id)
    }

    /// Snapshots archived flags and child-session edges for `project` in one lock per table.
    pub fn project_session_tree_snapshot(
        &self,
        project: &Project,
    ) -> (
        std::collections::HashSet<String>,
        std::collections::HashMap<String, Vec<crate::http::ChildSession>>,
    ) {
        self.client.project_session_tree_snapshot(&project.id)
    }

    /// Snapshots archived flags, child-session edges and session metadata for `project`
    /// in one lock per table for sidebar search/filter projection.
    pub fn project_session_filter_snapshot(
        &self,
        project: &Project,
    ) -> (
        std::collections::HashSet<String>,
        std::collections::HashMap<String, Vec<crate::http::ChildSession>>,
        std::collections::HashMap<String, crate::http::SessionMeta>,
    ) {
        self.client.project_session_filter_snapshot(&project.id)
    }

    /// Replaces the child-session map for `project` with an authoritative workspace projection.
    pub fn replace_session_children(
        &self,
        project: &Project,
        children: impl IntoIterator<Item = crate::http::ChildSession>,
    ) {
        self.client.replace_session_children(&project.id, children);
    }

    /// Returns the observed direct parent ID of `session_id` in `project`, if any.
    pub fn session_parent_id(&self, project: &Project, session_id: &str) -> Option<String> {
        self.client.session_parent_id(&project.id, session_id)
    }

    /// Returns true when at least one child session is known for `parent_id` on this connection.
    pub fn has_session_children(&self, project: &Project, parent_id: &str) -> bool {
        self.client.has_session_children(&project.id, parent_id)
    }

    /// Returns the observed title of a child session in `project`, if known.
    pub fn session_child_title(&self, project: &Project, session_id: &str) -> Option<String> {
        self.client.session_child_title(&project.id, session_id)
    }

    /// Returns true when `session_id` is known in the cached session tree of `project`.
    pub fn has_session_node(&self, project: &Project, session_id: &str) -> bool {
        self.client.has_session_node(&project.id, session_id)
    }

    /// Returns true when the latest native session inventory or archive write observed
    /// `time.archived` set for this session on the current connection.
    pub fn is_session_archived(&self, project: &Project, session_id: &str) -> bool {
        self.client.is_session_archived(&project.id, session_id)
    }

    /// Returns the native `time.idle` boundary when the latest session inventory observed
    /// `outcome == "interrupted"` for this session.
    pub fn session_interrupted_boundary(&self, project: &Project, session_id: &str) -> Option<u64> {
        self.client
            .session_interrupted_boundary(&project.id, session_id)
    }

    /// Returns the latest observed directory for `session_id` in `project`, if known.
    pub fn cached_session_directory(&self, project: &Project, session_id: &str) -> Option<String> {
        self.client.session_directory(&project.id, session_id)
    }

    /// Returns the latest observed `updated` timestamp for `session_id` in `project` (0 if unknown).
    pub fn cached_session_updated(&self, project: &Project, session_id: &str) -> u64 {
        self.client.session_updated(&project.id, session_id)
    }

    /// Snapshots non-zero `updated` timestamps for `ids` in `project` under one lock.
    pub fn session_updated_for_ids<'a>(
        &self,
        project: &Project,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> std::collections::HashMap<String, u64> {
        self.client.session_updated_for_ids(&project.id, ids)
    }

    /// Snapshot effective family activity (`latestUpdated` across unarchived descendants) for all
    /// cached sessions in `project` with a single pass.
    pub fn cached_session_activity_map(
        &self,
        project: &Project,
    ) -> std::collections::HashMap<String, u64> {
        self.client.session_activity_map(&project.id)
    }

    /// Archive or restore a session (`PATCH /workspaces/{id}/instance/api/session/{session}`).
    pub async fn set_session_archived(
        &self,
        project: &Project,
        session_id: &str,
        archived: bool,
    ) -> Result<()> {
        if !valid_id(session_id) {
            return Err("invalid session id".into());
        }
        let response = self
            .client
            .patch(format!(
                "{}workspaces/{}/instance/api/session/{session_id}",
                self.base, project.id
            ))
            .json(&json!({ "archived": archived }))
            .send()
            .await?;
        require_success(response)?;
        self.client
            .set_session_archived_flag(&project.id, session_id, archived);
        Ok(())
    }

    /// Recheck the confirmed row immediately before sending a queued bulk delete.
    pub async fn delete_matching_session(
        &self,
        project: &Project,
        session_id: &str,
        directory: &str,
        title: &str,
        archived: bool,
    ) -> Result<()> {
        if !valid_id(session_id) {
            return Err(DeleteRefused.into());
        }
        let response = self
            .client
            .get(format!(
                "{}workspaces/{}/instance/api/session/{session_id}",
                self.base, project.id,
            ))
            .send()
            .await?;
        let data = read_json(unless_refused(response).await?).await?;
        let row = &data["data"];
        if row["id"].as_str() != Some(session_id)
            || !row["location"]["directory"]
                .as_str()
                .is_some_and(|actual| crate::same_server_path(actual, directory))
            || row["title"].as_str().unwrap_or_default() != title
            || row["time"]["archived"].is_null() == archived
        {
            return Err(DeleteRefused.into());
        }
        self.delete_session_at(project, session_id, Some(directory))
            .await
    }

    /// What became of a deletion that did not answer with success: gone if OpenCode says the
    /// conversation is not found, still there if it can be read (or is located elsewhere).
    /// Any other answer tells nothing and is an `Err`.
    pub async fn session_is_gone(&self, project: &Project, session_id: &str) -> Result<bool> {
        let Err(error) = self.read_session_parent(project, session_id).await else {
            return Ok(false);
        };
        match error.downcast_ref::<crate::catalog::SessionMissing>() {
            Some(missing) => Ok(missing.is_deleted()),
            None => Err(error),
        }
    }

    /// Delete a session (`DELETE /workspaces/{id}/instance/api/session/{session}`).
    pub async fn delete_session(&self, project: &Project, session_id: &str) -> Result<()> {
        self.delete_session_at(project, session_id, None).await
    }

    async fn delete_session_at(
        &self,
        project: &Project,
        session_id: &str,
        directory: Option<&str>,
    ) -> Result<()> {
        if !valid_id(session_id) {
            return Err(DeleteRefused.into());
        }
        let request = self
            .client
            .delete(format!(
                "{}workspaces/{}/instance/api/session/{session_id}",
                self.base, project.id
            ))
            .timeout(DELETE_TIMEOUT);
        let request = match directory {
            Some(directory) => request.query(&[("directory", directory)]),
            None => request,
        };
        require_success(unless_refused(request.send().await?).await?)?;
        self.client
            .remove_session_archived_flag(&project.id, session_id);
        self.client.remove_session_node(&project.id, session_id);
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut header_end = None;
        let mut content_len = 0usize;
        loop {
            let n = stream.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if header_end.is_none()
                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let headers = String::from_utf8_lossy(&buf[..pos]);
                for line in headers.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            if let Some(end) = header_end
                && buf.len() >= end + content_len
            {
                break;
            }
        }
        let end = header_end.unwrap_or(buf.len());
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        let req_line = head.lines().next().unwrap_or("").to_owned();
        let body = String::from_utf8_lossy(&buf[end..]).into_owned();
        (req_line, body)
    }

    #[test]
    fn session_actions_wire_contracts_match_server_rs_and_opencode() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = format!("http://{}/", listener.local_addr().unwrap());

        let expected: Vec<(&str, Option<Value>, u16, Option<Value>)> = vec![
            (
                "GET /api/workspaces/ws_1/session-favorites?reconcile=1 HTTP/1.1",
                None,
                200,
                Some(json!({
                    "source": "srv-a",
                    "revision": 2,
                    "records": { "ses_one": [] }
                })),
            ),
            (
                "PUT /api/workspaces/ws_1/session-favorites/ses_two HTTP/1.1",
                Some(json!({ "favorite": true })),
                200,
                Some(json!({
                    "source": "srv-a",
                    "revision": 3,
                    "records": { "ses_one": [], "ses_two": [] }
                })),
            ),
            (
                "PATCH /workspaces/ws_1/instance/api/session/ses_two HTTP/1.1",
                Some(json!({ "title": "Renamed session" })),
                204,
                None,
            ),
            (
                "PATCH /workspaces/ws_1/instance/api/session/ses_two HTTP/1.1",
                Some(json!({ "archived": true })),
                204,
                None,
            ),
            (
                "DELETE /workspaces/ws_1/instance/api/session/ses_two HTTP/1.1",
                None,
                204,
                None,
            ),
            (
                "GET /workspaces/ws_1/instance/api/session?directory=%2Frepo&parentID=null&limit=200&order=desc HTTP/1.1",
                None,
                200,
                Some(json!({
                    "data": [
                        {
                            "id": "ses_arch",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "title": "Archived",
                            "time": { "created": 1, "archived": 1700000000 }
                        },
                        {
                            "id": "ses_live",
                            "parentID": null,
                            "location": { "directory": "/repo" },
                            "title": "Live",
                            "time": { "created": 2, "archived": null }
                        },
                        {
                            "id": "ses_child",
                            "parentID": "ses_arch",
                            "location": { "directory": "/repo" },
                            "title": "Child",
                            "time": { "created": 3, "archived": 1700000001 }
                        }
                    ],
                    "cursor": {}
                })),
            ),
            (
                "DELETE /workspaces/ws_1/instance/api/session/ses_unauth HTTP/1.1",
                None,
                401,
                Some(json!({ "error": "Unauthorized" })),
            ),
        ];

        let worker = thread::spawn(move || {
            for (want_line, want_body, status, resp_json) in expected {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for {want_line}"
                    );
                    match listener.accept() {
                        Ok((s, _)) => break s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(e) => panic!("accept: {e}"),
                    }
                };
                let _ = stream.set_nonblocking(false);
                let (req_line, raw_body) = read_http_request(&mut stream);
                assert_eq!(req_line, want_line);
                if let Some(expected_body) = want_body {
                    let parsed: Value = serde_json::from_str(&raw_body).unwrap();
                    assert_eq!(parsed, expected_body);
                }
                let reason = match status {
                    200 => "OK",
                    204 => "No Content",
                    401 => "Unauthorized",
                    _ => "Error",
                };
                let payload = match resp_json {
                    Some(v) => serde_json::to_vec(&v).unwrap(),
                    None => Vec::new(),
                };
                let header = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                stream.write_all(header.as_bytes()).unwrap();
                stream.write_all(&payload).unwrap();
            }
        });

        let project = Project {
            id: "ws_1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let backend = Backend::unauthenticated(&addr).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let favs = backend
                .read_session_favorites(&project, true)
                .await
                .unwrap();
            assert_eq!(favs.source, "srv-a");
            assert_eq!(favs.revision, 2);
            assert!(favs.records.contains("ses_one"));

            let updated = backend
                .save_session_favorite(&project, "ses_two", true)
                .await
                .unwrap();
            assert_eq!(updated.revision, 3);
            assert!(updated.records.contains("ses_two"));

            backend
                .rename_session(&project, "ses_two", "  Renamed session  ")
                .await
                .unwrap();
            backend
                .set_session_archived(&project, "ses_two", true)
                .await
                .unwrap();
            assert!(backend.is_session_archived(&project, "ses_two"));
            backend.delete_session(&project, "ses_two").await.unwrap();
            assert!(!backend.is_session_archived(&project, "ses_two"));

            let _ = backend.sessions(&project, None).await.unwrap();
            assert!(backend.is_session_archived(&project, "ses_arch"));
            assert!(!backend.is_session_archived(&project, "ses_live"));
            assert!(backend.is_session_archived(&project, "ses_child"));

            let err = backend
                .delete_session(&project, "ses_unauth")
                .await
                .unwrap_err();
            assert!(is_unauthorized(err.as_ref()));

            assert!(
                backend
                    .rename_session(&project, "ses_two", "   ")
                    .await
                    .is_err()
            );
        });
        worker.join().unwrap();
    }

    #[test]
    fn classify_favorites_read_error_distinguishes_unauthorized_transient_and_permanent() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}/", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let responses = [
                ("401 Unauthorized", r#"{"error":"unauthorized"}"#),
                ("503 Service Unavailable", r#"{"error":"busy"}"#),
                ("500 Internal Server Error", r#"{"error":"boom"}"#),
                ("408 Request Timeout", r#"{"error":"timeout"}"#),
                ("429 Too Many Requests", r#"{"error":"slow down"}"#),
                ("400 Bad Request", r#"{"error":"bad"}"#),
                ("403 Forbidden", r#"{"error":"forbidden"}"#),
                ("404 Not Found", r#"{"error":"missing"}"#),
                ("200 OK", "not valid json{"),
                ("200 OK", r#"{"source":"","revision":1,"records":{}}"#),
            ];
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let project = Project {
            id: "ws_1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let backend = Backend::unauthenticated(&addr).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let expected = [
                FavoritesReadError::Unauthorized,
                FavoritesReadError::Transient,
                FavoritesReadError::Transient,
                FavoritesReadError::Transient,
                FavoritesReadError::Transient,
                FavoritesReadError::Permanent,
                FavoritesReadError::Permanent,
                FavoritesReadError::Permanent,
                FavoritesReadError::Permanent,
                FavoritesReadError::Permanent,
            ];
            for want in expected {
                let err = backend
                    .read_session_favorites(&project, false)
                    .await
                    .unwrap_err();
                assert_eq!(classify_favorites_read_error(err.as_ref()), want);
            }
        });
        worker.join().unwrap();

        // Connection refused / transport failure (closed ephemeral port) classifies as Transient.
        let closed_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_addr = format!("http://{}/", closed_listener.local_addr().unwrap());
        drop(closed_listener);
        let offline_backend = Backend::unauthenticated(&closed_addr).unwrap();
        rt.block_on(async {
            let err = offline_backend
                .read_session_favorites(&project, false)
                .await
                .unwrap_err();
            assert_eq!(
                classify_favorites_read_error(err.as_ref()),
                FavoritesReadError::Transient
            );
        });
    }
}
