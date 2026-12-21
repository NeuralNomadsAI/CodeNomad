//! Workspace file content search client (`GET /api/workspaces/{id}/files/content-search`).
use super::{FileError, classify_status, map_json_error, read_error_message, relative, string};
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
};
use serde_json::Value;
use std::ops::Range;

pub const MAX_CONTENT_SEARCH_QUERY_BYTES: usize = 512;
pub const MAX_CONTENT_SEARCH_LIMIT: usize = 200;
const MAX_CONTENT_SEARCH_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentMatch {
    pub path: String,
    pub line: usize,
    pub text: String,
    pub submatches: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentSearchResult {
    pub items: Vec<ContentMatch>,
    pub truncated: bool,
}

impl Backend {
    pub async fn search_file_contents(
        &self,
        directory: &str,
        q: &str,
        case_sensitive: bool,
        limit: usize,
    ) -> Result<ContentSearchResult> {
        if !valid_id(&self.workspace)
            || !crate::absolute_server_path(directory)
            || q.is_empty()
            || q.len() > MAX_CONTENT_SEARCH_QUERY_BYTES
            || q.contains(['\r', '\n', '\0'])
            || limit == 0
            || limit > MAX_CONTENT_SEARCH_LIMIT
        {
            return Err(FileError::InvalidRequest.into());
        }
        let limit_text = limit.to_string();
        let case_text = if case_sensitive { "true" } else { "false" };
        let response = self
            .client
            .get(format!(
                "{}api/workspaces/{}/files/content-search",
                self.base, self.workspace
            ))
            .query(&[
                ("directory", directory),
                ("q", q),
                ("case_sensitive", case_text),
                ("limit", limit_text.as_str()),
            ])
            .send()
            .await
            .map_err(|_| FileError::Transport)?;
        if !response.status().is_success() {
            let (status, message) = read_error_message(response).await;
            return Err(classify_content_search_status(status, message.as_deref()).into());
        }
        let data = read_json_limited(response, MAX_CONTENT_SEARCH_RESPONSE_BYTES)
            .await
            .map_err(map_json_error)?;
        decode_response(&data, directory, limit)
    }
}

fn classify_content_search_status(status: reqwest::StatusCode, message: Option<&str>) -> FileError {
    match status {
        reqwest::StatusCode::NOT_FOUND => match message {
            Some("Workspace not found") => FileError::WorkspaceUnavailable,
            _ => FileError::Unavailable,
        },
        reqwest::StatusCode::SERVICE_UNAVAILABLE | reqwest::StatusCode::NOT_IMPLEMENTED => {
            FileError::Unavailable
        }
        _ => classify_status(status, message),
    }
}

fn decode_response(data: &Value, directory: &str, limit: usize) -> Result<ContentSearchResult> {
    let Some(truncated) = data.get("truncated").and_then(Value::as_bool) else {
        return Err(FileError::UnexpectedResponse.into());
    };
    let Some(rows) = data.get("items").and_then(Value::as_array) else {
        return Err(FileError::UnexpectedResponse.into());
    };
    if rows.len() > limit {
        return Err(FileError::UnexpectedResponse.into());
    }
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let path = string(row, "path")?;
        if relative(path, false, directory).is_err() {
            return Err(FileError::UnexpectedResponse.into());
        }
        let line = row
            .get("line")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
            .filter(|&v| v >= 1)
            .ok_or(FileError::UnexpectedResponse)?;
        let text = string(row, "text")?;
        if text.contains(['\r', '\n', '\0']) {
            return Err(FileError::UnexpectedResponse.into());
        }
        let Some(raw_submatches) = row.get("submatches").and_then(Value::as_array) else {
            return Err(FileError::UnexpectedResponse.into());
        };
        if raw_submatches.is_empty() {
            return Err(FileError::UnexpectedResponse.into());
        }
        let mut submatches = Vec::with_capacity(raw_submatches.len());
        let mut prev_end = 0usize;
        for range in raw_submatches {
            let start = range
                .get("start")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(FileError::UnexpectedResponse)?;
            let end = range
                .get("end")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or(FileError::UnexpectedResponse)?;
            if start < prev_end
                || start >= end
                || end > text.len()
                || !text.is_char_boundary(start)
                || !text.is_char_boundary(end)
            {
                return Err(FileError::UnexpectedResponse.into());
            }
            prev_end = end;
            submatches.push(start..end);
        }
        items.push(ContentMatch {
            path: path.to_owned(),
            line,
            text: text.to_owned(),
            submatches,
        });
    }
    Ok(ContentSearchResult { items, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn error_status_mapping_distinguishes_missing_route_and_workspace_unavailable() {
        assert_eq!(
            classify_content_search_status(
                reqwest::StatusCode::NOT_FOUND,
                Some("Workspace not found")
            ),
            FileError::WorkspaceUnavailable
        );
        assert_eq!(
            classify_content_search_status(reqwest::StatusCode::NOT_FOUND, Some("Not Found")),
            FileError::Unavailable
        );
        assert_eq!(
            classify_content_search_status(reqwest::StatusCode::NOT_FOUND, None),
            FileError::Unavailable
        );
        assert_eq!(
            classify_content_search_status(
                reqwest::StatusCode::SERVICE_UNAVAILABLE,
                Some("Content search is busy")
            ),
            FileError::Unavailable
        );
        assert_eq!(
            classify_content_search_status(reqwest::StatusCode::FORBIDDEN, None),
            FileError::AccessDenied
        );
        assert_eq!(
            classify_content_search_status(
                reqwest::StatusCode::BAD_REQUEST,
                Some("Directory is not owned by this workspace")
            ),
            FileError::AccessDenied
        );
        assert_eq!(
            classify_content_search_status(reqwest::StatusCode::UNAUTHORIZED, None),
            FileError::Unauthorized
        );
        assert_eq!(
            classify_content_search_status(reqwest::StatusCode::INTERNAL_SERVER_ERROR, None),
            FileError::Server
        );
    }

    #[test]
    fn decoder_validates_paths_lines_utf8_boundaries_and_disjoint_submatches() {
        let valid = json!({
            "items": [{
                "path": "src/lib.rs",
                "line": 7,
                "text": "Un CAFÉ et café",
                "submatches": [{"start": 3, "end": 8}, {"start": 12, "end": 17}]
            }],
            "truncated": true
        });
        let decoded = decode_response(&valid, "/trial", 10).unwrap();
        assert!(decoded.truncated);
        assert_eq!(decoded.items.len(), 1);
        assert_eq!(decoded.items[0].path, "src/lib.rs");
        assert_eq!(decoded.items[0].line, 7);
        assert_eq!(decoded.items[0].submatches, vec![3..8, 12..17]);

        let invalid_cases = [
            json!({"items": [], "truncated": "false"}),
            json!({"items": [{"path": "../escape.rs", "line": 1, "text": "x", "submatches": [{"start": 0, "end": 1}]}], "truncated": false}),
            json!({"items": [{"path": "a.rs", "line": 0, "text": "x", "submatches": [{"start": 0, "end": 1}]}], "truncated": false}),
            json!({"items": [{"path": "a.rs", "line": 1, "text": "a\nb", "submatches": [{"start": 0, "end": 1}]}], "truncated": false}),
            json!({"items": [{"path": "a.rs", "line": 1, "text": "abc", "submatches": []}], "truncated": false}),
            json!({"items": [{"path": "a.rs", "line": 1, "text": "abc", "submatches": [{"start": 1, "end": 1}]}], "truncated": false}),
            json!({"items": [{"path": "a.rs", "line": 1, "text": "abc", "submatches": [{"start": 0, "end": 2}, {"start": 1, "end": 3}]}], "truncated": false}),
            // Mid-codepoint boundary inside `'é'` (2 bytes: 0..2).
            json!({"items": [{"path": "a.rs", "line": 1, "text": "é", "submatches": [{"start": 0, "end": 1}]}], "truncated": false}),
        ];
        for bad in invalid_cases {
            let err = decode_response(&bad, "/trial", 10).unwrap_err();
            assert_eq!(
                err.downcast_ref::<FileError>(),
                Some(&FileError::UnexpectedResponse),
                "expected UnexpectedResponse for {bad}"
            );
        }

        // More items than requested limit is rejected.
        let too_many = json!({
            "items": [
                {"path": "a.rs", "line": 1, "text": "x", "submatches": [{"start": 0, "end": 1}]},
                {"path": "b.rs", "line": 1, "text": "x", "submatches": [{"start": 0, "end": 1}]}
            ],
            "truncated": false
        });
        assert_eq!(
            decode_response(&too_many, "/trial", 1)
                .unwrap_err()
                .downcast_ref::<FileError>(),
            Some(&FileError::UnexpectedResponse)
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod http_tests {
    use super::*;
    use crate::http::Http;
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex, mpsc},
        thread,
        time::{Duration, Instant},
    };

    struct Fixture {
        backend: Backend,
        requests: Arc<Mutex<Vec<String>>>,
        stop: mpsc::Sender<()>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl Fixture {
        fn new(responses: Vec<(u16, Vec<u8>)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let base = format!("http://{}/", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let received = requests.clone();
            let (stop, stopped) = mpsc::channel();
            let worker = thread::spawn(move || {
                for (status, body) in responses {
                    let end = Instant::now() + Duration::from_secs(5);
                    let mut socket = loop {
                        if stopped.try_recv().is_ok() {
                            return;
                        }
                        assert!(Instant::now() < end, "expected content-search HTTP request");
                        match listener.accept() {
                            Ok((socket, _)) => break socket,
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(2))
                            }
                            Err(e) => panic!("fixture accept: {e}"),
                        }
                    };
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    socket
                        .set_write_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut header = Vec::new();
                    while !header.ends_with(b"\r\n\r\n") {
                        assert!(header.len() < 32768);
                        let mut byte = [0];
                        socket.read_exact(&mut byte).unwrap();
                        header.push(byte[0]);
                    }
                    let header = String::from_utf8(header).unwrap();
                    let line = header.lines().next().unwrap().to_string();
                    received.lock().unwrap().push(line);
                    let resp = format!(
                        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    if socket.write_all(resp.as_bytes()).is_ok() {
                        let _ = socket.write_all(&body);
                    }
                }
            });
            Self {
                backend: Backend {
                    client: Http::new().unwrap(),
                    base,
                    workspace: "workspace".into(),
                    session: String::new(),
                    client_id: "content-search-fixture".into(),
                    session_directory: None,
                    fresh_mode: false,
                },
                requests,
                stop,
                worker: Some(worker),
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(worker) = self.worker.take() {
                worker.join().unwrap();
            }
        }
    }

    fn run(test: impl std::future::Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(test)
    }

    #[test]
    fn wire_query_preserves_spaces_and_maps_missing_route_and_busy_to_unavailable() {
        run(async {
            let body = serde_json::to_vec(&json!({
                "items": [{
                    "path": "src/main.rs",
                    "line": 12,
                    "text": "  needle  ",
                    "submatches": [{"start": 1, "end": 9}]
                }],
                "truncated": false
            }))
            .unwrap();
            let fixture = Fixture::new(vec![
                (200, body),
                (404, b"Not Found".to_vec()),
                (404, br#"{"error":"Workspace not found"}"#.to_vec()),
                (503, br#"{"error":"Content search is busy"}"#.to_vec()),
                (
                    400,
                    br#"{"error":"Directory is not owned by this workspace"}"#.to_vec(),
                ),
            ]);

            let ok = fixture
                .backend
                .search_file_contents("/trial", " needle ", true, 25)
                .await
                .unwrap();
            assert!(!ok.truncated);
            assert_eq!(ok.items.len(), 1);
            assert_eq!(ok.items[0].path, "src/main.rs");
            assert_eq!(ok.items[0].line, 12);
            assert_eq!(ok.items[0].submatches, vec![1..9]);

            assert_eq!(
                fixture
                    .backend
                    .search_file_contents("/trial", "needle", false, 10)
                    .await
                    .unwrap_err()
                    .downcast_ref::<FileError>(),
                Some(&FileError::Unavailable)
            );
            assert_eq!(
                fixture
                    .backend
                    .search_file_contents("/trial", "needle", false, 10)
                    .await
                    .unwrap_err()
                    .downcast_ref::<FileError>(),
                Some(&FileError::WorkspaceUnavailable)
            );
            assert_eq!(
                fixture
                    .backend
                    .search_file_contents("/trial", "needle", false, 10)
                    .await
                    .unwrap_err()
                    .downcast_ref::<FileError>(),
                Some(&FileError::Unavailable)
            );
            assert_eq!(
                fixture
                    .backend
                    .search_file_contents("/trial", "needle", false, 10)
                    .await
                    .unwrap_err()
                    .downcast_ref::<FileError>(),
                Some(&FileError::AccessDenied)
            );

            assert_eq!(
                fixture.requests.lock().unwrap()[0],
                "GET /api/workspaces/workspace/files/content-search?directory=%2Ftrial&q=+needle+&case_sensitive=true&limit=25 HTTP/1.1"
            );

            // Client-side validation rejects invalid inputs before sending any HTTP request.
            for (dir, q, limit) in [
                ("relative", "ok", 10),
                ("/trial", "", 10),
                ("/trial", "a\nb", 10),
                ("/trial", "a\rb", 10),
                ("/trial", "a\0b", 10),
                ("/trial", "ok", 0),
                ("/trial", "ok", MAX_CONTENT_SEARCH_LIMIT + 1),
            ] {
                assert_eq!(
                    fixture
                        .backend
                        .search_file_contents(dir, q, false, limit)
                        .await
                        .unwrap_err()
                        .downcast_ref::<FileError>(),
                    Some(&FileError::InvalidRequest)
                );
            }
        });
    }
}
