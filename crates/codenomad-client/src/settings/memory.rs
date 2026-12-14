use crate::{
    backend::{Backend, read_json_limited},
    history::Result,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

pub fn timestamp(value: &str) -> Option<i64> {
    // Fractional seconds can extend up to the memory file's size limit.
    if value.len() > 16_384 {
        return None;
    }
    let time =
        time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()?;
    (time.unix_timestamp_nanos() / 1_000_000).try_into().ok()
}

pub fn valid_title(title: &str) -> bool {
    title.chars().count() <= 60
        && title.chars().any(|c| {
            !matches!(c,
            '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
        })
        && !title
            .chars()
            .any(|c| matches!(c, '\0'..='\u{1f}' | '\u{7f}'))
}

pub async fn enabled(backend: &Backend) -> Result<bool> {
    let url = format!("{}api/memory/settings", backend.base);
    let response = backend
        .client
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?;
    decode(read_json_limited(response, 4096).await?)
}

pub async fn set_enabled(backend: &Backend, enabled: bool) -> Result<bool> {
    let url = format!("{}api/memory/settings", backend.base);
    let response = backend
        .client
        .put(url)
        .timeout(Duration::from_secs(40))
        .json(&json!({"enabled":enabled}))
        .send()
        .await?
        .error_for_status()?;
    decode(read_json_limited(response, 4096).await?)
}

fn decode(value: Value) -> Result<bool> {
    value["enabled"]
        .as_bool()
        .ok_or_else(|| "Invalid memory preference".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project,
}

impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }

    pub fn limit(self) -> usize {
        match self {
            Self::Global => 60,
            Self::Project => 200,
        }
    }
}

#[derive(Clone, Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub text: String,
    #[serde(rename = "createdAt")]
    pub created: String,
    #[serde(rename = "updatedAt")]
    pub updated: String,
    pub revision: String,
    pub flagged: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Fact,
    Preference,
    Reference,
}

impl Kind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Reference => "reference",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    pub entries: Vec<Entry>,
    pub scope_key: String,
    pub observed_at: String,
    #[serde(default)]
    pub cleanup_writable: bool,
    pub cleanup_directory: Option<String>,
}

pub async fn list(
    backend: &Backend,
    scope: Scope,
    project: Option<(&str, Option<&str>)>,
) -> Result<List> {
    let directory = match project {
        Some((workspace, Some(session))) => {
            match super::session_directory(backend, workspace, session).await {
                Ok(directory) => Some(directory),
                Err(_) if scope == Scope::Global => return list_at(backend, scope, None).await,
                Err(error) => return Err(error),
            }
        }
        _ => None,
    };
    list_at(
        backend,
        scope,
        project.map(|(workspace, _)| (workspace, directory.as_deref())),
    )
    .await
}

pub async fn list_at(
    backend: &Backend,
    scope: Scope,
    context: Option<(&str, Option<&str>)>,
) -> Result<List> {
    let mut list = decode_list(
        scope,
        operation(backend, scope, context, json!({"action":"list"})).await?,
    )?;
    if context.is_none() {
        list.cleanup_directory = None;
    }
    Ok(list)
}

fn valid_scope_key(scope: Scope, key: &str) -> bool {
    match scope {
        Scope::Global => key == "global",
        Scope::Project => {
            key.len() == 64 && key.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
        }
    }
}

fn decode_list(scope: Scope, value: Value) -> Result<List> {
    let list: List = serde_json::from_value(value)?;
    let mut ids = std::collections::HashSet::new();
    if !valid_scope_key(scope, &list.scope_key)
        || timestamp(&list.observed_at).is_none()
        || list
            .cleanup_directory
            .as_deref()
            .is_some_and(|directory| !crate::absolute_server_path(directory))
        || !list.entries.iter().all(|entry| {
            !entry.id.is_empty()
                && entry.id.len() <= 128
                && ids.insert(&entry.id)
                && valid_title(&entry.title)
                && entry.text.chars().count() <= 2000
                && entry.revision.len() == 64
                && entry.revision.bytes().all(|b| b.is_ascii_hexdigit())
                && timestamp(&entry.created).is_some()
                && timestamp(&entry.updated).is_some()
        })
    {
        return Err("Invalid memory review".into());
    }
    Ok(list)
}

#[derive(Debug)]
pub struct Refused(pub &'static str);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Refused {}

pub async fn operation(
    backend: &Backend,
    scope: Scope,
    context: Option<(&str, Option<&str>)>,
    mut input: Value,
) -> Result<Value> {
    input["scope"] = json!(scope.key());
    let mut request = json!({"operation":input});
    if let Some((workspace, directory)) = context {
        if !crate::history::valid_id(workspace)
            || directory.is_some_and(|path| !crate::absolute_server_path(path))
        {
            return Err("Invalid memory Location".into());
        }
        request["context"] = json!({"workspaceId":workspace});
        if let Some(directory) = directory {
            request["context"]["directory"] = json!(directory);
        }
    } else if scope == Scope::Project {
        return Err("Missing project memory context".into());
    }
    let response = backend
        .client
        .post(format!("{}api/memory", backend.base))
        .timeout(Duration::from_secs(40))
        .json(&request)
        .send()
        .await?;
    let ok = response.status().is_success();
    let value = read_json_limited(response, if ok { 8 * 1024 * 1024 } else { 128 * 1024 }).await?;
    if !ok {
        let label = match value["code"].as_str() {
            Some("conflict") => "settings.memory.error.conflict",
            Some("disabled") => "settings.memory.error.disabled",
            Some("full") => "settings.memory.error.full",
            Some("invalid") => "settings.memory.error.invalid",
            Some("unreadable") => "settings.memory.error.unreadable",
            Some("git_unavailable") => "settings.memory.error.git_unavailable",
            Some("malformed") => "settings.memory.error.malformed",
            _ => "settings.memory.error.unavailable",
        };
        return Err(Refused(label).into());
    }
    Ok(value)
}

pub async fn create_cleanup_session(
    backend: &Backend,
    workspace: &str,
    directory: &str,
    title: &str,
) -> Result<Backend> {
    if !crate::history::valid_id(workspace) || !crate::absolute_server_path(directory) {
        return Err("Invalid cleanup Location".into());
    }
    let response = backend
        .client
        .post(format!(
            "{}workspaces/{workspace}/instance/api/session",
            backend.base
        ))
        .json(&json!({"title":title,"location":{"directory":directory}}))
        .send()
        .await?
        .error_for_status()?;
    let value = read_json_limited(response, 65536).await?;
    let session = &value["data"];
    let id = session["id"]
        .as_str()
        .filter(|id| crate::history::valid_id(id))
        .ok_or("Invalid cleanup session identity")?;
    if session["location"].get("workspaceID").is_some()
        || !session["location"]["directory"]
            .as_str()
            .is_some_and(|actual| crate::same_server_path(actual, directory))
    {
        return Err("Cleanup Location changed".into());
    }
    let mut created = backend.clone();
    created.workspace = workspace.into();
    created.session = id.into();
    created.fresh_mode = false;
    Ok(created)
}

#[cfg(test)]
#[test]
fn audit_prefs_memory_server_valid_fractional_timestamp_keeps_scope_readable() {
    let created = "2026-01-01T00:00:00.1234567890123456+00:00";
    let updated = "2026-01-01T00:00:01Z";
    let list = decode_list(
        Scope::Global,
        json!({
            "scopeKey":"global","observedAt":updated,"entries":[{
                "id":"entry","title":"Title","type":"fact","text":"Body",
                "createdAt":created,"updatedAt":updated,"revision":"a".repeat(64),"flagged":false
            }]
        }),
    )
    .unwrap();
    assert_eq!(list.entries[0].created, created);
}

#[cfg(test)]
#[test]
fn memory_titles_follow_the_server_control_and_whitespace_contract() {
    assert!(valid_title("Before\u{85}after"));
    assert!(valid_title("\u{85}"));
    assert!(!valid_title("\u{feff}\u{a0}"));
    assert!(!valid_title("Before\nafter"));
    let date = "2026-01-01T00:00:00.000Z";
    let list = decode_list(
        Scope::Global,
        json!({
            "scopeKey":"global","observedAt":date,"entries":[{
                "id":"fixture","title":"Before\u{85}after","type":"fact","text":"fixture",
                "createdAt":date,"updatedAt":date,"revision":"a".repeat(64),"flagged":false
            }]
        }),
    )
    .unwrap();
    assert_eq!(list.entries[0].title, "Before\u{85}after");
}

#[cfg(test)]
#[test]
fn memory_setting_requires_an_explicit_boolean() {
    assert!(!decode(json!({"enabled":false})).unwrap());
    assert!(decode(json!({"enabled":true})).unwrap());
    for invalid in [
        json!({}),
        json!(true),
        json!({"enabled":"true"}),
        json!({"enabled":null}),
    ] {
        assert!(decode(invalid).is_err());
    }
}

#[cfg(test)]
#[test]
fn decode_list_accepts_over_capacity_scopes_so_users_can_review_and_prune_them() {
    let date = "2026-01-01T00:00:00.000Z";
    let entries: Vec<Value> = (0..61)
        .map(|i| {
            json!({
                "id": format!("entry-{i}"),
                "title": format!("Title {i}"),
                "type": "fact",
                "text": "Stored note",
                "createdAt": date,
                "updatedAt": date,
                "revision": "a".repeat(64),
                "flagged": false
            })
        })
        .collect();
    let list = decode_list(
        Scope::Global,
        json!({
            "scopeKey": "global",
            "observedAt": date,
            "entries": entries
        }),
    )
    .expect("over-capacity global scope must remain reviewable");
    assert_eq!(list.entries.len(), 61);
    let duplicate = json!({
        "scopeKey": "global",
        "observedAt": date,
        "entries": [
            {"id":"dup","title":"A","type":"fact","text":"x","createdAt":date,"updatedAt":date,"revision":"a".repeat(64),"flagged":false},
            {"id":"dup","title":"B","type":"fact","text":"y","createdAt":date,"updatedAt":date,"revision":"b".repeat(64),"flagged":false}
        ]
    });
    assert!(decode_list(Scope::Global, duplicate).is_err());
    for (scope, bad_key) in [
        (Scope::Global, "a".repeat(64)),
        (Scope::Project, "global".into()),
        (Scope::Project, "not-a-hex-namespace".into()),
        (Scope::Project, "A".repeat(64)),
    ] {
        assert!(
            decode_list(
                scope,
                json!({"scopeKey": bad_key, "observedAt": date, "entries": []}),
            )
            .is_err(),
            "mismatched scopeKey must be rejected for {scope:?}"
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn operation_decodes_full_error_with_200_titles_and_large_project_lists() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let serve_once = |status: &'static str, body: String| async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let task = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break req.len();
                    }
                    req.extend_from_slice(&buf[..n]);
                    if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&req[..header_end]);
                let content_len: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                let mut remaining = content_len.saturating_sub(req.len() - header_end);
                while remaining > 0 {
                    let n = stream.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    remaining = remaining.saturating_sub(n);
                }
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
            (
                Backend::unauthenticated(&format!("http://{addr}/")).unwrap(),
                task,
            )
        };

        // 1. 409 full error carrying 200 titles (> 4 KiB) must decode as Refused("settings.memory.error.full").
        let titles: Vec<String> = (0..200)
            .map(|i| format!("Project memory entry title number {i:03} with detail"))
            .collect();
        let full_body = json!({
            "code": "full",
            "error": "Memory is full. Merge or delete entries before retrying.",
            "titles": titles
        })
        .to_string();
        assert!(full_body.len() > 4096);
        let (backend, task) = serve_once("409 Conflict", full_body).await;
        let err = operation(&backend, Scope::Global, None, json!({"action": "list"}))
            .await
            .unwrap_err();
        task.await.unwrap();
        let refused = err
            .downcast_ref::<Refused>()
            .expect("full error with 200 titles must decode as Refused");
        assert_eq!(refused.0, "settings.memory.error.full");

        // 2. Over-capacity project list with multi-byte 2000-code-point texts (> 2 MiB JSON) must decode.
        let date = "2026-01-01T00:00:00.000Z";
        let text_2000 = "\u{1f600}".repeat(2000);
        let entries: Vec<Value> = (0..270)
            .map(|i| {
                json!({
                    "id": format!("proj-{i}"),
                    "title": format!("Entry {i}"),
                    "type": "fact",
                    "text": text_2000,
                    "createdAt": date,
                    "updatedAt": date,
                    "revision": "b".repeat(64),
                    "flagged": false
                })
            })
            .collect();
        let list_body = json!({
            "scopeKey": "a".repeat(64),
            "observedAt": date,
            "entries": entries
        })
        .to_string();
        assert!(list_body.len() > 2 * 1024 * 1024);
        let (backend, task) = serve_once("200 OK", list_body).await;
        let list = list_at(&backend, Scope::Project, Some(("ws1", None)))
            .await
            .expect("over-capacity project list over 2 MiB must decode");
        task.await.unwrap();
        assert_eq!(list.entries.len(), 270);

        // 3. Responses exceeding the 128 KiB error cap or 8 MiB success cap must still be rejected.
        let oversized_err = format!(r#"{{"code":"full","padding":"{}"}}"#, "x".repeat(128 * 1024));
        assert!(oversized_err.len() > 128 * 1024);
        let (backend, task) = serve_once("409 Conflict", oversized_err).await;
        let err = operation(&backend, Scope::Global, None, json!({"action": "list"}))
            .await
            .unwrap_err();
        task.await.unwrap();
        assert!(err.is::<crate::backend::OversizedResponse>());

        let oversized_ok = format!(r#"{{"padding":"{}"}}"#, "x".repeat(8 * 1024 * 1024));
        assert!(oversized_ok.len() > 8 * 1024 * 1024);
        let (backend, task) = serve_once("200 OK", oversized_ok).await;
        let err = operation(&backend, Scope::Global, None, json!({"action": "list"}))
            .await
            .unwrap_err();
        task.await.unwrap();
        assert!(err.is::<crate::backend::OversizedResponse>());
    });
}
