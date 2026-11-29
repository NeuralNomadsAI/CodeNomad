use crate::{
    backend::Backend,
    history::{Result, valid_id},
};
use futures_lite::StreamExt;
use std::sync::Arc;

// Matches server-rs `session-media` image pool bound (8 MiB base64 URI -> 6 MiB raw bytes).
const DEFERRED_IMAGE_MAX_BYTES: usize = 6 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct DeferredPicture(Arc<str>);

impl DeferredPicture {
    pub(super) fn parse(uri: &str, message: &str, part: usize, index: usize) -> Option<Self> {
        if uri.len() > 4096 || !valid_id(message) || part > 100_000 || index > 100_000 {
            return None;
        }
        let (workspace, rest) = uri
            .strip_prefix("/api/workspaces/")?
            .split_once("/session-media/")?;
        let (session, rest) = rest.split_once('/')?;
        let digest = rest.strip_prefix(&format!("{message}/{part}/{index}/"))?;
        (valid_id(workspace) && valid_id(session) && crate::content::attachment_digest(digest))
            .then(|| Self(uri.into()))
    }

    pub(super) fn path(&self) -> &str {
        &self.0
    }

    pub(super) async fn read(&self, backend: &Backend, mime: &str) -> Result<Vec<u8>> {
        if !valid_id(&backend.workspace)
            || !valid_id(&backend.session)
            || !self.0.starts_with(&format!(
                "/api/workspaces/{}/session-media/{}/",
                backend.workspace, backend.session
            ))
        {
            return Err("image belongs to another conversation".into());
        }
        let response = backend
            .client
            .get(format!("{}{}", backend.base, &self.0[1..]))
            .send()
            .await?
            .error_for_status()?;
        if response.status() != reqwest::StatusCode::OK
            || response
                .content_length()
                .is_some_and(|len| len > DEFERRED_IMAGE_MAX_BYTES as u64)
            || !response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| {
                    value.split(';').next().map(str::trim).is_some_and(|value| {
                        value.eq_ignore_ascii_case(mime) || icon(mime) && icon(value)
                    })
                })
        {
            return Err("unavailable deferred image".into());
        }
        let mut bytes = Vec::new();
        let mut chunks = response.bytes_stream();
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk?;
            if chunk.len() > DEFERRED_IMAGE_MAX_BYTES - bytes.len() {
                return Err("oversized deferred image".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

fn icon(mime: &str) -> bool {
    mime.eq_ignore_ascii_case("image/x-icon")
        || mime.eq_ignore_ascii_case("image/vnd.microsoft.icon")
}

#[test]
fn reference_matches_the_exact_native_slot_and_canonical_digest() {
    let uri = format!(
        "/api/workspaces/w/session-media/s/m/23/5/{}",
        "a".repeat(64)
    );
    assert!(DeferredPicture::parse(&uri, "m", 23, 5).is_some());
    assert!(DeferredPicture::parse(&uri, "wrong", 23, 5).is_none());
    assert!(DeferredPicture::parse(&uri, "m", 23, 4).is_none());
    assert!(DeferredPicture::parse(&uri.replace("/23/", "/023/"), "m", 23, 5).is_none());
    assert!(DeferredPicture::parse(&uri.replace("/w/", "/../"), "m", 23, 5).is_none());
    assert!(DeferredPicture::parse(&format!("{uri}?x"), "m", 23, 5).is_none());
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn history_window_requests_deferred_media_and_reads_tool_screenshot() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let png = STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC")
            .unwrap();
        let digest = "b".repeat(64);
        let media_path = format!("/api/workspaces/ws_5/session-media/ses_1/msg_1/0/1/{digest}");
        let expected_media = media_path.clone();
        let png_reply = png.clone();
        let server = tokio::spawn(async move {
            let mut saw_deferred_header = false;
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut req_line = String::new();
                reader.read_line(&mut req_line).await.unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line == "\r\n" || line == "\n" || line.is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if lower.starts_with("x-codenomad-media:")
                        && lower.trim_end().ends_with("deferred")
                    {
                        saw_deferred_header = true;
                    }
                    if let Some(len) = lower.strip_prefix("content-length:") {
                        content_len = len.trim().parse().unwrap_or(0);
                    }
                }
                if content_len > 0 {
                    let mut discard = vec![0u8; content_len];
                    reader.read_exact(&mut discard).await.unwrap();
                }
                let mut socket = reader.into_inner();
                if req_line.starts_with("POST /api/workspaces/ws_5/session-history/window ") {
                    let body = json!({
                        "status": "window",
                        "latest": true,
                        "older": null,
                        "newer": null,
                        "messages": [{
                            "id": "msg_1",
                            "type": "assistant",
                            "time": {"created": 1, "completed": 2},
                            "content": [{
                                "type": "tool",
                                "id": "call_shot",
                                "name": "codenomad_screenshot",
                                "state": {
                                    "status": "completed",
                                    "input": {},
                                    "content": [
                                        {"type": "text", "text": "Captured the connected CodeNomad build."},
                                        {"type": "file", "name": "codenomad.png", "mime": "image/png", "uri": expected_media}
                                    ]
                                }
                            }]
                        }]
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(resp.as_bytes()).await.unwrap();
                } else if req_line.starts_with(&format!("GET {expected_media} ")) {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png; charset=binary\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        png_reply.len()
                    );
                    socket.write_all(head.as_bytes()).await.unwrap();
                    socket.write_all(&png_reply).await.unwrap();
                } else {
                    panic!("unexpected request: {req_line}");
                }
            }
            assert!(saw_deferred_header, "Backend::page must send x-codenomad-media: deferred");
        });

        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "ws_5".into();
        backend.session = "ses_1".into();
        let page = backend.page(json!({"kind": "latest"})).await.unwrap();
        let crate::content::Part::Tool(tool) = &page.rows[0].parts[0] else {
            panic!("expected tool part");
        };
        assert_eq!(tool.pictures.len(), 1);
        assert_eq!(tool.pictures[0].name.as_deref(), Some("codenomad.png"));
        assert_eq!(tool.pictures[0].mime, "image/png");
        assert!(matches!(
            tool.pictures[0].source,
            crate::content::PictureSource::Deferred(_)
        ));
        let bytes = tool.pictures[0]
            .source
            .bytes(Some(&backend), &tool.pictures[0].mime)
            .await
            .unwrap();
        assert_eq!(bytes.as_slice(), png.as_slice());
        server.await.unwrap();
    });
}
