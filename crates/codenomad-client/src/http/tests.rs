use super::*;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn client_http_server_platform_follows_accepted_meta_only() {
    use futures_lite::future::poll_once;
    use serde_json::json;

    let meta = |id: &str, system| {
        let body = json!({"apiContract":1, "serverId":id, "capabilities":[], "system":system});
        ("GET /api/meta HTTP/1.1", None, body, false)
    };
    crate::timeline::tests::http_probe(
        vec![
            meta("fixture", json!({"platform":"win32"})),
            meta("fixture", json!({"platform":"linux"})),
            meta("fixture", json!({})),
            meta("fixture", json!({"platform":"win32"})),
            meta("fixture", json!({"platform":"win32"})),
            meta("fixture", json!({"platform":"linux"})),
            meta("other", json!({"platform":"win32"})),
        ],
        async |backend, _| {
            let client = backend.client.clone();
            let platform = || -> Option<String> { client.server_platform() };
            assert_eq!(platform(), None);
            backend.attest_server().await.unwrap();
            assert_eq!(platform().as_deref(), Some("win32"));
            backend.attest_server().await.unwrap();
            assert_eq!(platform().as_deref(), Some("linux"));
            backend.attest_server().await.unwrap();
            assert_eq!(platform(), None);

            let mut older = std::pin::pin!(backend.attest_server());
            assert!(poll_once(&mut older).await.is_none());
            client.observe_atomic_settings_patches(true);
            older.await.unwrap();
            assert_eq!(platform(), None);

            backend.attest_server().await.unwrap();
            assert_eq!(platform().as_deref(), Some("win32"));
            let guard = client.track_stream("platform");
            assert!(guard.try_mark_open(&client, true));
            let mut dropped = std::pin::pin!(backend.attest_server());
            assert!(poll_once(&mut dropped).await.is_none());
            guard.close_and_revoke(&client, true, true);
            assert_eq!(platform(), None);
            assert!(dropped.await.is_err());
            client.observe_atomic_settings_patches(true);
            assert_eq!(platform(), None);

            assert!(backend.attest_server().await.is_err());
            assert!(client.server_identity_mismatch());
            assert_eq!(platform(), None);
        },
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn client_http_reattestation_refreshes_named_capabilities() {
    let meta = |capability: &str| {
        let body = serde_json::json!({
            "apiContract": 1, "serverId": "fixture", "capabilities": [capability]
        });
        ("GET /api/meta HTTP/1.1", None, body, false)
    };
    crate::timeline::tests::http_probe(
        vec![meta("integrations"), meta("history-prefetch")],
        async |backend, _| {
            backend.attest_server().await.unwrap();
            assert!(backend.client.supports("integrations"));
            backend.attest_server().await.unwrap();
            assert!(!backend.client.supports("integrations"));
            assert!(backend.client.supports("history-prefetch"));
        },
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn client_http_late_search_preserves_newer_child_title_and_directory() {
    let child = |title: &str, directory: &str, updated: u64| {
        serde_json::json!({"data":[{
            "id":"child", "parentID":"root", "title":title,
            "location":{"directory":directory}, "time":{"updated":updated}
        }]})
    };
    let old = "GET /workspaces/workspace/instance/api/session?directory=%2Fold&limit=200&order=desc HTTP/1.1";
    let new = "GET /workspaces/workspace/instance/api/session?directory=%2Fnew&limit=200&order=desc HTTP/1.1";
    crate::timeline::tests::http_probe(
        vec![
            (old, None, child("Original", "/old", 100), false),
            (new, None, child("Renamed", "/new", 200), false),
        ],
        async |backend, _| {
            let project = crate::catalog::Project {
                id: backend.workspace.clone(),
                path: "/new".into(),
                temporary: false,
            };
            let read = backend.client.begin_session_archive_read();
            let search = backend
                .filter_sessions(&project, None, Some("/old"), None, None)
                .await
                .unwrap();
            backend
                .session_page_with_mode(&project, "/new", None, false)
                .await
                .unwrap();
            backend.publish_session_search(&project.id, &search.rows, &read);
            assert_eq!(
                (
                    backend.session_child_title(&project, "child"),
                    backend.cached_session_directory(&project, "child"),
                    backend.cached_session_updated(&project, "child"),
                ),
                (Some("Renamed".into()), Some("/new".into()), 200)
            );
        },
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn client_http_late_inventory_cannot_restore_interruption_after_work_resumes() {
    use crate::catalog::{InventoryScope, Project};

    let route = "GET /workspaces/workspace/instance/api/session?directory=%2Frepo&limit=200&order=desc HTTP/1.1";
    let page = serde_json::json!({"data":[{
        "id":"session", "location":{"directory":"/repo"},
        "outcome":"interrupted", "time":{"idle":90, "updated":100}
    }]});
    crate::timeline::tests::http_probe(vec![(route, None, page, false)], async |backend, _| {
        let project = Project {
            id: backend.workspace.clone(),
            path: "/repo".into(),
            temporary: false,
        };
        let read = backend.session_inventory(&project, InventoryScope::Directory(&project.path));
        let mut read = std::pin::pin!(read);
        assert!(futures_lite::future::poll_once(&mut read).await.is_none());
        backend
            .client
            .set_session_interrupted_boundary(&project.id, "session", None);
        assert_eq!(read.await.unwrap().members[0].interrupted_idle, Some(90));
        assert_eq!(
            backend.session_interrupted_boundary(&project, "session"),
            None
        );
    });
}

#[cfg(test)]
#[test]
fn loopback_requires_an_explicit_http_scheme_and_literal_host() {
    for host in ["localhost", "127.0.0.1", "[::1]", "127.1", "0.0.0.0"] {
        assert!(is_loopback_http_url(&format!(
            "http://{host}:9200/a%2Fb?mode=1#target"
        )));
    }
    assert!(is_loopback_http_url(" http://127.0.0.1:8123/view "));
    for raw in [
        "https://127.0.0.1.example.org/",
        "//localhost:8080/",
        "http:localhost:8123/",
        "mailto:local@example.org",
        "http://alice:demo@localhost:8123/",
        "http://alice@127.0.0.1:8123/",
        "https://:demo@[::1]:8123/",
        "http://@localhost:8123/",
        "http://:@localhost:8123/",
        "http://127.0.0.1:8123/ok\ncmd",
        "http://127.0.0.1:8123/ok\tcmd",
        "http://127.0.0.1:8123\\@evil.example/",
    ] {
        assert!(!is_loopback_http_url(raw), "{raw:?}");
    }
    for rejected in [
        "http:localhost:8123/",
        "http://alice:demo@localhost:8123/",
        "http://@localhost:8123/",
        "http://127.0.0.1:8123/ok\ncmd",
        "http://127.0.0.1:8123\\@evil.example/",
    ] {
        assert!(external_http_url(rejected).is_none(), "{rejected:?}");
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn session_cookie_helper_validates_tokens_and_formats_uuid_v4() {
    let id = random_uuid_v4().unwrap();
    assert_eq!(id.len(), 36);
    assert_eq!(&id[14..15], "4");
    assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
    assert!(
        id.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-'))
    );
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "", "abc").is_err());
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "name;bad", "abc").is_err());
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "codenomad_session", "a;b").is_err());
    assert!(Http::with_session_cookie("http://127.0.0.1:9/", "codenomad_session", "a\nb").is_err());
    assert!(Http::with_session_cookie("http://example.com/", "codenomad_session", "abc").is_err());

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let other_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other_port = other_listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            req
        });
        let other_server = std::thread::spawn(move || {
            let (mut stream, _) = other_listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nSet-Cookie: foreign=1; Path=/\r\nContent-Length: 2\r\n\r\nok",
            );
            req
        });
        let http = Http::with_session_cookie(
            &format!("http://127.0.0.1:{port}"),
            "codenomad_session_42",
            "renewed_cookie_value_1234567890123456789012",
        )
        .unwrap();
        assert_eq!(
            http.cookies_for(&format!("http://127.0.0.1:{port}/sidecars/docs/")),
            vec![(
                "codenomad_session_42".to_owned(),
                "renewed_cookie_value_1234567890123456789012".to_owned()
            )]
        );
        assert!(
            http.cookies_for(&format!("http://127.0.0.1:{other_port}/sidecars/docs/"))
                .is_empty()
        );
        let res = http
            .get(format!("http://127.0.0.1:{port}/api/meta"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        let raw = server.join().unwrap();
        assert!(
            raw.to_ascii_lowercase().contains(
                "cookie: codenomad_session_42=renewed_cookie_value_1234567890123456789012"
            ),
            "missing session cookie in request: {raw}"
        );
        let other_res = http
            .get(format!("http://127.0.0.1:{other_port}/api/meta"))
            .send()
            .await
            .unwrap();
        assert_eq!(other_res.status(), 200);
        let other_raw = other_server.join().unwrap();
        assert!(
            !other_raw.to_ascii_lowercase().contains("cookie:"),
            "cookie leaked to another loopback port: {other_raw}"
        );
    });
}

#[cfg(test)]
#[test]
fn watched_streams_cannot_evict_and_stale_capability_generation_is_discarded() {
    let http = Http::new().unwrap();
    let (gen0, seq0, _) = http.begin_meta_probe();
    assert!(http.observe_capabilities_at(gen0, seq0, true, true));
    assert!(http.supports_atomic_settings_patches());
    // Out-of-order probe in the same drop generation cannot re-enable atomic patches after downgrade.
    let (gen_same, seq_old, _) = http.begin_meta_probe();
    let (gen_same2, seq_new, _) = http.begin_meta_probe();
    assert!(http.observe_capabilities_at(gen_same2, seq_new, true, false));
    assert!(!http.supports_atomic_settings_patches());
    assert!(!http.observe_capabilities_at(gen_same, seq_old, true, true));
    assert!(!http.supports_atomic_settings_patches());
    let (gen_re, seq_re, _) = http.begin_meta_probe();
    assert!(http.observe_capabilities_at(gen_re, seq_re, true, true));
    assert!(http.supports_atomic_settings_patches());
    let guard_a = http.track_stream("stream-a");
    let guard_b = http.track_stream("stream-b");
    let watch_a = http.watch_drops(&["stream-a".to_owned()]);
    let watch_healthy = http.watch_drops(&["stream-healthy".to_owned()]);
    // Closing one of two open streams keeps attestation valid; closing the last open stream
    // (even voluntarily during SSE handoff) bumps drop_generation and revokes attestation.
    assert!(guard_a.try_mark_open(&http, true));
    assert!(guard_b.try_mark_open(&http, true));
    guard_b.close_and_revoke(&http, true, false);
    assert!(http.supports_atomic_settings_patches());
    assert!(!http.needs_capability_recheck());
    // Start a probe with an admissible sequence (>= seq_re) right before the last stream drops.
    let (gen_before_drop, seq_before_drop, _) = http.begin_meta_probe();
    guard_a.close_and_revoke(&http, true, false);
    let gen_after_drop = http.drop_generation();
    assert_ne!(gen_after_drop, gen_before_drop);
    assert!(!http.supports_atomic_settings_patches());
    assert!(http.needs_capability_recheck());
    // A probe started before the generation bump must be rejected by both CAS gates solely on
    // generation mismatch without mutating drop_generation or setting server_identity_mismatch.
    assert!(!http.revoke_server_attestation_at(gen_before_drop, seq_before_drop));
    assert!(!http.record_server_identity_mismatch(gen_before_drop, seq_before_drop));
    assert_eq!(http.drop_generation(), gen_after_drop);
    assert!(!http.server_identity_mismatch());
    http.record_transport_drop("stream-a", false);
    assert_eq!(http.transport_drops("stream-a"), 1);
    // Repeated failed SSE reconnect attempts (was_open=false while already in outage) must not
    // keep incrementing transport_drops and starving slow HTTP revalidation reads during flush().
    http.record_transport_drop("stream-a", false);
    http.record_transport_drop("stream-a", false);
    assert_eq!(http.transport_drops("stream-a"), 1);
    http.mark_stream_opened("stream-a");
    http.record_transport_drop("stream-a", true);
    assert_eq!(http.transport_drops("stream-a"), 2);
    // A delayed /api/meta response started at gen0 cannot re-enable atomic mode or set identity mismatch after the drop.
    assert!(!http.observe_capabilities_at(gen0, seq0, true, true));
    assert!(!http.record_server_identity_mismatch(gen0, seq0));
    assert!(!http.server_identity_mismatch());
    assert!(!http.supports_atomic_settings_patches());
    assert!(http.needs_capability_recheck());
    // A stale mismatch from an older probe sequence cannot revoke a newer confirmed attestation.
    let (gen_cur, seq_stale, _) = http.begin_meta_probe();
    let (gen_cur2, seq_fresh, drop_epoch_fresh) = http.begin_meta_probe();
    assert!(http.has_unattested_stream_drop());
    assert!(http.observe_capabilities_at(gen_cur2, seq_fresh, true, true));
    http.mark_drop_epoch_attested(drop_epoch_fresh);
    assert!(!http.has_unattested_stream_drop());
    assert!(!http.revoke_server_attestation_at(gen_cur, seq_stale));
    assert!(!http.record_server_identity_mismatch(gen_cur, seq_stale));
    assert!(!http.server_identity_mismatch());
    assert!(http.supports_atomic_settings_patches());
    assert!(!http.needs_capability_recheck());
    drop((guard_a, guard_b));
    // Filling past MAX_TRACKED_DROPS never evicts watched stream-a.
    let mut guards = Vec::new();
    for i in 0..MAX_TRACKED_DROPS {
        guards.push(http.track_stream(&format!("stream-other-{i}")));
    }
    assert_eq!(http.transport_drops_sum(&["stream-a".to_owned()]), 2);
    // Once stream-a is unwatched and evicted, healthy streams stay at 0 drops with no false positive.
    drop(watch_a);
    let _extra = http.track_stream("stream-extra");
    assert_eq!(http.transport_drops_sum(&["stream-healthy".to_owned()]), 0);
    drop((guards, watch_healthy));
}

#[cfg(test)]
#[test]
fn archived_flags_ignore_unarchived_volume_and_preserve_archived_rows() {
    let http = Http::new().unwrap();
    let read = http.begin_session_archive_read();
    let bulk_unarchived = (0..5_000).map(|i| (format!("active-{i}"), false));
    http.record_archived_flags("ws", &read, bulk_unarchived);
    http.record_archived_flags("ws", &read, [("archived-late".into(), true)]);
    assert!(http.is_session_archived("ws", "archived-late"));
    http.record_archived_flags("ws", &read, [("archived-late".into(), false)]);
    assert!(!http.is_session_archived("ws", "archived-late"));
}

#[cfg(test)]
#[test]
fn session_children_cap_update_rename_and_recursive_remove() {
    let http = Http::new().unwrap();
    let initial: Vec<ChildSession> = (0..MAX_CHILD_SESSIONS)
        .map(|i| ChildSession {
            id: format!("c-{i}"),
            title: format!("Child {i}"),
            parent_id: if i == 0 {
                "root".into()
            } else if i == 1 {
                "c-0".into()
            } else {
                "bulk".into()
            },
            updated: i as u64,
        })
        .collect();
    http.record_session_children("ws", initial);
    // At the MAX_CHILD_SESSIONS cap, brand-new children are skipped, but existing known children still update.
    http.record_session_children(
        "ws",
        [
            ChildSession {
                id: "overflow".into(),
                title: "Should Skip".into(),
                parent_id: "root".into(),
                updated: 9999,
            },
            ChildSession {
                id: "c-0".into(),
                title: "Updated Root Child".into(),
                parent_id: "root".into(),
                updated: 5000,
            },
        ],
    );
    let root_kids = http.session_children("ws", "root");
    assert_eq!(root_kids.len(), 1);
    assert_eq!(root_kids[0].id, "c-0");
    assert_eq!(root_kids[0].title, "Updated Root Child");
    assert_eq!(root_kids[0].updated, 5000);

    http.rename_session_node("ws", "c-0", "Renamed Child");
    assert_eq!(
        http.session_children("ws", "root")[0].title,
        "Renamed Child"
    );
    assert_eq!(http.session_children("ws", "c-0").len(), 1);

    // Removing c-0 recursively prunes its grandchild bucket `c-0 -> [c-1]`.
    http.remove_session_node("ws", "c-0");
    assert!(http.session_children("ws", "root").is_empty());
    assert!(http.session_children("ws", "c-0").is_empty());
}

#[cfg(test)]
#[test]
fn archived_flags_do_not_fill_capacity_with_unarchived_sessions() {
    let http = Http::new().unwrap();
    let read = http.begin_session_archive_read();
    // Simulate >11k unarchived subsessions followed by archived roots: unarchived rows must not
    // consume slots or prevent recording archived flags.
    let active_batch: Vec<(String, bool)> = (0..12_000)
        .map(|i| (format!("ses_sub_{i}"), false))
        .collect();
    http.record_archived_flags("ws", &read, active_batch);
    http.record_archived_flags(
        "ws",
        &read,
        [
            ("ses_arch_1".to_owned(), true),
            ("ses_arch_2".to_owned(), true),
        ],
    );
    assert!(http.is_session_archived("ws", "ses_arch_1"));
    assert!(http.is_session_archived("ws", "ses_arch_2"));
    assert!(!http.is_session_archived("ws", "ses_sub_0"));
    // Unarchiving clears the stored flag cleanly.
    http.record_archived_flags("ws", &read, [("ses_arch_1".to_owned(), false)]);
    assert!(!http.is_session_archived("ws", "ses_arch_1"));
    assert!(http.is_session_archived("ws", "ses_arch_2"));
}

#[cfg(test)]
#[test]
fn an_older_archive_read_cannot_revert_a_restore_or_a_new_catalogue_observation() {
    let http = Http::new().unwrap();
    let inventory = http.begin_session_archive_read();
    http.set_session_archived_flag("ws", "id", false);
    http.record_archived_flags(
        "ws",
        &inventory,
        [("id".into(), true), ("unseen".into(), true)],
    );
    assert!(!http.is_session_archived("ws", "id"));
    assert!(http.is_session_archived("ws", "unseen"));

    let search = http.begin_session_archive_read();
    let latest = http.begin_session_archive_read();
    http.record_archived_flags("ws", &latest, [("id".into(), true)]);
    drop(latest);
    http.record_archived_flags("ws", &search, [("id".into(), false)]);
    assert!(http.is_session_archived("ws", "id"));
}

#[cfg(test)]
#[test]
fn session_meta_records_directory_and_updated_and_clears_on_remove() {
    let http = Http::new().unwrap();
    http.record_session_meta(
        "ws",
        [
            ("root".to_owned(), "D:/repo".to_owned(), 1_000),
            ("child".to_owned(), "D:/repo-wt".to_owned(), 2_000),
        ],
    );
    http.record_session_children(
        "ws",
        [ChildSession {
            id: "child".into(),
            title: "Child".into(),
            parent_id: "root".into(),
            updated: 2_000,
        }],
    );
    assert_eq!(
        http.session_directory("ws", "root").as_deref(),
        Some("D:/repo")
    );
    assert_eq!(http.session_updated("ws", "root"), 1_000);
    assert_eq!(
        http.session_directory("ws", "child").as_deref(),
        Some("D:/repo-wt")
    );
    // Subsequent updates refresh directory and advance updated timestamp.
    http.record_session_meta(
        "ws",
        [("root".to_owned(), "D:/repo-moved".to_owned(), 1_500)],
    );
    assert_eq!(
        http.session_directory("ws", "root").as_deref(),
        Some("D:/repo-moved")
    );
    assert_eq!(http.session_updated("ws", "root"), 1_500);
    // Removing root prunes metadata for root and its child.
    http.remove_session_node("ws", "root");
    assert!(http.session_directory("ws", "root").is_none());
    assert_eq!(http.session_updated("ws", "root"), 0);
    assert!(http.session_directory("ws", "child").is_none());
}

#[cfg(test)]
#[test]
fn session_parent_index_tracks_reparent_rename_remove_and_filter_snapshot() {
    let http = Http::new().unwrap();
    let v0 = http.session_meta_version();
    let iv0 = http.interrupted_sessions_version();
    http.record_session_meta(
        "ws",
        [
            ("p1".to_owned(), "D:/repo".to_owned(), 10),
            ("c1".to_owned(), "D:/repo".to_owned(), 20),
        ],
    );
    assert!(http.session_meta_version() > v0);
    http.set_session_interrupted_boundary("ws", "c1", Some(42));
    assert!(http.interrupted_sessions_version() > iv0);
    assert!(http.has_interrupted_sessions("ws"));
    assert_eq!(http.session_interrupted_boundary("ws", "c1"), Some(42));

    http.record_session_children(
        "ws",
        [ChildSession {
            id: "c1".into(),
            title: "Original".into(),
            parent_id: "p1".into(),
            updated: 20,
        }],
    );
    assert_eq!(http.session_parent_id("ws", "c1").as_deref(), Some("p1"));
    assert!(http.has_session_node("ws", "c1"));
    assert_eq!(
        http.session_child_title("ws", "c1").as_deref(),
        Some("Original")
    );

    // Reparent c1 from p1 to p2 and verify both parent_of and by_parent stay in sync.
    http.record_session_children(
        "ws",
        [ChildSession {
            id: "c1".into(),
            title: "Moved".into(),
            parent_id: "p2".into(),
            updated: 30,
        }],
    );
    assert_eq!(http.session_parent_id("ws", "c1").as_deref(), Some("p2"));
    assert!(http.session_children("ws", "p1").is_empty());
    assert_eq!(http.session_children("ws", "p2").len(), 1);
    http.rename_session_node("ws", "c1", "Renamed");
    assert_eq!(
        http.session_child_title("ws", "c1").as_deref(),
        Some("Renamed")
    );

    let (archived, children, meta) = http.project_session_filter_snapshot("ws");
    assert!(archived.is_empty());
    assert_eq!(children.get("p2").map(Vec::len), Some(1));
    assert_eq!(meta.get("c1").map(|m| m.updated), Some(20));

    http.remove_session_node("ws", "p2");
    assert!(http.session_parent_id("ws", "c1").is_none());
    assert!(!http.has_session_node("ws", "c1"));
    assert!(!http.has_interrupted_sessions("ws"));
}

#[cfg(test)]
#[test]
fn record_session_meta_with_times_preserves_and_backfills_created() {
    let http = Http::new().unwrap();
    assert!(http.record_session_meta_with_times("ws", [("s1".into(), "/repo".into(), 200, 100)]));
    // A later update without `created` keeps the recorded creation timestamp.
    assert!(http.record_session_meta("ws", [("s1".into(), "/repo".into(), 300)]));
    assert!(!http.record_session_meta("ws", [("s1".into(), "/repo".into(), 250)]));
    assert!(!http.record_session_meta("ws", [("s1".into(), "/repo".into(), 300)]));
    let (_, _, meta) = http.project_session_filter_snapshot("ws");
    assert_eq!(
        meta.get("s1").map(|m| (m.updated, m.created)),
        Some((300, 100))
    );
    assert_eq!(
        http.session_updated_for_ids("ws", ["s1", "missing"]),
        [("s1".into(), 300)].into()
    );
    // Older page backfills missing `created` without lowering `updated`.
    assert!(http.record_session_meta("ws", [("s2".into(), "/repo".into(), 400)]));
    assert!(http.record_session_meta_with_times("ws", [("s2".into(), "/old".into(), 250, 120)]));
    let (_, _, meta) = http.project_session_filter_snapshot("ws");
    assert_eq!(
        meta.get("s2")
            .map(|m| (m.directory.as_str(), m.updated, m.created)),
        Some(("/repo", 400, 120))
    );
    // Older page backfills empty directory from a locationless live event without lowering `updated`.
    assert!(http.record_session_meta("ws", [("s3".into(), String::new(), 500)]));
    assert!(
        http.record_session_meta_with_times("ws", [("s3".into(), "/repo/wt".into(), 450, 100)])
    );
    let (_, _, meta) = http.project_session_filter_snapshot("ws");
    assert_eq!(
        meta.get("s3")
            .map(|m| (m.directory.as_str(), m.updated, m.created)),
        Some(("/repo/wt", 500, 100))
    );
}

#[cfg(test)]
#[test]
fn replace_session_children_keeps_parent_of_in_sync() {
    let http = Http::new().unwrap();
    http.record_session_children(
        "ws",
        [
            ChildSession {
                id: "stale".into(),
                title: "Stale".into(),
                parent_id: "root-old".into(),
                updated: 10,
            },
            ChildSession {
                id: "kept".into(),
                title: "Before".into(),
                parent_id: "root-old".into(),
                updated: 20,
            },
        ],
    );
    assert_eq!(
        http.session_parent_id("ws", "stale").as_deref(),
        Some("root-old")
    );
    assert_eq!(
        http.session_parent_id("ws", "kept").as_deref(),
        Some("root-old")
    );

    let v_before = http.session_children_version();
    // Replace drops `stale`, reparents `kept`, and deduplicates a reparented `moved` inside one batch.
    http.replace_session_children(
        "ws",
        [
            ChildSession {
                id: "kept".into(),
                title: "After".into(),
                parent_id: "root-new".into(),
                updated: 30,
            },
            ChildSession {
                id: "moved".into(),
                title: "First parent".into(),
                parent_id: "root-a".into(),
                updated: 40,
            },
            ChildSession {
                id: "moved".into(),
                title: "Second parent".into(),
                parent_id: "root-b".into(),
                updated: 50,
            },
        ],
    );
    assert!(http.session_children_version() > v_before);
    assert!(http.session_parent_id("ws", "stale").is_none());
    assert!(!http.has_session_node("ws", "stale"));
    assert_eq!(
        http.session_parent_id("ws", "kept").as_deref(),
        Some("root-new")
    );
    assert_eq!(
        http.session_parent_id("ws", "moved").as_deref(),
        Some("root-b")
    );
    assert!(http.session_children("ws", "root-old").is_empty());
    assert!(http.session_children("ws", "root-a").is_empty());
    assert_eq!(http.session_children("ws", "root-new").len(), 1);
    assert_eq!(http.session_children("ws", "root-b").len(), 1);

    // Replacing with an empty set clears project children and parent_of cleanly.
    http.replace_session_children("ws", std::iter::empty());
    assert!(http.session_parent_id("ws", "kept").is_none());
    assert!(http.session_parent_id("ws", "moved").is_none());
    assert!(http.session_children("ws", "root-new").is_empty());
}

#[cfg(test)]
#[test]
fn archived_sessions_total_flags_tracks_adds_duplicates_unarchives_and_removals() {
    let http = Http::new().unwrap();
    let read = http.begin_session_archive_read();
    let total = || http.6.archived_sessions.lock().unwrap().total_flags();
    let project_count = || http.6.archived_sessions.lock().unwrap().project_count();

    assert_eq!(total(), 0);
    assert_eq!(project_count(), 0);

    http.record_archived_flags(
        "ws-a",
        &read,
        [
            ("s1".into(), true),
            ("s2".into(), true),
            ("s1".into(), true),
        ],
    );
    assert_eq!(total(), 2);
    assert_eq!(project_count(), 1);

    // Duplicate across repeated call and unarchived entry for unknown id do not inflate total_flags.
    http.set_session_archived_flag("ws-a", "s1", true);
    http.set_session_archived_flag("ws-a", "never-archived", false);
    assert_eq!(total(), 2);

    // Second project adds independently.
    http.set_session_archived_flag("ws-b", "s3", true);
    assert_eq!(total(), 3);
    assert_eq!(project_count(), 2);

    // Unarchiving and removing decrement total_flags and drop empty project buckets.
    http.set_session_archived_flag("ws-b", "s3", false);
    assert_eq!(total(), 2);
    assert_eq!(project_count(), 1);

    http.remove_session_archived_flag("ws-a", "s1");
    http.remove_session_archived_flag("ws-a", "s1");
    assert_eq!(total(), 1);

    http.remove_session_archived_flag("ws-a", "s2");
    assert_eq!(total(), 0);
    assert_eq!(project_count(), 0);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_http_requests_gzip_and_decompresses_json_response() {
    use flate2::{Compression, write::GzEncoder};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let mut saw_gzip = Vec::new();
        for compressed in [true, false] {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            let mut accept_encoding = String::new();
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("accept-encoding")
                {
                    accept_encoding = value.trim().to_ascii_lowercase();
                }
            }
            saw_gzip.push(accept_encoding.contains("gzip"));
            let payload = if compressed {
                r#"{"ok":true,"encoding":"gzip"}"#
            } else {
                r#"{"ok":true,"encoding":"identity"}"#
            };
            if compressed {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(payload.as_bytes()).unwrap();
                let gz = encoder.finish().unwrap();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    gz.len()
                );
                socket.write_all(head.as_bytes()).unwrap();
                socket.write_all(&gz).unwrap();
            } else {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                socket.write_all(head.as_bytes()).unwrap();
                socket.write_all(payload.as_bytes()).unwrap();
            }
            socket.flush().unwrap();
        }
        saw_gzip
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let http = Http::for_endpoint(&address).unwrap();
        let gz: serde_json::Value = http
            .get(format!("{address}api/test"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(gz, serde_json::json!({"ok": true, "encoding": "gzip"}));

        let plain: serde_json::Value = http
            .get(format!("{address}api/test"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            plain,
            serde_json::json!({"ok": true, "encoding": "identity"})
        );
    });
    assert_eq!(server.join().unwrap(), vec![true, true]);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn http_local_endpoint_distinguishes_loopback_remote_and_relayed() {
    assert!(
        Http::for_endpoint("http://127.0.0.1:9898/")
            .unwrap()
            .is_local_endpoint()
    );
    assert!(
        Http::for_endpoint("http://localhost:9898/")
            .unwrap()
            .is_local_endpoint()
    );
    assert!(
        Http::for_endpoint("http://[::1]:9898/")
            .unwrap()
            .is_local_endpoint()
    );
    assert!(
        !Http::for_endpoint("https://remote.example.com:9898/")
            .unwrap()
            .is_local_endpoint()
    );
    assert!(
        !Http::for_endpoint("http://192.168.1.10:9898/")
            .unwrap()
            .is_local_endpoint()
    );

    let local = Http::for_endpoint("http://127.0.0.1:9898/").unwrap();
    let relayed = local.for_relay(
        "http://127.0.0.1:9898/api/backends/ssh-1/".into(),
        reqwest::header::HeaderValue::from_static("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        None,
    );
    assert!(relayed.relayed());
    assert!(!relayed.is_local_endpoint());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_http_retries_get_and_head_once_on_stale_keepalive_eof_and_never_retries_post() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let connections = Arc::new(AtomicUsize::new(0));
        let post_hits = Arc::new(AtomicUsize::new(0));
        let server = tokio::spawn({
            let connections = Arc::clone(&connections);
            let post_hits = Arc::clone(&post_hits);
            async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let post_hits = Arc::clone(&post_hits);
                    connections.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut reqs_on_socket = 0usize;
                        loop {
                            let mut head = Vec::new();
                            let mut byte = [0u8; 1];
                            while !head.ends_with(b"\r\n\r\n") {
                                match socket.read(&mut byte).await {
                                    Ok(1) => head.push(byte[0]),
                                    _ => return,
                                }
                            }
                            reqs_on_socket += 1;
                            let head_lc = String::from_utf8_lossy(&head).to_ascii_lowercase();
                            if head_lc.starts_with("post ") {
                                post_hits.fetch_add(1, Ordering::SeqCst);
                            }
                            if reqs_on_socket == 1 {
                                let reply = if head_lc.starts_with("head ") {
                                    "HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: keep-alive\r\n\r\n"
                                } else {
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: keep-alive\r\n\r\n{\"ok\":true}"
                                };
                                if socket.write_all(reply.as_bytes()).await.is_err()
                                    || socket.flush().await.is_err()
                                {
                                    return;
                                }
                                continue;
                            }
                            drop(socket);
                            return;
                        }
                    });
                }
            }
        });

        let http = Http::for_endpoint(&address).unwrap();
        let url = format!("{address}api/health");

        // Prime socket #1 with initial GET.
        let first: serde_json::Value = http
            .get(&url)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(first, serde_json::json!({"ok": true}));
        assert_eq!(connections.load(Ordering::SeqCst), 1);

        // Second GET reuses socket #1, hits stale peer EOF, retries once on fresh socket #2, and succeeds.
        let retried: serde_json::Value = http
            .get(&url)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(retried, serde_json::json!({"ok": true}));
        assert_eq!(connections.load(Ordering::SeqCst), 2);

        // HEAD reuses socket #2, hits stale peer EOF, retries once on fresh socket #3, and succeeds.
        let head = http.head(&url).send().await.unwrap();
        assert_eq!(head.status(), reqwest::StatusCode::OK);
        let _ = head.bytes().await.unwrap();
        assert_eq!(connections.load(Ordering::SeqCst), 3);

        // POST reuses socket #3, hits stale peer EOF, and must NEVER retry.
        let err = http
            .post(&url)
            .body("{}")
            .send()
            .await
            .expect_err("POST must never retry on closed reused socket");
        assert!(super::request::is_stale_reused_socket_error(&err));
        assert_eq!(post_hits.load(Ordering::SeqCst), 1);
        assert_eq!(connections.load(Ordering::SeqCst), 3);

        server.abort();
    });
}
