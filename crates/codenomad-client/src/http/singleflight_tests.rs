//! Loopback integration tests for singleflight coalescing on catalog GET requests.
use super::{
    Http,
    etag_cache::{CacheKey, cache_key},
};
use reqwest::{
    Method, Request, StatusCode, Url,
    header::{ETAG, HeaderValue},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn catalog_key(url: &str) -> CacheKey {
    let req = Request::new(Method::GET, Url::parse(url).unwrap());
    cache_key(&req).expect("expected catalog cache key")
}

async fn read_request_head(
    socket: &mut tokio::net::TcpStream,
) -> Option<(String, String, Option<String>)> {
    let mut raw = Vec::new();
    let mut byte = [0u8; 1];
    while !raw.ends_with(b"\r\n\r\n") {
        match socket.read(&mut byte).await {
            Ok(1) => raw.push(byte[0]),
            _ => return None,
        }
    }
    let head = String::from_utf8_lossy(&raw);
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_owned();
    let target = parts.next().unwrap_or("").to_owned();
    let mut if_none_match = None;
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("if-none-match") {
                if_none_match = Some(v.trim().to_owned());
            } else if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if content_len > 0 {
        let mut discard = vec![0u8; content_len];
        let _ = socket.read_exact(&mut discard).await;
    }
    Some((method, target, if_none_match))
}

async fn wait_for_flight_waiters(http: &Http, key: &CacheKey, expected: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while http.6.etag_cache.in_flight_waiters(key) < expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("timed out waiting for singleflight followers to attach");
}

#[test]
fn singleflight_coalesces_concurrent_catalog_gets_on_cold_200_and_warm_304() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let not_modified_hits = Arc::new(AtomicUsize::new(0));
        let uncached_hits = Arc::new(AtomicUsize::new(0));
        let arrived = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let server = tokio::spawn({
            let hits = Arc::clone(&hits);
            let not_modified_hits = Arc::clone(&not_modified_hits);
            let uncached_hits = Arc::clone(&uncached_hits);
            let arrived = Arc::clone(&arrived);
            let release = Arc::clone(&release);
            async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let hits = Arc::clone(&hits);
                    let not_modified_hits = Arc::clone(&not_modified_hits);
                    let uncached_hits = Arc::clone(&uncached_hits);
                    let arrived = Arc::clone(&arrived);
                    let release = Arc::clone(&release);
                    tokio::spawn(async move {
                        let Some((_, target, inm)) = read_request_head(&mut socket).await else {
                            return;
                        };
                        let reply = match target.as_str() {
                            "/api/model" => {
                                hits.fetch_add(1, Ordering::SeqCst);
                                arrived.notify_one();
                                release.notified().await;
                                if inm.as_deref() == Some(r#"W/"sf-1""#) {
                                    not_modified_hits.fetch_add(1, Ordering::SeqCst);
                                    "HTTP/1.1 304 Not Modified\r\nETag: W/\"sf-1\"\r\nConnection: close\r\n\r\n"
                                        .to_owned()
                                } else {
                                    let body = r#"{"v":1}"#;
                                    format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"sf-1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                        body.len(),
                                        body
                                    )
                                }
                            }
                            "/api/provider" => {
                                let n = uncached_hits.fetch_add(1, Ordering::SeqCst) + 1;
                                if n == 1 {
                                    arrived.notify_one();
                                    release.notified().await;
                                }
                                let body = format!(r#"{{"p":{n}}}"#);
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    body.len(),
                                    body
                                )
                            }
                            _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
                        };
                        let _ = socket.write_all(reply.as_bytes()).await;
                    });
                }
            }
        });

        let http = Http::new().unwrap();
        let url = format!("{base}api/model");
        let key = catalog_key(&url);

        // Cold 200: 3 concurrent identical GETs coalesce into 1 wire request.
        let t1 = tokio::spawn({
            let http = http.clone();
            let url = url.clone();
            async move { http.get(&url).send().await.unwrap() }
        });
        arrived.notified().await;
        let t2 = tokio::spawn({
            let http = http.clone();
            let url = url.clone();
            async move { http.get(&url).send().await.unwrap() }
        });
        let t3 = tokio::spawn({
            let http = http.clone();
            let url = url.clone();
            async move { http.get(&url).send().await.unwrap() }
        });
        wait_for_flight_waiters(&http, &key, 2).await;
        release.notify_waiters();
        for resp in [t1.await.unwrap(), t2.await.unwrap(), t3.await.unwrap()] {
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(resp.headers().get(ETAG).unwrap(), r#"W/"sf-1""#);
            assert_eq!(resp.text().await.unwrap(), r#"{"v":1}"#);
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Warm 304: 3 concurrent revalidations also coalesce into 1 wire request.
        let r1 = tokio::spawn({
            let http = http.clone();
            let url = url.clone();
            async move { http.get(&url).send().await.unwrap() }
        });
        arrived.notified().await;
        let r2 = tokio::spawn({
            let http = http.clone();
            let url = url.clone();
            async move { http.get(&url).send().await.unwrap() }
        });
        let r3 = tokio::spawn({
            let http = http.clone();
            let url = url.clone();
            async move { http.get(&url).send().await.unwrap() }
        });
        wait_for_flight_waiters(&http, &key, 2).await;
        release.notify_waiters();
        for resp in [r1.await.unwrap(), r2.await.unwrap(), r3.await.unwrap()] {
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(resp.headers().get(ETAG).unwrap(), r#"W/"sf-1""#);
            assert_eq!(resp.text().await.unwrap(), r#"{"v":1}"#);
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert_eq!(not_modified_hits.load(Ordering::SeqCst), 1);

        // Non-ETag 200: 2 concurrent callers coalesce into 1 wire request without caching.
        let prov_url = format!("{base}api/provider");
        let prov_key = catalog_key(&prov_url);
        let p1 = tokio::spawn({
            let http = http.clone();
            let url = prov_url.clone();
            async move { http.get(&url).send().await.unwrap().text().await.unwrap() }
        });
        arrived.notified().await;
        let p2 = tokio::spawn({
            let http = http.clone();
            let url = prov_url.clone();
            async move { http.get(&url).send().await.unwrap().text().await.unwrap() }
        });
        wait_for_flight_waiters(&http, &prov_key, 1).await;
        release.notify_waiters();
        assert_eq!(p1.await.unwrap(), r#"{"p":1}"#);
        assert_eq!(p2.await.unwrap(), r#"{"p":1}"#);
        assert_eq!(uncached_hits.load(Ordering::SeqCst), 1);
        assert!(http.6.etag_cache.get(&prov_key).1.is_none());
        let p3 = http.get(&prov_url).send().await.unwrap().text().await.unwrap();
        assert_eq!(p3, r#"{"p":2}"#);
        assert_eq!(uncached_hits.load(Ordering::SeqCst), 2);

        server.abort();
    });
}

#[test]
fn singleflight_clear_leader_drop_no_store_and_stricter_timeout_fall_back_cleanly() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());

        let model_hits = Arc::new(AtomicUsize::new(0));
        let model_arrived = Arc::new(tokio::sync::Notify::new());
        let model_release = Arc::new(tokio::sync::Notify::new());

        let agent_hits = Arc::new(AtomicUsize::new(0));
        let agent_arrived = Arc::new(tokio::sync::Notify::new());
        let agent_hold = Arc::new(tokio::sync::Notify::new());

        let skill_hits = Arc::new(AtomicUsize::new(0));
        let skill_arrived = Arc::new(tokio::sync::Notify::new());
        let skill_release = Arc::new(tokio::sync::Notify::new());

        let cfg_hits = Arc::new(AtomicUsize::new(0));
        let cfg_arrived = Arc::new(tokio::sync::Notify::new());
        let cfg_release = Arc::new(tokio::sync::Notify::new());

        let server = tokio::spawn({
            let model_hits = Arc::clone(&model_hits);
            let model_arrived = Arc::clone(&model_arrived);
            let model_release = Arc::clone(&model_release);
            let agent_hits = Arc::clone(&agent_hits);
            let agent_arrived = Arc::clone(&agent_arrived);
            let agent_hold = Arc::clone(&agent_hold);
            let skill_hits = Arc::clone(&skill_hits);
            let skill_arrived = Arc::clone(&skill_arrived);
            let skill_release = Arc::clone(&skill_release);
            let cfg_hits = Arc::clone(&cfg_hits);
            let cfg_arrived = Arc::clone(&cfg_arrived);
            let cfg_release = Arc::clone(&cfg_release);
            async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let model_hits = Arc::clone(&model_hits);
                    let model_arrived = Arc::clone(&model_arrived);
                    let model_release = Arc::clone(&model_release);
                    let agent_hits = Arc::clone(&agent_hits);
                    let agent_arrived = Arc::clone(&agent_arrived);
                    let agent_hold = Arc::clone(&agent_hold);
                    let skill_hits = Arc::clone(&skill_hits);
                    let skill_arrived = Arc::clone(&skill_arrived);
                    let skill_release = Arc::clone(&skill_release);
                    let cfg_hits = Arc::clone(&cfg_hits);
                    let cfg_arrived = Arc::clone(&cfg_arrived);
                    let cfg_release = Arc::clone(&cfg_release);
                    tokio::spawn(async move {
                        let Some((method, target, _)) = read_request_head(&mut socket).await else {
                            return;
                        };
                        let reply = match (method.as_str(), target.as_str()) {
                            ("POST", "/api/mutate") => {
                                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                                    .to_owned()
                            }
                            ("GET", "/api/model") => {
                                let n = model_hits.fetch_add(1, Ordering::SeqCst) + 1;
                                if n == 1 {
                                    model_arrived.notify_one();
                                    model_release.notified().await;
                                }
                                let body = format!(r#"{{"v":{n}}}"#);
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"m{n}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    body.len(),
                                    body
                                )
                            }
                            ("GET", "/api/agent") => {
                                let n = agent_hits.fetch_add(1, Ordering::SeqCst) + 1;
                                if n == 1 {
                                    agent_arrived.notify_one();
                                    agent_hold.notified().await;
                                }
                                let body = r#"{"ok":"after-drop"}"#;
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"a{n}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    body.len(),
                                    body
                                )
                            }
                            ("GET", "/api/skill") => {
                                let n = skill_hits.fetch_add(1, Ordering::SeqCst) + 1;
                                if n == 1 {
                                    skill_arrived.notify_one();
                                    skill_release.notified().await;
                                    let body = r#"{"ok":"slow"}"#;
                                    format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"s1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                        body.len(),
                                        body
                                    )
                                } else {
                                    let body = r#"{"ok":"fast"}"#;
                                    format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: W/\"s2\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                        body.len(),
                                        body
                                    )
                                }
                            }
                            ("GET", "/api/config") => {
                                let n = cfg_hits.fetch_add(1, Ordering::SeqCst) + 1;
                                if n == 1 {
                                    cfg_arrived.notify_one();
                                    cfg_release.notified().await;
                                }
                                let body = format!(r#"{{"n":{n}}}"#);
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nETag: W/\"c{n}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    body.len(),
                                    body
                                )
                            }
                            _ => {
                                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                    .to_owned()
                            }
                        };
                        let _ = socket.write_all(reply.as_bytes()).await;
                    });
                }
            }
        });

        let http = Http::new().unwrap();

        // 1. Mutating POST clears in-flight slot and immediately wakes follower for fresh read.
        let model_url = format!("{base}api/model");
        let model_key = catalog_key(&model_url);
        let leader = tokio::spawn({
            let http = http.clone();
            let url = model_url.clone();
            async move { http.get(&url).send().await.unwrap().text().await.unwrap() }
        });
        model_arrived.notified().await;
        let follower = tokio::spawn({
            let http = http.clone();
            let url = model_url.clone();
            async move { http.get(&url).send().await.unwrap().text().await.unwrap() }
        });
        wait_for_flight_waiters(&http, &model_key, 1).await;
        let post = http.post(format!("{base}api/mutate")).send().await.unwrap();
        assert_eq!(post.status(), StatusCode::OK);
        let follower_body = tokio::time::timeout(Duration::from_secs(5), follower)
            .await
            .expect("follower must wake immediately on mutation clear")
            .unwrap();
        assert_eq!(follower_body, r#"{"v":2}"#);
        // Fetch once after POST completes (post-second clear()) to seed the post-mutation epoch.
        let fresh_body = http
            .get(&model_url)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(fresh_body, r#"{"v":3}"#);
        model_release.notify_waiters();
        assert_eq!(leader.await.unwrap(), r#"{"v":1}"#);
        // Stale leader from prior epoch must not overwrite the post-mutation cached entry.
        assert_eq!(
            http.6.etag_cache.get(&model_key).1.unwrap().etag,
            HeaderValue::from_static(r#"W/"m3""#)
        );

        // 2. Dropping the leader wakes the follower cleanly without deadlock.
        let agent_url = format!("{base}api/agent");
        let agent_key = catalog_key(&agent_url);
        let dropped_leader = tokio::spawn({
            let http = http.clone();
            let url = agent_url.clone();
            async move { http.get(&url).send().await }
        });
        agent_arrived.notified().await;
        let agent_follower = tokio::spawn({
            let http = http.clone();
            let url = agent_url.clone();
            async move { http.get(&url).send().await.unwrap().text().await.unwrap() }
        });
        wait_for_flight_waiters(&http, &agent_key, 1).await;
        dropped_leader.abort();
        let _ = dropped_leader.await;
        let agent_body = tokio::time::timeout(Duration::from_secs(5), agent_follower)
            .await
            .expect("follower must recover when leader is cancelled")
            .unwrap();
        assert_eq!(agent_body, r#"{"ok":"after-drop"}"#);
        agent_hold.notify_waiters();

        // 3. Stricter follower timeout bypasses looser in-flight leader.
        let skill_url = format!("{base}api/skill");
        let slow_leader = tokio::spawn({
            let http = http.clone();
            let url = skill_url.clone();
            async move {
                http.get(&url)
                    .timeout(Duration::from_secs(30))
                    .send()
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap()
            }
        });
        skill_arrived.notified().await;
        let fast_body = tokio::time::timeout(Duration::from_secs(5), async {
            http.get(&skill_url)
                .timeout(Duration::from_secs(2))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap()
        })
        .await
        .expect("stricter-timeout caller must not block behind looser leader");
        assert_eq!(fast_body, r#"{"ok":"fast"}"#);
        skill_release.notify_waiters();
        assert_eq!(slow_leader.await.unwrap(), r#"{"ok":"slow"}"#);

        // 4. `Cache-Control: no-store` is never shared with followers.
        let cfg_url = format!("{base}api/config");
        let cfg_key = catalog_key(&cfg_url);
        let cfg_leader = tokio::spawn({
            let http = http.clone();
            let url = cfg_url.clone();
            async move { http.get(&url).send().await.unwrap().text().await.unwrap() }
        });
        cfg_arrived.notified().await;
        let cfg_follower = tokio::spawn({
            let http = http.clone();
            let url = cfg_url.clone();
            async move { http.get(&url).send().await.unwrap().text().await.unwrap() }
        });
        wait_for_flight_waiters(&http, &cfg_key, 1).await;
        cfg_release.notify_waiters();
        assert_eq!(cfg_leader.await.unwrap(), r#"{"n":1}"#);
        assert_eq!(cfg_follower.await.unwrap(), r#"{"n":2}"#);
        assert_eq!(cfg_hits.load(Ordering::SeqCst), 2);

        server.abort();
    });
}
