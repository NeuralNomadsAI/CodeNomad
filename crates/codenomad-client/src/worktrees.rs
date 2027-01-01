//! Linked worktree creation and removal API client (native and wasm32).
use crate::{
    backend::{Backend, read_json_limited},
    history::valid_id,
};
use futures_lite::StreamExt;
use reqwest::Url;
use serde_json::{Value, json};
use std::fmt;

const RESPONSE_LIMIT: usize = 64 * 1024;
const ERROR_LIMIT: usize = 16 * 1024;
const MUTATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedWorktree {
    pub slug: String,
    pub directory: String,
    pub branch: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeDeleteErrorKind {
    LocalChanges,
    InUse,
    NotFound,
    PermissionDenied,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeActionError {
    pub status: Option<u16>,
    pub code: Option<String>,
    pub message: String,
    pub unauthorized: bool,
}

impl WorktreeActionError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: None,
            code: Some("invalid_request".into()),
            message: message.into(),
            unauthorized: false,
        }
    }

    pub fn is_nested_folder_unavailable(&self) -> bool {
        self.code.as_deref() == Some("nested_folder_unavailable")
    }

    pub fn delete_kind(&self) -> WorktreeDeleteErrorKind {
        classify_delete_error(&self.message)
    }
}

impl fmt::Display for WorktreeActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WorktreeActionError {}

pub fn valid_new_worktree_slug(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed != "root"
        && !trimmed.starts_with('-')
        && trimmed.len() <= 120
        && !trimmed.chars().any(|ch| ch.is_control())
}

fn valid_route_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 256
        && slug != "."
        && slug != ".."
        && !slug
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
}

fn contains_ascii_ignore_case(haystack: &str, needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

pub fn classify_delete_error(message: &str) -> WorktreeDeleteErrorKind {
    if [
        b"modified or untracked files".as_slice(),
        b"contains modified",
        b"contains untracked",
        b"uncommitted changes",
        b"use --force to delete it",
    ]
    .into_iter()
    .any(|needle| contains_ascii_ignore_case(message, needle))
    {
        return WorktreeDeleteErrorKind::LocalChanges;
    }
    if [
        b"in use".as_slice(),
        b"resource busy",
        b"device or resource busy",
        b"ebusy",
        b"file is being used",
        b"process cannot access the file",
        b"directory not empty",
        b"running terminal",
        b"running persistent terminal",
        b"session still owns",
        b"open in another workspace",
        b"active sessions block",
        b"session request is in progress",
        b"worktree is locked",
    ]
    .into_iter()
    .any(|needle| contains_ascii_ignore_case(message, needle))
    {
        return WorktreeDeleteErrorKind::InUse;
    }
    if [b"not found".as_slice(), b"no such file", b"cannot find"]
        .into_iter()
        .any(|needle| contains_ascii_ignore_case(message, needle))
    {
        return WorktreeDeleteErrorKind::NotFound;
    }
    if [
        b"permission denied".as_slice(),
        b"access is denied",
        b"eperm",
    ]
    .into_iter()
    .any(|needle| contains_ascii_ignore_case(message, needle))
    {
        return WorktreeDeleteErrorKind::PermissionDenied;
    }
    WorktreeDeleteErrorKind::Unknown
}

pub fn sanitize_error_message(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let bytes = trimmed.as_bytes();
    let mut out: Option<String> = None;
    let mut seg_start = 0;
    let mut i = 0;
    while i < bytes.len() {
        // Redact Windows drive paths like `C:\...` or `D:/...`.
        // Safe to index byte-wise: every trigger and stop byte below is ASCII (< 0x80).
        if i + 2 < bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && matches!(bytes[i + 2], b'\\' | b'/')
        {
            let buf = out.get_or_insert_with(|| String::with_capacity(trimmed.len()));
            buf.push_str(&trimmed[seg_start..i]);
            buf.push_str("[path]");
            i += 3;
            while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n' | b'"' | b'\'') {
                i += 1;
            }
            seg_start = i;
            continue;
        }
        // Redact Unix/Windows user segments (`/Users/<name>`, `/home/<name>`, `\Users\<name>`, `Users/<name>`).
        let rest = &bytes[i..];
        let prefix_len = if rest.starts_with(b"/Users/") || rest.starts_with(b"\\Users\\") {
            Some(7)
        } else if rest.starts_with(b"/home/") || rest.starts_with(b"Users/") {
            Some(6)
        } else {
            None
        };
        if let Some(prefix_len) = prefix_len {
            let buf = out.get_or_insert_with(|| String::with_capacity(trimmed.len()));
            buf.push_str(&trimmed[seg_start..i + prefix_len]);
            buf.push_str("[user]");
            i += prefix_len;
            while i < bytes.len()
                && !matches!(bytes[i], b'/' | b'\\' | b'\r' | b'\n' | b'"' | b'\'')
            {
                i += 1;
            }
            seg_start = i;
            continue;
        }
        i += 1;
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&trimmed[seg_start..]);
            buf
        }
        None => trimmed.to_owned(),
    }
}

async fn read_error_body(response: reqwest::Response) -> WorktreeActionError {
    let status = response.status().as_u16();
    let unauthorized = status == 401;
    let fallback = response
        .status()
        .canonical_reason()
        .unwrap_or("Request failed")
        .to_owned();
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let Ok(chunk) = chunk else {
            break;
        };
        let take = ERROR_LIMIT.saturating_sub(bytes.len());
        bytes.extend_from_slice(&chunk[..chunk.len().min(take)]);
        if bytes.len() >= ERROR_LIMIT {
            break;
        }
    }
    let raw = String::from_utf8_lossy(&bytes).trim().to_owned();
    let (code, message) = if let Ok(value) = serde_json::from_str::<Value>(&raw) {
        let code = value
            .get("code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let message = value
            .get("error")
            .or_else(|| value.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| if raw.is_empty() { fallback } else { raw });
        (code, message)
    } else {
        (None, if raw.is_empty() { fallback } else { raw })
    };
    WorktreeActionError {
        status: Some(status),
        code,
        message,
        unauthorized,
    }
}

impl Backend {
    fn worktrees_route(&self, extra: &[&str]) -> Result<Url, WorktreeActionError> {
        if !valid_id(&self.workspace) {
            return Err(WorktreeActionError::invalid("Invalid workspace identifier"));
        }
        let mut url = Url::parse(&self.base)
            .map_err(|_| WorktreeActionError::invalid("Invalid server URL"))?;
        url.path_segments_mut()
            .map_err(|_| WorktreeActionError::invalid("Invalid server URL"))?
            .pop_if_empty()
            .extend(["api", "workspaces", &self.workspace, "worktrees"])
            .extend(extra.iter().copied());
        Ok(url)
    }

    pub async fn create_worktree(
        &self,
        slug: &str,
        from_slug: &str,
    ) -> Result<CreatedWorktree, WorktreeActionError> {
        let trimmed = slug.trim();
        if !valid_new_worktree_slug(trimmed) {
            return Err(WorktreeActionError::invalid("Invalid worktree name"));
        }
        let source = from_slug.trim();
        let source = if source.is_empty() { "root" } else { source };
        if !valid_route_slug(source) {
            return Err(WorktreeActionError::invalid("Invalid source worktree"));
        }
        let url = self.worktrees_route(&[])?;
        let response = self
            .client
            .post(url)
            .timeout(MUTATION_TIMEOUT)
            .json(&json!({ "slug": trimmed, "fromSlug": source }))
            .send()
            .await
            .map_err(|err| WorktreeActionError {
                status: None,
                code: None,
                message: err.to_string(),
                unauthorized: false,
            })?;
        if !response.status().is_success() {
            return Err(read_error_body(response).await);
        }
        let value = read_json_limited(response, RESPONSE_LIMIT)
            .await
            .map_err(|err| WorktreeActionError {
                status: None,
                code: None,
                message: err.to_string(),
                unauthorized: false,
            })?;
        let created_slug = value
            .get("slug")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| WorktreeActionError::invalid("Missing created worktree slug"))?
            .to_owned();
        let directory = value
            .get("directory")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| WorktreeActionError::invalid("Missing created worktree directory"))?
            .to_owned();
        let branch = value
            .get("branch")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(CreatedWorktree {
            slug: created_slug,
            directory,
            branch,
        })
    }

    pub async fn delete_worktree(
        &self,
        slug: &str,
        force: bool,
    ) -> Result<(), WorktreeActionError> {
        let trimmed = slug.trim();
        if trimmed == "root" || !valid_route_slug(trimmed) {
            return Err(WorktreeActionError::invalid("Invalid worktree slug"));
        }
        let mut url = self.worktrees_route(&[trimmed])?;
        if force {
            url.query_pairs_mut().append_pair("force", "true");
        }
        let response = self
            .client
            .delete(url)
            .timeout(MUTATION_TIMEOUT)
            .send()
            .await
            .map_err(|err| WorktreeActionError {
                status: None,
                code: None,
                message: err.to_string(),
                unauthorized: false,
            })?;
        if !response.status().is_success() {
            return Err(read_error_body(response).await);
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(status: &str, body: &str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}/", listener.local_addr().unwrap());
        let status = status.to_owned();
        let body = body.to_owned();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            req
        });
        (addr, handle)
    }

    fn test_backend(base: &str) -> Backend {
        let mut backend = Backend::unauthenticated(base).unwrap();
        backend.workspace = "ws_1".into();
        backend
    }

    #[test]
    fn create_worktree_posts_slug_and_from_slug_and_parses_receipt() {
        let (base, handle) = serve_once(
            "201 Created",
            r#"{"slug":"feat-wt","directory":"/repo/.codenomad/worktrees/feat-wt","branch":"feat-wt"}"#,
        );
        let backend = test_backend(&base);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let created = rt
            .block_on(backend.create_worktree("feat-wt", "dev-wt"))
            .unwrap();
        let req = handle.join().unwrap();
        assert!(req.starts_with("POST /api/workspaces/ws_1/worktrees "));
        assert!(req.contains("\"slug\":\"feat-wt\""));
        assert!(req.contains("\"fromSlug\":\"dev-wt\""));
        assert_eq!(created.slug, "feat-wt");
        assert_eq!(created.directory, "/repo/.codenomad/worktrees/feat-wt");
        assert_eq!(created.branch.as_deref(), Some("feat-wt"));
    }

    #[test]
    fn create_worktree_extracts_nested_folder_unavailable_and_rejects_root() {
        let (base, handle) = serve_once(
            "409 Conflict",
            r#"{"code":"nested_folder_unavailable","error":"Nested folder missing"}"#,
        );
        let backend = test_backend(&base);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let err = rt
            .block_on(backend.create_worktree("feat-wt", "root"))
            .unwrap_err();
        let _ = handle.join();
        assert_eq!(err.status, Some(409));
        assert!(err.is_nested_folder_unavailable());
        assert_eq!(err.message, "Nested folder missing");

        let root_err = rt
            .block_on(backend.create_worktree("root", "root"))
            .unwrap_err();
        assert_eq!(root_err.code.as_deref(), Some("invalid_request"));
    }

    #[test]
    fn delete_worktree_respects_force_flag_and_classifies_errors() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let (base1, h1) = serve_once("204 No Content", "");
        let b1 = test_backend(&base1);
        rt.block_on(b1.delete_worktree("wt-1", false)).unwrap();
        let req1 = h1.join().unwrap();
        assert!(req1.starts_with("DELETE /api/workspaces/ws_1/worktrees/wt-1 "));
        assert!(!req1.contains("force="));

        let (base2, h2) = serve_once(
            "409 Conflict",
            r#"{"error":"D:\\CodeNomad\\wt-1 contains modified or untracked files, use --force to delete it"}"#,
        );
        let b2 = test_backend(&base2);
        let err = rt.block_on(b2.delete_worktree("wt-1", true)).unwrap_err();
        let req2 = h2.join().unwrap();
        assert!(req2.starts_with("DELETE /api/workspaces/ws_1/worktrees/wt-1?force=true "));
        assert_eq!(err.delete_kind(), WorktreeDeleteErrorKind::LocalChanges);
        assert!(sanitize_error_message(&err.message).contains("[path]"));
        assert_eq!(
            classify_delete_error("Worktree has uncommitted changes"),
            WorktreeDeleteErrorKind::LocalChanges
        );
        assert_eq!(
            sanitize_error_message(r"locked at \Users\alice\repo and Users/bob/work"),
            r"locked at \Users\[user]\repo and Users/[user]/work"
        );

        let root_err = rt.block_on(b2.delete_worktree("root", false)).unwrap_err();
        assert_eq!(root_err.code.as_deref(), Some("invalid_request"));
    }

    #[test]
    fn classify_delete_error_maps_server_in_use_refusals() {
        for message in [
            "A running terminal blocks deletion",
            "A running persistent terminal blocks deletion",
            "A session still owns the checkout",
            "Worktree is open in another workspace",
            "Active sessions block this operation",
            "A session request is in progress",
            "Worktree is locked or not removable",
        ] {
            assert_eq!(
                classify_delete_error(message),
                WorktreeDeleteErrorKind::InUse,
                "{message} must classify as InUse"
            );
        }
    }
}

#[cfg(test)]
mod sanitize_and_classify_tests {
    use super::{WorktreeDeleteErrorKind, classify_delete_error, sanitize_error_message};

    #[test]
    fn classify_delete_error_matches_mixed_case_with_non_ascii_context() {
        for (message, expected) in [
            (
                "érreur: Contains UNCOMMITTED CHANGES — impossible",
                WorktreeDeleteErrorKind::LocalChanges,
            ),
            ("⚠ RESOURCE BUSY (é€😀)", WorktreeDeleteErrorKind::InUse),
            ("Dossier « NOT FOUND » é", WorktreeDeleteErrorKind::NotFound),
            (
                "échec: ACCESS IS DENIED!",
                WorktreeDeleteErrorKind::PermissionDenied,
            ),
            ("erreur inconnue é€😀", WorktreeDeleteErrorKind::Unknown),
        ] {
            assert_eq!(classify_delete_error(message), expected, "{message}");
        }
    }

    #[test]
    fn sanitize_error_message_redacts_paths_and_users_across_utf8_boundaries() {
        assert_eq!(sanitize_error_message(""), "");
        assert_eq!(sanitize_error_message("   \t\n  "), "");
        assert_eq!(sanitize_error_message("  erreur é€😀  "), "erreur é€😀");
        assert_eq!(
            sanitize_error_message("éC:\\Users\\pascäl\\repo\nok"),
            "é[path]\nok"
        );
        assert_eq!(
            sanitize_error_message("open \"d:/projets/é/app\" failed"),
            "open \"[path]\" failed"
        );
        assert_eq!(
            sanitize_error_message("path 'C:\\Users\\alice\\repo'\r\nnext"),
            "path '[path]'\r\nnext"
        );
        assert_eq!(
            sanitize_error_message("/Users/pascäl/repo"),
            "/Users/[user]/repo"
        );
        assert_eq!(sanitize_error_message("at /home/"), "at /home/[user]");
        assert_eq!(
            sanitize_error_message(r"locked at \Users\alice\repo and Users/bob/work"),
            r"locked at \Users\[user]\repo and Users/[user]/work"
        );
        assert_eq!(
            sanitize_error_message(r"C:\Users\alice and /home/bób/repo"),
            "[path]"
        );
        assert_eq!(
            sanitize_error_message("C:\\Users\\alice\n/home/bób/repo"),
            "[path]\n/home/[user]/repo"
        );
    }
}
