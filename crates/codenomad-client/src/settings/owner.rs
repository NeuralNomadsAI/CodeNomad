use crate::{
    backend::{Backend, read_json},
    history::Result,
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Config,
    State,
    Server,
}

#[derive(Debug)]
pub enum PatchOutcome {
    Applied(Value),
    Rejected,
    Uncertain,
}

impl Owner {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Config => 0,
            Self::State => 1,
            Self::Server => 2,
        }
    }

    pub(super) fn url(self, backend: &Backend) -> String {
        let path = match self {
            Self::Config => "api/storage/config/ui",
            Self::State => "api/storage/state/ui",
            Self::Server => "api/storage/config/server",
        };
        format!("{}{path}", backend.base)
    }

    pub async fn read(self, backend: &Backend) -> Result<Value> {
        self.read_document(self.read_response(backend).await?).await
    }

    pub(super) async fn read_document(self, response: reqwest::Response) -> Result<Value> {
        let value = match self {
            // Match the Missions reader: saved briefs can exceed 2 MiB in UTF-8.
            Self::Config => crate::backend::read_json_limited(response, 4 * 1024 * 1024).await?,
            Self::State | Self::Server => read_json(response).await?,
        };
        self.validate(value)
    }

    pub(super) async fn read_response(self, backend: &Backend) -> Result<reqwest::Response> {
        let request = backend
            .client
            .get(self.url(backend))
            .query(&[("authoritative", "1")])
            .header(reqwest::header::CACHE_CONTROL, "no-store");
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        Ok(request.send().await?.error_for_status()?)
    }

    pub async fn patch(self, backend: &Backend, patch: &Value, atomic: bool) -> PatchOutcome {
        let mut request = backend.client.patch(self.url(backend)).json(patch);
        let atomic_query =
            atomic || (self == Self::Server && patch.get("secureEnvVarsMask").is_some());
        let stamp = atomic_query.then(|| backend.client.observed_capability_stamp());
        if atomic_query {
            request = request.query(&[("conditional", "atomic-v1")]);
        }
        let Ok(response) = request.send().await else {
            return PatchOutcome::Uncertain;
        };
        if let Some((generation, seq)) = stamp
            && response.status() == reqwest::StatusCode::BAD_REQUEST
        {
            backend.client.revoke_server_attestation_at(generation, seq);
            return PatchOutcome::Rejected;
        }
        let Ok(response) = response.error_for_status() else {
            return PatchOutcome::Uncertain;
        };
        match self.read_document(response).await {
            Ok(value) => PatchOutcome::Applied(value),
            Err(_) => PatchOutcome::Uncertain,
        }
    }

    pub(super) fn validate(self, value: Value) -> Result<Value> {
        let valid = value.as_object().is_some_and(|map| match self {
            Self::Config => map.get("settings").is_none_or(Value::is_object),
            Self::State | Self::Server => true,
        });
        if valid {
            Ok(value)
        } else {
            Err("Invalid preferences owner document".into())
        }
    }
}

/// Recompute the same local edits on fresh state only when the server refused a stale list.
/// Returning false from `merge` keeps the authoritative snapshot without sending a replacement.
pub async fn mutate_recent_folders(
    backend: &Backend,
    merge: impl Fn(&mut Vec<Value>) -> bool,
) -> PatchOutcome {
    const REVISION: &str = "x-codenomad-recent-folders-revision";
    let owner = Owner::State;
    for attempt in 0..3 {
        let Ok(read) = owner.read_response(backend).await else {
            return PatchOutcome::Uncertain;
        };
        if read.status() != reqwest::StatusCode::OK {
            return PatchOutcome::Uncertain;
        }
        let mut revisions = read.headers().get_all(REVISION).into_iter();
        let revision = revisions.next().cloned();
        if revisions.next().is_some() || (attempt > 0 && revision.is_none()) {
            return PatchOutcome::Rejected;
        }
        let Ok(mut state) = owner.read_document(read).await else {
            return PatchOutcome::Uncertain;
        };
        let mut rows = match state.get_mut("recentFolders") {
            Some(Value::Array(rows)) => std::mem::take(rows),
            None | Some(Value::Null) => Vec::new(),
            _ => return PatchOutcome::Rejected,
        };
        if !merge(&mut rows) {
            state["recentFolders"] = Value::Array(rows);
            return PatchOutcome::Applied(state);
        }
        let patch = serde_json::json!({"recentFolders": rows});
        let Some(revision) = revision else {
            return owner.patch(backend, &patch, false).await;
        };
        let request = backend
            .client
            .patch(owner.url(backend))
            .header(REVISION, revision);
        let Ok(response) = request.json(&patch).send().await else {
            return PatchOutcome::Uncertain;
        };
        if response.status() == reqwest::StatusCode::PRECONDITION_FAILED {
            continue;
        }
        if response.status() != reqwest::StatusCode::OK {
            return PatchOutcome::Uncertain;
        }
        return match owner.read_document(response).await {
            Ok(value) if value["recentFolders"].is_array() => PatchOutcome::Applied(value),
            _ => PatchOutcome::Uncertain,
        };
    }
    PatchOutcome::Rejected
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn config_owner_round_trips_transcript_custom_preset() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
        let custom = serde_json::json!({
            "showThinkingBlocks": true,
            "thinkingBlocksExpansion": "expanded",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "expanded",
                "tools": {
                    "bash": "collapsed",
                    "read": "hidden",
                    "other": "collapsed"
                }
            },
            "toolOutputExpansion": "collapsed",
            "diagnosticsExpansion": "hidden",
            "systemMessagesVisibility": "hidden",
            "toolGroupVisibility": "collapsed",
            "toolInputsVisibility": "hidden",
            "showUsageMetrics": false,
            "usageMetricsExpansion": "collapsed"
        });
        let doc = serde_json::json!({
            "settings": {
                "toolCallExpansionDefaults": { "preset": "balanced" },
                "transcriptCustomPreset": custom
            }
        });
        let server_doc = doc.clone();
        let server = tokio::spawn(async move {
            let mut seen_patch_body = None;
            for expected_method in ["PATCH", "GET"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                assert!(
                    headers.starts_with(expected_method),
                    "expected {expected_method}, got {headers}"
                );
                let content_len = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&chunk[..n]);
                }
                if expected_method == "PATCH" {
                    let body: Value =
                        serde_json::from_slice(&buf[header_end..header_end + content_len]).unwrap();
                    seen_patch_body = Some(body);
                }
                let payload = serde_json::to_string(&server_doc).unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
            seen_patch_body.unwrap()
        });
        let applied = match Owner::Config.patch(&backend, &doc, false).await {
            PatchOutcome::Applied(value) => value,
            other => panic!("expected Applied, got {other:?}"),
        };
        assert_eq!(applied, doc);
        let read_back = Owner::Config.read(&backend).await.unwrap();
        assert_eq!(read_back, doc);
        let sent_body = server.await.unwrap();
        assert_eq!(sent_body, doc);
    });
}
