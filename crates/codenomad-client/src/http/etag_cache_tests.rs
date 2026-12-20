//! Unit and loopback integration tests for the native conditional-GET ETag catalog cache.
use super::{
    Http,
    etag_cache::{
        CachedResponse, EtagCache, MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_TOTAL_BYTES, cache_key,
        extract_etag, has_no_store, is_catalog_route,
    },
};
use hyper::body::Bytes;
use reqwest::{
    Method, Request, Url,
    header::{CACHE_CONTROL, ETAG, HeaderMap, HeaderValue},
};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn catalog_key(url: &str, dir: Option<&str>) -> super::etag_cache::CacheKey {
    let mut req = Request::new(Method::GET, Url::parse(url).unwrap());
    if let Some(dir) = dir {
        req.headers_mut()
            .insert("x-opencode-directory", HeaderValue::from_str(dir).unwrap());
    }
    cache_key(&req).expect("expected catalog cache key")
}

fn entry(etag: &str, body: Vec<u8>) -> CachedResponse {
    CachedResponse {
        etag: HeaderValue::from_str(etag).unwrap(),
        body: Bytes::from(body),
        content_type: Some(HeaderValue::from_static("application/json")),
        cache_control: None,
        vary: None,
    }
}

#[test]
fn catalog_route_matcher_accepts_only_the_eight_catalog_routes() {
    for suffix in [
        "/api/config",
        "/api/config/",
        "/api/config/shell",
        "/api/model",
        "/api/provider",
        "/api/agent",
        "/api/skill",
        "/api/project",
        "/api/location",
    ] {
        assert!(
            is_catalog_route(suffix),
            "direct route {suffix} should match"
        );
        let proxied = format!("/workspaces/ws_1/instance{suffix}");
        assert!(
            is_catalog_route(&proxied),
            "proxied route {proxied} should match"
        );
        let relayed = format!("/api/backends/ssh-1/workspaces/ws_1/instance{suffix}");
        assert!(
            is_catalog_route(&relayed),
            "relayed route {relayed} should match"
        );
        let relayed_direct = format!("/api/backends/ssh-1{suffix}");
        assert!(
            is_catalog_route(&relayed_direct),
            "relayed direct route {relayed_direct} should match"
        );
    }

    for rejected in [
        "/api/config/app",
        "/api/config-files",
        "/api/model/default",
        "/api/agent/build",
        "/api/auth/status",
        "/api/events",
        "/api/session",
        "/api/fs/read/foo",
        "/api/credential/c1",
        "/workspaces/ws_1/instance/api/fs/read/foo",
        "/workspaces/ws_1/instance/api/session",
        "/workspaces/ws_1/instance/api/credential/c1",
        "/workspaces/../instance/api/model",
        "/api/workspaces/ws_1/files/content",
    ] {
        assert!(
            !is_catalog_route(rejected),
            "non-catalog route {rejected} must not match"
        );
    }
}

#[test]
fn etag_cache_enforces_64_entry_and_4_mib_bounds_with_lru_eviction() {
    let cache = EtagCache::new();
    let epoch = cache.epoch();

    // Fill to MAX_ENTRIES (64) entries.
    for i in 0..MAX_ENTRIES {
        let key = catalog_key(&format!("http://127.0.0.1/api/model?i={i}"), None);
        cache.insert(epoch, key, entry(&format!(r#"W/"v{i}""#), vec![b'x'; 1024]));
    }
    assert_eq!(cache.stats(), (MAX_ENTRIES, MAX_ENTRIES * 1024));

    // Touch entry 0 so entry 1 becomes least recently used.
    let key0 = catalog_key("http://127.0.0.1/api/model?i=0", None);
    let key1 = catalog_key("http://127.0.0.1/api/model?i=1", None);
    assert!(cache.get(&key0).1.is_some());

    // Inserting the 65th entry evicts entry 1 while keeping entry 0.
    let key64 = catalog_key("http://127.0.0.1/api/model?i=64", None);
    cache.insert(epoch, key64.clone(), entry(r#"W/"v64""#, vec![b'y'; 1024]));
    assert_eq!(cache.stats().0, MAX_ENTRIES);
    assert!(cache.get(&key0).1.is_some());
    assert!(cache.get(&key1).1.is_none());
    assert!(cache.get(&key64).1.is_some());

    // Enforce 4 MiB total body byte bound and >2 MiB per-entry cap.
    cache.clear();
    let epoch = cache.epoch();
    let one_and_half_mib = 1536 * 1024;
    let big_a = catalog_key("http://127.0.0.1/api/provider?k=a", None);
    let big_b = catalog_key("http://127.0.0.1/api/provider?k=b", None);
    let big_c = catalog_key("http://127.0.0.1/api/provider?k=c", None);
    cache.insert(
        epoch,
        big_a.clone(),
        entry(r#""a""#, vec![1; one_and_half_mib]),
    );
    cache.insert(
        epoch,
        big_b.clone(),
        entry(r#""b""#, vec![2; one_and_half_mib]),
    );
    assert_eq!(cache.stats(), (2, 2 * one_and_half_mib));

    // Third 1.5 MiB entry would exceed 4 MiB -> evicts big_a.
    cache.insert(
        epoch,
        big_c.clone(),
        entry(r#""c""#, vec![3; one_and_half_mib]),
    );
    let (count, bytes) = cache.stats();
    assert_eq!(count, 2);
    assert!(bytes <= MAX_TOTAL_BYTES);
    assert!(cache.get(&big_a).1.is_none());
    assert!(cache.get(&big_b).1.is_some());
    assert!(cache.get(&big_c).1.is_some());

    // Single entry > 2 MiB is never stored.
    let oversized = catalog_key("http://127.0.0.1/api/config", None);
    cache.insert(
        epoch,
        oversized.clone(),
        entry(r#""huge""#, vec![9; MAX_ENTRY_BYTES + 1]),
    );
    assert!(cache.get(&oversized).1.is_none());
}

#[test]
fn http_conditional_get_caches_revalidates_updates_invalidates_and_skips_non_catalog() {
    #[derive(Debug, Clone)]
    struct SeenRequest {
        target: String,
        if_none_match: Option<String>,
        dir: Option<String>,
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::<SeenRequest>::new()));
        let model_step = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let server = tokio::spawn({
            let seen = Arc::clone(&seen);
            let model_step = Arc::clone(&model_step);
            async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let seen = Arc::clone(&seen);
                    let model_step = Arc::clone(&model_step);
                    tokio::spawn(async move {
                        let mut raw = Vec::new();
                        let mut byte = [0u8; 1];
                        while !raw.ends_with(b"\r\n\r\n") {
                            match socket.read(&mut byte).await {
                                Ok(1) => raw.push(byte[0]),
                                _ => return,
                            }
                        }
                        let head = String::from_utf8_lossy(&raw);
                        let mut lines = head.lines();
                        let req_line = lines.next().unwrap_or("");
                        let mut parts = req_line.split_whitespace();
                        let method = parts.next().unwrap_or("").to_owned();
                        let target = parts.next().unwrap_or("").to_owned();
                        let mut if_none_match = None;
                        let mut dir = None;
                        let mut content_len = 0usize;
                        for line in lines {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.eq_ignore_ascii_case("if-none-match") {
                                    if_none_match = Some(v.trim().to_owned());
                                } else if k.eq_ignore_ascii_case("x-opencode-directory") {
                                    dir = Some(v.trim().to_owned());
                                } else if k.eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if content_len > 0 {
                            let mut discard = vec![0u8; content_len];
                            let _ = socket.read_exact(&mut discard).await;
                        }
                        seen.lock().unwrap().push(SeenRequest {
                            target: target.clone(),
                            if_none_match: if_none_match.clone(),
                            dir: dir.clone(),
                        });

                        let response = if method == "POST" {
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}".to_owned()
                        } else if target == "/workspaces/ws1/instance/api/model" && dir.is_none() {
                            if if_none_match.as_deref() == Some(r#"W/"custom""#) {
                                "HTTP/1.1 304 Not Modified\r\nETag: W/\"custom\"\r\nConnection: close\r\n\r\n".to_owned()
                            } else {
                                let step = model_step
                                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                match step {
                                    0 => {
                                        let body = r#"{"data":[{"id":"m1"}]}"#;
                                        format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"v1\"\r\nVary: Accept-Encoding\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                            body.len()
                                        )
                                    }
                                    1 => {
                                        assert_eq!(if_none_match.as_deref(), Some(r#"W/"v1""#));
                                        "HTTP/1.1 304 Not Modified\r\nETag: W/\"v1\"\r\nConnection: close\r\n\r\n".to_owned()
                                    }
                                    2 => {
                                        assert_eq!(if_none_match.as_deref(), Some(r#"W/"v1""#));
                                        let body = r#"{"data":[{"id":"m2"}]}"#;
                                        format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"v2\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                            body.len()
                                        )
                                    }
                                    3 => {
                                        assert_eq!(if_none_match.as_deref(), Some(r#"W/"v2""#));
                                        "HTTP/1.1 304 Not Modified\r\nETag: W/\"v2\"\r\nConnection: close\r\n\r\n".to_owned()
                                    }
                                    4 => {
                                        assert_eq!(if_none_match, None);
                                        let body = r#"{"data":[{"id":"m3"}]}"#;
                                        format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"v3\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                            body.len()
                                        )
                                    }
                                    5 => {
                                        assert_eq!(if_none_match, None);
                                        let body = r#"{"data":[{"id":"m4"}]}"#;
                                        format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                            body.len()
                                        )
                                    }
                                    _ => {
                                        assert_eq!(if_none_match, None);
                                        let body = r#"{"data":[{"id":"m5"}]}"#;
                                        format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"v5\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                            body.len()
                                        )
                                    }
                                }
                            }
                        } else if target == "/workspaces/ws1/instance/api/model" {
                            let tag = dir.as_deref().unwrap_or("none");
                            let expected = format!(r#"W/"dir-{tag}""#);
                            if if_none_match.as_deref() == Some(expected.as_str()) {
                                format!(
                                    "HTTP/1.1 304 Not Modified\r\nETag: {expected}\r\nConnection: close\r\n\r\n"
                                )
                            } else {
                                let body = format!(r#"{{"dir":"{tag}"}}"#);
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: {expected}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                            }
                        } else {
                            let body = r#"{"secret":"never-cache"}"#;
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"non-catalog\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                        };
                        let _ = socket.write_all(response.as_bytes()).await;
                        let _ = socket.flush().await;
                    });
                }
            }
        });

        let http = Http::for_endpoint(&base).unwrap();
        let model_url = format!("{base}workspaces/ws1/instance/api/model");

        // 1. 200 + W/"v1" caches body.
        let r1 = http.get(&model_url).send().await.unwrap();
        assert_eq!(r1.status(), reqwest::StatusCode::OK);
        assert_eq!(
            r1.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"data": [{"id": "m1"}]})
        );

        // 2. Next GET sends If-None-Match: W/"v1", receives 304, returns cached 200 JSON transparently.
        let r2 = http.get(&model_url).send().await.unwrap();
        assert_eq!(r2.status(), reqwest::StatusCode::OK);
        assert_eq!(
            r2.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"data": [{"id": "m1"}]})
        );

        // 3. 200 with new ETag W/"v2" replaces cached entry.
        let r3 = http.get(&model_url).send().await.unwrap();
        assert_eq!(r3.status(), reqwest::StatusCode::OK);
        assert_eq!(
            r3.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"data": [{"id": "m2"}]})
        );

        // 4. Subsequent GET sends If-None-Match: W/"v2" and serves updated cached body on 304.
        let r4 = http.get(&model_url).send().await.unwrap();
        assert_eq!(r4.status(), reqwest::StatusCode::OK);
        assert_eq!(
            r4.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"data": [{"id": "m2"}]})
        );

        // 5. Caller-supplied custom If-None-Match bypasses cache and surfaces raw 304.
        let r_custom = http
            .get(&model_url)
            .header(reqwest::header::IF_NONE_MATCH, r#"W/"custom""#)
            .send()
            .await
            .unwrap();
        assert_eq!(r_custom.status(), reqwest::StatusCode::NOT_MODIFIED);

        // 6. Any mutating request clears the cache (step 4 expects no If-None-Match).
        let post = http
            .post(format!("{base}workspaces/ws1/instance/api/session"))
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(post.status(), reqwest::StatusCode::OK);
        let r5 = http.get(&model_url).send().await.unwrap();
        assert_eq!(
            r5.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"data": [{"id": "m3"}]})
        );

        // 7. Scope change clears cache; 200 without ETag removes entry so subsequent GET is unconditional.
        http.set_window_filter(Some("tools=bash".into()));
        let r6 = http.get(&model_url).send().await.unwrap();
        assert_eq!(
            r6.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"data": [{"id": "m4"}]})
        );
        let r7 = http.get(&model_url).send().await.unwrap();
        assert_eq!(
            r7.json::<serde_json::Value>().await.unwrap(),
            serde_json::json!({"data": [{"id": "m5"}]})
        );

        // 8. Different x-opencode-directory scope headers cache independently.
        let dir_a = http
            .get(&model_url)
            .header("x-opencode-directory", "/repo/a")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(dir_a, serde_json::json!({"dir": "/repo/a"}));
        let dir_b = http
            .get(&model_url)
            .header("x-opencode-directory", "/repo/b")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(dir_b, serde_json::json!({"dir": "/repo/b"}));
        let dir_a_304 = http
            .get(&model_url)
            .header("x-opencode-directory", "/repo/a")
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap();
        assert_eq!(dir_a_304, serde_json::json!({"dir": "/repo/a"}));

        // 9. Non-catalog / file / auth routes are never cached even when returning an ETag.
        for path in [
            "workspaces/ws1/instance/api/fs/read/secret.txt",
            "api/auth/status",
        ] {
            let url = format!("{base}{path}");
            let _ = http.get(&url).send().await.unwrap().bytes().await.unwrap();
            let _ = http.get(&url).send().await.unwrap().bytes().await.unwrap();
        }
        let log = seen.lock().unwrap();
        let non_catalog_conditional = log.iter().any(|req| {
            (req.target.contains("/api/fs/") || req.target == "/api/auth/status")
                && req.if_none_match.is_some()
        });
        assert!(
            !non_catalog_conditional,
            "non-catalog and file routes must never receive cached If-None-Match"
        );
        let dir_a_hits: Vec<_> = log
            .iter()
            .filter(|req| req.dir.as_deref() == Some("/repo/a"))
            .collect();
        assert_eq!(dir_a_hits.len(), 2);
        assert_eq!(dir_a_hits[0].if_none_match, None);
        assert_eq!(
            dir_a_hits[1].if_none_match.as_deref(),
            Some(r#"W/"dir-/repo/a""#)
        );

        server.abort();
    });
}

#[test]
fn stale_304_refresh_cannot_overwrite_newer_concurrent_entry_and_get_with_body_is_skipped() {
    let cache = EtagCache::new();
    let epoch = cache.epoch();
    let key = catalog_key("http://127.0.0.1/api/model", None);

    // Seed v1, then simulate a concurrent newer 200 OK replacing it with v2 in the same epoch.
    cache.insert(epoch, key.clone(), entry(r#"W/"v1""#, b"body-v1".to_vec()));
    cache.insert(epoch, key.clone(), entry(r#"W/"v2""#, b"body-v2".to_vec()));

    // A delayed 304 for W/"v1" must not overwrite W/"v2" or its metadata.
    cache.refresh_on_304(
        epoch,
        &key,
        &HeaderValue::from_static(r#"W/"v1""#),
        Some(HeaderValue::from_static(r#"W/"v1-refreshed""#)),
        Some(HeaderValue::from_static("max-age=60")),
        Some(HeaderValue::from_static("Accept-Encoding")),
    );

    let current = cache.get(&key).1.expect("v2 entry must remain cached");
    assert_eq!(current.etag, HeaderValue::from_static(r#"W/"v2""#));
    assert_eq!(current.body.as_ref(), b"body-v2");
    assert!(current.cache_control.is_none());
    assert!(current.vary.is_none());

    // A GET request carrying a body must never qualify for conditional caching.
    let mut with_body = Request::new(
        Method::GET,
        Url::parse("http://127.0.0.1/api/model").unwrap(),
    );
    *with_body.body_mut() = Some(reqwest::Body::from("payload"));
    assert!(cache_key(&with_body).is_none());
}

#[test]
fn chunked_oversized_catalog_response_streams_intact_without_caching() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let seen_if_none_match = Arc::new(Mutex::new(Vec::<Option<String>>::new()));

        // 38 chunks * 64 KiB = 2,490,368 bytes (> MAX_ENTRY_BYTES = 2 MiB), chunked with no Content-Length.
        const CHUNK_COUNT: usize = 38;
        const CHUNK_LEN: usize = 64 * 1024;
        assert!(CHUNK_COUNT * CHUNK_LEN > MAX_ENTRY_BYTES);

        let server = tokio::spawn({
            let seen_if_none_match = Arc::clone(&seen_if_none_match);
            async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let seen_if_none_match = Arc::clone(&seen_if_none_match);
                    tokio::spawn(async move {
                        let mut raw = Vec::new();
                        let mut byte = [0u8; 1];
                        while !raw.ends_with(b"\r\n\r\n") {
                            match socket.read(&mut byte).await {
                                Ok(1) => raw.push(byte[0]),
                                _ => return,
                            }
                        }
                        let head = String::from_utf8_lossy(&raw);
                        let inm = head.lines().find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("if-none-match")
                                .then(|| v.trim().to_owned())
                        });
                        seen_if_none_match.lock().unwrap().push(inm);

                        let resp_head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"huge-v1\"\r\nVary: Accept-Encoding\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                        if socket.write_all(resp_head.as_bytes()).await.is_err() {
                            return;
                        }
                        let size_line = format!("{CHUNK_LEN:x}\r\n");
                        for idx in 0..CHUNK_COUNT {
                            let fill = (idx as u8).wrapping_add(b'a');
                            let chunk = vec![fill; CHUNK_LEN];
                            if socket.write_all(size_line.as_bytes()).await.is_err()
                                || socket.write_all(&chunk).await.is_err()
                                || socket.write_all(b"\r\n").await.is_err()
                            {
                                return;
                            }
                        }
                        let _ = socket.write_all(b"0\r\n\r\n").await;
                        let _ = socket.flush().await;
                    });
                }
            }
        });

        let http = Http::for_endpoint(&base).unwrap();
        let url = format!("{base}workspaces/ws1/instance/api/model");

        let first = http.get(&url).send().await.unwrap();
        assert_eq!(first.status(), reqwest::StatusCode::OK);
        assert_eq!(
            first
                .headers()
                .get(reqwest::header::ETAG)
                .and_then(|v| v.to_str().ok()),
            Some(r#"W/"huge-v1""#)
        );
        assert_eq!(
            first
                .headers()
                .get(reqwest::header::VARY)
                .and_then(|v| v.to_str().ok()),
            Some("Accept-Encoding")
        );
        assert!(
            first.content_length().is_none(),
            "overflowed chunked stream must not fabricate a Content-Length header"
        );
        let received = first.bytes().await.unwrap();
        assert_eq!(received.len(), CHUNK_COUNT * CHUNK_LEN);
        for idx in 0..CHUNK_COUNT {
            let expected = (idx as u8).wrapping_add(b'a');
            let slice = &received[idx * CHUNK_LEN..(idx + 1) * CHUNK_LEN];
            assert!(
                slice.iter().all(|&b| b == expected),
                "chunk {idx} content mismatch after streaming overflow replay"
            );
        }

        // Follow-up GET must not send If-None-Match because the >2 MiB body was not cached.
        let second = http.get(&url).send().await.unwrap();
        assert_eq!(second.status(), reqwest::StatusCode::OK);
        let _ = second.bytes().await.unwrap();

        let recorded = seen_if_none_match.lock().unwrap().clone();
        assert_eq!(recorded, vec![None, None]);

        server.abort();
    });
}

#[test]
fn extract_etag_enforces_rfc9110_single_header_and_etagc_bytes() {
    let from = |values: &[&[u8]]| {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(ETAG, HeaderValue::from_bytes(value).unwrap());
        }
        extract_etag(&headers)
    };

    assert_eq!(
        from(&[br#""v1""#]),
        Some(HeaderValue::from_static(r#""v1""#))
    );
    assert_eq!(
        from(&[br#"  W/"v1"  "#]),
        Some(HeaderValue::from_static(r#"W/"v1""#))
    );
    assert_eq!(from(&[br#""""#]), Some(HeaderValue::from_static(r#""""#)));
    assert_eq!(
        from(&[br#"W/"""#]),
        Some(HeaderValue::from_static(r#"W/"""#))
    );
    // RFC 9110 obs-text (0x80..=0xFF) is allowed inside etagc.
    assert_eq!(
        from(&[b"\"\x80\xff\""]),
        Some(HeaderValue::from_bytes(b"\"\x80\xff\"").unwrap())
    );

    // Reject lowercase weak prefix, unquoted values, embedded quotes/spaces, and duplicates.
    let rejected_cases: &[&[&[u8]]] = &[
        &[b""],
        &[b"v1"],
        &[br#"w/"v1""#],
        &[br#""a", "b""#],
        &[br#""bad tag""#],
        &[br#""a"b""#],
        &[br#""v1""#, br#""v2""#],
    ];
    for &rejected in rejected_cases {
        assert!(
            from(rejected).is_none(),
            "expected ETag {rejected:?} to be rejected"
        );
    }

    let max_valid = format!("\"{}\"", "a".repeat(510));
    assert_eq!(
        from(&[max_valid.as_bytes()]),
        Some(HeaderValue::from_str(&max_valid).unwrap())
    );
    let oversized = format!("\"{}\"", "a".repeat(511));
    assert!(from(&[oversized.as_bytes()]).is_none());
}

#[test]
fn has_no_store_uses_quote_aware_directives_and_fails_closed() {
    let check = |values: &[&[u8]]| {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(CACHE_CONTROL, HeaderValue::from_bytes(value).unwrap());
        }
        has_no_store(&headers)
    };

    assert!(!check(&[]));
    assert!(!check(&[b"private, no-cache"]));
    assert!(!check(&[br#"private="a, no-store""#]));
    assert!(!check(&[
        br#"private="escaped \" quote, no-store", no-cache"#
    ]));

    assert!(check(&[b"no-store"]));
    assert!(check(&[b"private, NO-STORE"]));
    assert!(check(&[b"no-store=1"]));
    assert!(check(&[br#"ext="a\\", no-store"#]));
    assert!(check(&[b"private, no-cache", b"no-store"]));
    assert!(check(&[br#"private="unclosed"#]));
    assert!(check(&[b"\xff"]));
}

#[test]
fn request_builder_send_future_stays_small_on_the_stack() {
    let http = Http::new().unwrap();
    let fut = http.get("http://127.0.0.1:9/api/model").send();
    assert!(
        std::mem::size_of_val(&fut) <= 64,
        "RequestBuilder::send future must stay boxed and small on caller stacks, got {} bytes",
        std::mem::size_of_val(&fut)
    );
    drop(fut);
}
