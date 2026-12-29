use super::*;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn markdown_page_preserves_surrogate_pairs_and_fenced_blocks() {
    // Surrogate pair straddling a 3-unit page boundary: "ab😀cd" -> page 0 = "ab", page 1 = "😀cd"
    let text = "ab😀cd";
    let p0 = markdown_page(text, 0, 3).unwrap();
    let p1 = markdown_page(text, 1, 3).unwrap();
    assert_eq!(p0.source_text, "ab");
    assert_eq!(p1.source_text, "😀cd");
    assert_eq!(format!("{}{}", p0.source_text, p1.source_text), text);

    // Fenced code block spanning two pages receives synthetic continuation fences.
    let fenced = "```rust\nlet a = 1;\nlet b = 2;\n```\n";
    let first = markdown_page(fenced, 0, 19).unwrap();
    assert_eq!(first.source_text, "```rust\nlet a = 1;\n");
    assert_eq!(
        first.markdown_text.as_deref(),
        Some("```rust\nlet a = 1;\n```\n")
    );
    let second = markdown_page(fenced, 1, 19).unwrap();
    assert_eq!(second.source_text, "let b = 2;\n```\n");
    assert_eq!(
        second.markdown_text.as_deref(),
        Some("```rust\nlet b = 2;\n```\n")
    );

    // Cutting inside a fence opener falls back to literal source (`markdown_text: None`).
    let cut_opener = markdown_page("```rust\nbody\n```\n", 0, 4).unwrap();
    assert_eq!(cut_opener.source_text, "```r");
    assert!(cut_opener.markdown_text.is_none());
}

#[test]
fn a_text_is_read_whole_and_structured_fields_keep_the_server_json() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let replies = [
                (200, json!({"revision": 4, "content": "Line\nbreak"}).to_string()),
                (200, r#"{"revision":4,"content":{"b":1,"a":2}}"#.to_owned()),
                (404, json!({"error": "Mission text not found"}).to_string()),
                (401, json!({"error": "unauthorized"}).to_string()),
            ];
            let mut seen = Vec::new();
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                seen.push(request.lines().next().unwrap_or_default().to_owned());
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
            seen
        });
        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "ws_1".into();
        let text = |text: &str| ContentOutcome::Text {
            revision: 4,
            text: text.into(),
        };
        for (selector, expected) in [
            (ContentSelector::mission("objective"), text("Line\nbreak")),
            (
                ContentSelector::report("att 1", "artifact"),
                text(r#"{"b":1,"a":2}"#),
            ),
            (ContentSelector::task("Not A Key", "brief"), ContentOutcome::Missing),
            (ContentSelector::mission("notes"), ContentOutcome::AuthExpired),
        ] {
            let read = backend.mission_text("msn_1", &selector).await.unwrap();
            assert_eq!(read, expected);
        }
        let seen = server.await.unwrap();
        let path = "GET /api/workspaces/ws_1/missions/v3/msn_1/text?field=";
        assert!(seen[0].starts_with(&format!("{path}objective ")));
        assert!(seen[1].starts_with(&format!("{path}artifact&result=att+1 ")));
        assert!(seen[2].starts_with(&format!("{path}brief&step=Not+A+Key ")));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn step_and_report_assignment_and_brief_reads_decode_text_or_missing() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let replies = [
                (
                    200,
                    json!({"revision": 5, "content": "Frozen prompt"}).to_string(),
                ),
                (
                    200,
                    json!({"revision": 5, "content": "Historic brief"}).to_string(),
                ),
                (
                    200,
                    json!({"revision": 5, "content": "Historic prompt"}).to_string(),
                ),
                (404, json!({"error": "Mission text not found"}).to_string()),
            ];
            let mut seen = Vec::new();
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                seen.push(request.lines().next().unwrap_or_default().to_owned());
                let response = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
            seen
        });
        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "ws_1".into();
        let text = |value: &str| ContentOutcome::Text {
            revision: 5,
            text: value.into(),
        };
        for (selector, expected) in [
            (
                ContentSelector::task("step-1", "assignment"),
                text("Frozen prompt"),
            ),
            (
                ContentSelector::report("att_1", "brief"),
                text("Historic brief"),
            ),
            (
                ContentSelector::report("att_1", "assignment"),
                text("Historic prompt"),
            ),
            (
                ContentSelector::report("att_old", "assignment"),
                ContentOutcome::Missing,
            ),
        ] {
            let read = backend.mission_text("msn_1", &selector).await.unwrap();
            assert_eq!(read, expected);
        }
        let seen = server.await.unwrap();
        let path = "GET /api/workspaces/ws_1/missions/v3/msn_1/text?field=";
        assert!(seen[0].starts_with(&format!("{path}assignment&step=step-1 ")));
        assert!(seen[1].starts_with(&format!("{path}brief&result=att_1 ")));
        assert!(seen[2].starts_with(&format!("{path}assignment&result=att_1 ")));
        assert!(seen[3].starts_with(&format!("{path}assignment&result=att_old ")));
    });
}

#[test]
fn saved_state_names_stay_stable() {
    // Node's `crypto.createHash('sha256').update(s, 'utf16le').digest('base64url')`, over 2 KiB.
    let long_surrogates = format!("{}-end", "🦀".repeat(700));
    assert_eq!(
        content_digest(&long_surrogates),
        "GA9Y_oAEMaUcQxTm5cnPtvz0XB6HA-ZxAhT2qaBNhTQ"
    );
}
