use super::*;

#[test]
fn url_normalization_rejects_credentials_and_non_http_schemes() {
    assert_eq!(
        normalize_url("localhost:3000/app?q=1").unwrap(),
        "http://localhost:3000/app?q=1"
    );
    assert_eq!(
        normalize_url("127.0.0.1:8080").unwrap(),
        "http://127.0.0.1:8080/"
    );
    assert_eq!(
        normalize_url("staging.example.com/demo").unwrap(),
        "https://staging.example.com/demo"
    );
    assert_eq!(
        normalize_url("http://example.com").unwrap(),
        "http://example.com/"
    );
    for invalid in [
        "",
        "   ",
        "file:///C:/Windows/win.ini",
        "javascript:alert(1)",
        "data:text/html,<h1>x</h1>",
        "ftp://example.com",
        "https://user:pass@example.com/",
        "http://user@localhost:3000/",
    ] {
        assert!(
            normalize_url(invalid).is_err(),
            "must reject invalid url: {invalid}"
        );
    }
}

#[test]
fn visiting_the_next_url_as_a_new_branch_discards_later_pages() {
    let mut history = BrowserHistory::new("a");
    history.visit("b");
    history.visit("c");
    assert_eq!(history.back(), Some("b"));
    assert_eq!(history.back(), Some("a"));

    let mut traversal = history.clone();
    assert!(traversal.reconcile_native_traversal("b", true, true));
    assert_eq!(traversal.forward(), Some("c"));

    // The guest followed a new link to B, so the browser has no forward entry.
    if !history.reconcile_native_traversal("b", false, true) {
        history.visit("b");
    }
    assert_eq!(history.current(), Some("b"));
    assert_eq!(history.forward(), None);
}

#[test]
fn history_journal_navigates_and_truncates_forward_branch() {
    let mut history = BrowserHistory::new("http://localhost:3000/");
    assert!(!history.can_back());
    assert!(!history.can_forward());

    history.visit("http://localhost:3000/a");
    history.visit("http://localhost:3000/b");
    assert!(history.can_back());
    assert!(!history.can_forward());
    assert_eq!(history.back(), Some("http://localhost:3000/a"));
    assert!(history.can_forward());
    assert_eq!(history.forward(), Some("http://localhost:3000/b"));
    assert_eq!(history.back(), Some("http://localhost:3000/a"));

    history.visit("http://localhost:3000/c");
    assert!(!history.can_forward());
    assert_eq!(history.current(), Some("http://localhost:3000/c"));
}

#[test]
fn from_urls_filters_invalid_entries_and_bounds_window_around_index() {
    assert!(BrowserHistory::from_urls(Vec::new(), 0).is_none());
    assert!(
        BrowserHistory::from_urls(
            vec!["javascript:alert(1)".into(), "file:///etc/passwd".into()],
            0
        )
        .is_none()
    );

    let restored = BrowserHistory::from_urls(
        vec![
            "http://localhost:3000/a".into(),
            "javascript:alert(1)".into(),
            "http://localhost:3000/b".into(),
            "https://user:pass@example.com/secret".into(),
            "https://example.com/c".into(),
        ],
        2,
    )
    .unwrap();
    assert_eq!(
        restored.urls(),
        vec![
            "http://localhost:3000/a",
            "http://localhost:3000/b",
            "https://example.com/c",
        ]
    );
    assert_eq!(restored.index(), 1);
    assert_eq!(restored.current(), Some("http://localhost:3000/b"));
    assert!(restored.can_back());
    assert!(restored.can_forward());

    let many: Vec<String> = (0..100)
        .map(|i| format!("http://localhost:3000/page/{i}"))
        .collect();
    for target in [0, 50, 99] {
        let bounded = BrowserHistory::from_urls(many.clone(), target).unwrap();
        assert_eq!(bounded.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(
            bounded.current(),
            Some(format!("http://localhost:3000/page/{target}").as_str())
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn create_and_delete_preview_round_trip() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s1.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("POST /api/previews "));
            let body = r#"{"token":"tok-1","sessionId":"ses-1","targetUrl":"http://localhost:3000/","proxyUrl":"/previews/tok-1/","createdAt":"t"}"#;
            s1.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();

            let (mut s2, _) = listener.accept().await.unwrap();
            let n = s2.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("DELETE /api/previews/tok-1 "));
            s2.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });

        let backend =
            Backend::unauthenticated(&format!("http://127.0.0.1:{}/", addr.port())).unwrap();
        let created = create(&backend, "ses-1", "localhost:3000", false).await.unwrap();
        assert_eq!(created.token, "tok-1");
        assert_eq!(
            created.resolved_proxy_url(&backend.base),
            format!("http://127.0.0.1:{}/previews/tok-1/", addr.port())
        );
        delete(&backend, created.release_key()).await.unwrap();
        server.await.unwrap();
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_saved_server_preview_is_issued_and_released_as_a_host_capability() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let content = "http://cap-1.preview.localhost:4999/previews/tok-1/";
        let server = tokio::spawn(async move {
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s1.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            assert!(req.starts_with("post /api/backends/a/preview-capabilities "));
            assert!(req.contains(&format!(
                "x-codenomad-backend-authority: {}",
                "a".repeat(43)
            )));
            let body = format!(
                r#"{{"token":"tok-1","sessionId":"ses-1","targetUrl":"http://localhost:3000/","proxyUrl":"/previews/tok-1/","createdAt":"t","capability":"cap-1","contentUrl":"{content}"}}"#
            );
            s1.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();

            let (mut s2, _) = listener.accept().await.unwrap();
            let n = s2.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("DELETE /api/backends/a/preview-capabilities/cap-1 "));
            s2.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
        });

        let host =
            Backend::unauthenticated(&format!("http://127.0.0.1:{}/", addr.port())).unwrap();
        let base = format!("{}api/backends/a/", host.base);
        let proof = reqwest::header::HeaderValue::from_str(&"a".repeat(43)).unwrap();
        let backend = Backend {
            client: host.client.for_relay(base.clone(), proof, None),
            base,
            ..host
        };
        let created = create(&backend, "ses-1", "localhost:3000", false).await.unwrap();
        // The remote token still names the content path; the capability releases it.
        assert_eq!(created.token, "tok-1");
        assert_eq!(created.resolved_proxy_url(&backend.base), content);
        assert_eq!(created.release_key(), "cap-1");
        delete(&backend, created.release_key()).await.unwrap();
        server.await.unwrap();
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn previews_kept_off_by_the_server_read_apart_from_a_lost_one() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let host = Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap()))
            .unwrap();
        let base = format!("{}api/backends/a/", host.base);
        let proof = reqwest::header::HeaderValue::from_str(&"a".repeat(43)).unwrap();
        let backend = Backend {
            client: host.client.for_relay(base.clone(), proof, None),
            base,
            ..host
        };
        for (cause, expected) in [
            ("previews_off", PreviewError::Off),
            ("unreachable", PreviewError::RequestFailed(Some(404))),
        ] {
            let answer = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await.unwrap();
                let body = format!(r#"{{"error":"{cause}"}}"#);
                let head =
                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nConnection: close";
                let reply = format!("{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                socket.write_all(reply.as_bytes()).await.unwrap();
            };
            let (created, ()) = futures_lite::future::zip(
                create(&backend, "ses-1", "localhost:3000", false),
                answer,
            )
            .await;
            assert_eq!(created.unwrap_err(), expected);
        }
    });
}

#[test]
fn a_relayed_content_url_must_stay_inside_its_own_preview() {
    let base = "https://host.test/api/backends/a/";
    let answer = |content: &str| json!({"capability": "cap-1", "contentUrl": content});
    // A remote client receives a path on the host, named after the capability.
    assert_eq!(
        relay_content(base, &answer("/previews/cap-1/app"), "tok-1"),
        Some((
            "cap-1".into(),
            "https://host.test/previews/cap-1/app".into(),
            "cap-1".into()
        ))
    );
    for foreign in [
        "/previews/tok-1/",
        "/previews/cap-10/",
        "/api/auth/status",
        "http://cap-1.preview.localhost:4999/previews/other/",
        "https://cap-1.preview.localhost:4999/previews/tok-1/",
        "",
    ] {
        assert_eq!(
            relay_content(base, &answer(foreign), "tok-1"),
            None,
            "{foreign}"
        );
    }
}
