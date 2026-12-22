//! Bounded HTTP contracts for workspace background shells (`GET /api/workspaces/:id/background-shells`,
//! `GET /api/shell/:id/output`, `DELETE /api/shell/:id`), mirroring `packages/ui/src/stores/shells.ts`
//! and `packages/ui/src/stores/shell-store.ts`.
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
};
use serde_json::{Map, Value};

const SHELL_LIST_BYTES: usize = 4 * 1024 * 1024;
const SHELL_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_SHELLS: usize = 512;
pub const DEFAULT_OUTPUT_LIMIT: usize = 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
const SHELL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub struct ShellInfo {
    pub id: String,
    pub command: String,
    pub cwd: String,
    pub shell: String,
    pub file: String,
    pub status: String,
    pub pid: Option<u64>,
    pub exit_code: Option<i64>,
    pub signal: Option<String>,
    pub metadata: Map<String, Value>,
    pub started_at: Option<u64>,
    pub completed_at: Option<u64>,
}

impl ShellInfo {
    pub fn session_id(&self) -> Option<&str> {
        self.metadata
            .get("sessionID")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellOutput {
    pub output: String,
    pub cursor: u64,
    pub size: u64,
    pub truncated: bool,
}

impl ShellOutput {
    pub fn byte_len(&self) -> u64 {
        self.size
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellOutputError {
    /// The shell is missing or the output route is unsupported (`404`, `405`, `501`).
    Unavailable,
    /// A transient network, timeout or server error.
    Transient,
}

impl ShellOutputError {
    pub fn from_error(error: &crate::history::Error) -> Self {
        let unavailable = error
            .downcast_ref::<reqwest::Error>()
            .and_then(reqwest::Error::status)
            .is_some_and(|status| matches!(status.as_u16(), 404 | 405 | 501));
        if unavailable {
            Self::Unavailable
        } else {
            Self::Transient
        }
    }
}

/// Appends incremental shell output while keeping at most `max_bytes` from the tail without
/// splitting UTF-8 codepoints or ANSI escape sequences.
pub fn append_shell_output(current: &str, chunk: &str, max_bytes: usize) -> (String, bool) {
    let mut combined = String::with_capacity(current.len().saturating_add(chunk.len()));
    combined.push_str(current);
    combined.push_str(chunk);
    let kept = tail_shell_output(&combined, max_bytes).len();
    if kept == combined.len() {
        return (combined, false);
    }
    (combined.split_off(combined.len() - kept), true)
}

/// The end of shell output that fits `max_bytes`, without splitting UTF-8 codepoints or ANSI
/// escape sequences.
pub fn tail_shell_output(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    if max_bytes == 0 {
        return "";
    }

    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let bytes = text.as_bytes();
    if start + 1 < bytes.len() && bytes[start] == 0x1b && bytes[start + 1] == b'\\' {
        start += 2;
    } else if start > 0 && start < bytes.len() && bytes[start] == b'\\' && bytes[start - 1] == 0x1b
    {
        start += 1;
    }
    if let Some(escape) = bytes[..start].iter().rposition(|&b| b == 0x1b) {
        let next = bytes.get(escape + 1).copied();
        let (control_seq, end) = match next {
            Some(b'[') => {
                let end = ((escape + 2)..bytes.len()).find_map(|idx| {
                    let b = bytes[idx];
                    (b == 0x18 || b == 0x1a || (0x40..=0x7e).contains(&b)).then_some(idx + 1)
                });
                (true, end)
            }
            Some(b']') => {
                let end = ((escape + 2)..bytes.len()).find_map(|idx| {
                    let b = bytes[idx];
                    if b == 0x07 || b == 0x18 || b == 0x1a {
                        Some(idx + 1)
                    } else if b == 0x1b && bytes.get(idx + 1) == Some(&b'\\') {
                        Some(idx + 2)
                    } else {
                        None
                    }
                });
                (true, end)
            }
            Some(b'P' | b'X' | b'^' | b'_') => {
                let end = ((escape + 2)..bytes.len()).find_map(|idx| {
                    let b = bytes[idx];
                    if b == 0x18 || b == 0x1a {
                        Some(idx + 1)
                    } else if b == 0x1b && bytes.get(idx + 1) == Some(&b'\\') {
                        Some(idx + 2)
                    } else {
                        None
                    }
                });
                (true, end)
            }
            _ => (false, None),
        };
        if control_seq {
            if let Some(seq_end) = end {
                if seq_end >= start {
                    start = seq_end;
                }
            } else if escape < start {
                start = bytes.len();
            }
        }
    }
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

#[derive(Clone, Debug, PartialEq)]
pub enum BackgroundShellsListOutcome {
    Ok {
        directory: String,
        shells: Vec<ShellInfo>,
    },
    Unsupported,
    Failed,
}

fn with_timeout(request: crate::http::RequestBuilder) -> crate::http::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    {
        request.timeout(SHELL_TIMEOUT)
    }
    #[cfg(target_arch = "wasm32")]
    {
        request.fetch_cache_no_store()
    }
}

fn parse_shell(row: &Value) -> Option<ShellInfo> {
    let id = row["id"].as_str()?.trim();
    if !valid_id(id) {
        return None;
    }
    let command = row["command"].as_str().unwrap_or("").to_owned();
    let cwd = row["cwd"].as_str().unwrap_or("").to_owned();
    let shell = row["shell"].as_str().unwrap_or("").to_owned();
    let file = row["file"].as_str().unwrap_or("").to_owned();
    let status = row["status"].as_str().unwrap_or("unknown").to_owned();
    let pid = row["pid"].as_u64();
    let exit_code = row["exit"].as_i64();
    let signal = row["signal"].as_str().map(str::to_owned);
    let metadata = row["metadata"].as_object().cloned().unwrap_or_default();
    let started_at = row["time"]["started"].as_u64();
    let completed_at = row["time"]["completed"].as_u64();
    Some(ShellInfo {
        id: id.to_owned(),
        command,
        cwd,
        shell,
        file,
        status,
        pid,
        exit_code,
        signal,
        metadata,
        started_at,
        completed_at,
    })
}

impl Backend {
    fn shell_api_url(&self, path: &str) -> String {
        format!(
            "{}workspaces/{}/instance/api/{path}",
            self.base, self.workspace
        )
    }

    /// Lists running background shells owned by the workspace for `directory`
    /// (`GET /api/workspaces/:id/background-shells?directory=...`).
    pub async fn background_shells(&self, directory: &str) -> Result<Vec<ShellInfo>> {
        if !valid_id(&self.workspace) || directory.trim().is_empty() || directory.contains('\0') {
            return Err("invalid background shells request".into());
        }
        let url = format!(
            "{}api/workspaces/{}/background-shells",
            self.base, self.workspace
        );
        let response = with_timeout(self.client.get(url).query(&[("directory", directory)]))
            .send()
            .await?
            .error_for_status()?;
        let body = read_json_limited(response, SHELL_LIST_BYTES).await?;
        let items = body["data"]
            .as_array()
            .or_else(|| body.as_array())
            .ok_or("unexpected shell list response")?;
        if items.len() > MAX_SHELLS {
            return Err("shell list exceeds limit".into());
        }
        let mut shells = Vec::with_capacity(items.len());
        let mut seen = std::collections::HashSet::with_capacity(items.len());
        for row in items {
            if let Some(shell) = parse_shell(row)
                && seen.insert(shell.id.clone())
            {
                shells.push(shell);
            }
        }
        Ok(shells)
    }

    /// Resolves the active session or workspace directory and fetches the workspace-owned
    /// background shells inventory, distinguishing unsupported routes (404/405/501) from errors.
    pub async fn load_background_shells(
        &self,
        fallback_directory: Option<&str>,
    ) -> BackgroundShellsListOutcome {
        if !valid_id(&self.workspace) {
            return BackgroundShellsListOutcome::Failed;
        }
        let valid_dir = |d: &str| !d.trim().is_empty() && !d.contains('\0');
        let directory =
            if let Some(dir) = self.session_directory.as_deref().filter(|d| valid_dir(d)) {
                dir.to_owned()
            } else if valid_id(&self.session) {
                match crate::settings::integrations::resolve_directory(
                    self,
                    &self.workspace,
                    Some(&self.session),
                )
                .await
                {
                    Ok(dir) if valid_dir(&dir) => dir,
                    _ => match fallback_directory.filter(|d| valid_dir(d)) {
                        Some(dir) => dir.to_owned(),
                        None => return BackgroundShellsListOutcome::Failed,
                    },
                }
            } else if let Some(dir) = fallback_directory.filter(|d| valid_dir(d)) {
                dir.to_owned()
            } else {
                match crate::settings::integrations::resolve_directory(self, &self.workspace, None)
                    .await
                {
                    Ok(dir) if valid_dir(&dir) => dir,
                    _ => return BackgroundShellsListOutcome::Failed,
                }
            };

        let url = format!(
            "{}api/workspaces/{}/background-shells",
            self.base, self.workspace
        );
        let Ok(response) = with_timeout(
            self.client
                .get(url)
                .query(&[("directory", directory.as_str())]),
        )
        .send()
        .await
        else {
            return BackgroundShellsListOutcome::Failed;
        };
        let status = response.status().as_u16();
        if matches!(status, 404 | 405 | 501) {
            return BackgroundShellsListOutcome::Unsupported;
        }
        if !response.status().is_success() {
            return BackgroundShellsListOutcome::Failed;
        }
        let Ok(body) = read_json_limited(response, SHELL_LIST_BYTES).await else {
            return BackgroundShellsListOutcome::Failed;
        };
        let resolved_dir = body["location"]["directory"]
            .as_str()
            .filter(|d| valid_dir(d))
            .unwrap_or(directory.as_str())
            .to_owned();
        let Some(items) = body["data"].as_array().or_else(|| body.as_array()) else {
            return BackgroundShellsListOutcome::Failed;
        };
        if items.len() > MAX_SHELLS {
            return BackgroundShellsListOutcome::Failed;
        }
        let mut shells = Vec::with_capacity(items.len());
        let mut seen = std::collections::HashSet::with_capacity(items.len());
        for row in items {
            if let Some(shell) = parse_shell(row)
                && seen.insert(shell.id.clone())
            {
                shells.push(shell);
            }
        }
        BackgroundShellsListOutcome::Ok {
            directory: resolved_dir,
            shells,
        }
    }

    /// Reads incremental output for a workspace-owned background shell starting at `cursor`.
    pub async fn background_shell_output(
        &self,
        directory: &str,
        shell_id: &str,
        cursor: u64,
        limit: Option<usize>,
    ) -> Result<ShellOutput> {
        if !valid_id(&self.workspace)
            || directory.trim().is_empty()
            || directory.contains('\0')
            || !valid_id(shell_id)
        {
            return Err("invalid background shell output request".into());
        }
        let effective_limit = limit
            .unwrap_or(DEFAULT_OUTPUT_LIMIT)
            .clamp(1, DEFAULT_OUTPUT_LIMIT);
        let cursor_str = cursor.to_string();
        let limit_str = effective_limit.to_string();
        let response = with_timeout(
            self.client
                .get(self.shell_api_url(&format!("shell/{shell_id}/output")))
                .query(&[
                    ("location[directory]", directory),
                    ("cursor", cursor_str.as_str()),
                    ("limit", limit_str.as_str()),
                ]),
        )
        .send()
        .await?
        .error_for_status()?;
        let body = read_json_limited(response, SHELL_OUTPUT_BYTES).await?;
        let data = if body["data"].is_object() {
            &body["data"]
        } else {
            &body
        };
        let output = data["output"]
            .as_str()
            .ok_or("unexpected shell output response")?
            .to_owned();
        let next_cursor = data["cursor"]
            .as_u64()
            .ok_or("unexpected shell output cursor")?;
        let size = data["size"].as_u64().unwrap_or(next_cursor);
        let truncated = data["truncated"].as_bool().unwrap_or(false);
        Ok(ShellOutput {
            output,
            cursor: next_cursor,
            size,
            truncated,
        })
    }

    /// Terminates / removes a workspace-owned background shell (`DELETE /api/shell/:id`).
    pub async fn terminate_background_shell(&self, directory: &str, shell_id: &str) -> Result<()> {
        if !valid_id(&self.workspace)
            || directory.trim().is_empty()
            || directory.contains('\0')
            || !valid_id(shell_id)
        {
            return Err("invalid terminate background shell request".into());
        }
        let response = with_timeout(
            self.client
                .delete(self.shell_api_url(&format!("shell/{shell_id}")))
                .query(&[("location[directory]", directory)]),
        )
        .send()
        .await?
        .error_for_status()?;
        if response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err("invalid shell removal acknowledgement".into());
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::http::Http;
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn running_shell_inventory_accepts_a_broker_list_between_two_and_four_mib() {
        let rows: Vec<_> = (0..32)
            .map(|i| {
                json!({
                    "id":format!("sh_{i}"), "status":"running", "cwd":"/repo",
                    "command":"x".repeat(64 * 1024), "metadata":{"sessionID":"session"}
                })
            })
            .collect();
        let reply = json!({"location":{"directory":"/repo"}, "data":rows});
        let route = "GET /api/workspaces/workspace/background-shells?directory=%2Frepo HTTP/1.1";
        let result = crate::timeline::tests::http_probe(
            vec![(route, None, reply, false)],
            async |mut b, _| {
                b.session_directory = Some("/repo".into());
                b.load_background_shells(None).await
            },
        );
        assert!(
            matches!(result, BackgroundShellsListOutcome::Ok { shells, .. } if shells.len() == 32)
        );
    }

    #[test]
    fn list_output_and_terminate_follow_native_shell_contract() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_c = Arc::clone(&seen);
        let replies = vec![
            (
                "200 OK",
                json!({
                    "data": [
                        {
                            "id": "sh_1",
                            "command": "npm run dev",
                            "cwd": "/repo",
                            "shell": "/bin/bash",
                            "file": "/tmp/sh_1.log",
                            "status": "running",
                            "pid": 42,
                            "metadata": {"sessionID": "ses_1"},
                            "time": {"started": 100}
                        },
                        {
                            "id": "sh_2",
                            "command": "cargo test",
                            "cwd": "/repo",
                            "shell": "/bin/zsh",
                            "file": "/tmp/sh_2.log",
                            "status": "killed",
                            "exit": 137,
                            "signal": "SIGKILL",
                            "metadata": {},
                            "time": {"started": 101, "completed": 250}
                        }
                    ]
                })
                .to_string(),
            ),
            (
                "200 OK",
                json!({"data": {"output": "ready\n", "cursor": 6, "size": 6, "truncated": false}})
                    .to_string(),
            ),
            ("204 No Content", String::new()),
            ("307 Temporary Redirect", String::new()),
        ];
        let handle = thread::spawn(move || {
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let n = stream.read(&mut tmp).unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let req_line = String::from_utf8_lossy(&buf)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_owned();
                seen_c.lock().unwrap().push(req_line);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c1".into(),
            fresh_mode: false,
        };
        let list = block_on(backend.background_shells("/repo")).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "sh_1");
        assert_eq!(list[0].shell, "/bin/bash");
        assert_eq!(list[0].file, "/tmp/sh_1.log");
        assert_eq!(list[0].pid, Some(42));
        assert_eq!(list[0].metadata.get("sessionID"), Some(&json!("ses_1")));
        assert_eq!(list[0].exit_code, None);
        assert_eq!(list[0].completed_at, None);
        assert_eq!(list[1].id, "sh_2");
        assert_eq!(list[1].shell, "/bin/zsh");
        assert_eq!(list[1].file, "/tmp/sh_2.log");
        assert_eq!(list[1].exit_code, Some(137));
        assert_eq!(list[1].signal.as_deref(), Some("SIGKILL"));
        assert_eq!(list[1].started_at, Some(101));
        assert_eq!(list[1].completed_at, Some(250));

        // Unsafe shell IDs are rejected before any HTTP call.
        assert!(block_on(backend.background_shell_output("/repo", "sh_1?x=1", 0, None)).is_err());
        assert!(block_on(backend.terminate_background_shell("/repo", "../sh_1")).is_err());
        assert!(block_on(backend.terminate_background_shell("/repo", "sh_1#frag")).is_err());

        let out = block_on(backend.background_shell_output("/repo", "sh_1", 0, None)).unwrap();
        assert_eq!(out.output, "ready\n");
        assert_eq!(out.cursor, 6);

        block_on(backend.terminate_background_shell("/repo", "sh_1")).unwrap();
        let redirected = block_on(backend.terminate_background_shell("/repo", "sh_2"));
        handle.join().unwrap();

        let reqs = seen.lock().unwrap();
        assert!(reqs[0].starts_with("GET /api/workspaces/ws_1/background-shells?directory="));
        assert!(reqs[1].starts_with("GET /workspaces/ws_1/instance/api/shell/sh_1/output?"));
        assert!(reqs[1].contains("cursor=0"));
        assert!(reqs[2].starts_with("DELETE /workspaces/ws_1/instance/api/shell/sh_1?"));
        assert!(
            redirected.is_err(),
            "a redirect does not confirm shell removal"
        );
    }

    #[test]
    fn load_background_shells_distinguishes_unsupported_from_ok() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let replies = vec![
            ("404 Not Found", json!({"error": "Not found"}).to_string()),
            (
                "501 Not Implemented",
                json!({"error": "Unsupported"}).to_string(),
            ),
            (
                "200 OK",
                json!({
                    "location": {"directory": "/repo/real"},
                    "data": [{
                        "id": "sh_ok",
                        "command": "npm run dev",
                        "cwd": "/repo/real",
                        "shell": "/bin/bash",
                        "file": "/tmp/sh_ok.log",
                        "status": "running"
                    }]
                })
                .to_string(),
            ),
        ];
        let handle = thread::spawn(move || {
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let n = stream.read(&mut tmp).unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: String::new(),
            session_directory: Some("/repo".into()),
            client_id: "c1".into(),
            fresh_mode: false,
        };
        assert_eq!(
            block_on(backend.load_background_shells(None)),
            BackgroundShellsListOutcome::Unsupported
        );
        assert_eq!(
            block_on(backend.load_background_shells(None)),
            BackgroundShellsListOutcome::Unsupported
        );
        match block_on(backend.load_background_shells(None)) {
            BackgroundShellsListOutcome::Ok { directory, shells } => {
                assert_eq!(directory, "/repo/real");
                assert_eq!(shells.len(), 1);
                assert_eq!(shells[0].id, "sh_ok");
            }
            other => panic!("expected Ok outcome, got {other:?}"),
        }
        handle.join().unwrap();
    }
}
