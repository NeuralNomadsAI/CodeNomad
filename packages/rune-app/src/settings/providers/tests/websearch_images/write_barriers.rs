use super::*;
use crate::platform;
use serde_json::json;

#[test]
fn write_barrier_survives_project_switch_and_window_reopen() {
    platform::block_on(async {
        let storage_on = Arc::new(Mutex::new(false));
        let put_arrived = Arc::new(tokio::sync::Notify::new());
        let release_put = Arc::new(tokio::sync::Notify::new());
        let storage_srv = storage_on.clone();
        let arrived_srv = put_arrived.clone();
        let release_srv = release_put.clone();
        let server = MockServer::start_async(move |method, path, _| {
            let storage = storage_srv.clone();
            let arrived = arrived_srv.clone();
            let release = release_srv.clone();
            async move {
                match (method.as_str(), path.as_str()) {
                    ("GET", p)
                        if p.ends_with("/instance/api/provider")
                            || p.ends_with("/instance/api/model")
                            || p.ends_with("/instance/api/integration")
                            || p.ends_with("/instance/api/websearch/provider") =>
                    {
                        (
                            200,
                            "application/json",
                            json!({"location": {"directory": "/repo"}, "data": []}).to_string(),
                        )
                    }
                    ("GET", p) if p.contains("/image-settings") => {
                        let on = *storage.lock().unwrap();
                        (
                            200,
                            "application/json",
                            json!({
                                "location": {"directory": "/repo"},
                                "generation": {"global": true, "effective": true, "models": []},
                                "mediaStorage": {"global": on, "effective": on}
                            })
                            .to_string(),
                        )
                    }
                    ("PUT", "/api/workspaces/ws1/image-settings") => {
                        arrived.notify_one();
                        release.notified().await;
                        *storage.lock().unwrap() = true;
                        (200, "application/json", json!({"ok": true}).to_string())
                    }
                    _ => (
                        404,
                        "application/json",
                        json!({"message": "Not Found"}).to_string(),
                    ),
                }
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;
        click_disclosure(&mut rt, 2);
        pump(&mut rt, "images-load", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;
        let initial_gets = server
            .log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "GET" && p.contains("/image-settings"))
            .count();

        // Start a slow PUT on ws1 and wait until the server receives it.
        click(&mut rt, "images-storage-switch");
        put_arrived.notified().await;

        // Switch project A -> B -> A while PUT is still in flight.
        rt.update(|s, _| {
            if let Some(target) = &mut s.target {
                target.workspace = "ws2".into();
            }
        });
        for _ in 0..4 {
            rt.update(|s, tx| {
                s.catalog.poll(
                    s.target.as_ref(),
                    0.0,
                    Some(&s.wake),
                    tx,
                    true,
                    |s: &mut Harness| &mut s.catalog,
                );
            });
            rt.frame(0.02);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        rt.update(|s, _| {
            if let Some(target) = &mut s.target {
                target.workspace = "ws1".into();
            }
        });
        for _ in 0..4 {
            rt.update(|s, tx| {
                s.catalog.poll(
                    s.target.as_ref(),
                    0.0,
                    Some(&s.wake),
                    tx,
                    true,
                    |s: &mut Harness| &mut s.catalog,
                );
            });
            rt.frame(0.02);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Recreate a fresh Preferences window while PUT is still in flight.
        let mut rt2 = new_runtime(&server.base);
        pump(&mut rt2, "rt2-models", |h| h.catalog.models_settled()).await;
        click_disclosure(&mut rt2, 2);
        for _ in 0..4 {
            rt2.update(|s, tx| {
                s.catalog.poll(
                    s.target.as_ref(),
                    0.0,
                    Some(&s.wake),
                    tx,
                    true,
                    |s: &mut Harness| &mut s.catalog,
                );
            });
            rt2.frame(0.02);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // No replacement GET and no second PUT may have started while the barrier is held.
        let (gets_during_write, puts_during_write) = {
            let log = server.log.lock().unwrap();
            (
                log.iter()
                    .filter(|(m, p, _)| m == "GET" && p.contains("/image-settings"))
                    .count(),
                log.iter()
                    .filter(|(m, p, _)| m == "PUT" && p.contains("/image-settings"))
                    .count(),
            )
        };
        assert_eq!(gets_during_write, initial_gets);
        assert_eq!(puts_during_write, 1);

        // Release the PUT: both runtimes wake up and load the post-write snapshot.
        release_put.notify_waiters();
        pump(&mut rt, "rt1-after-barrier", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;
        pump(&mut rt2, "rt2-after-barrier", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;
        assert!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| m == "GET" && p.contains("/image-settings"))
                .count()
                >= initial_gets + 2
        );
    });
}

#[test]
fn session_move_revokes_write_authority_and_barrier_tracks_exact_write_id() {
    // Barrier per-operation outcome and per-workspace error isolation.
    let wake: rune::Waker = Arc::new(|| {});
    let base = "http://127.0.0.1:1/barrier-exact-id-test/";
    let obs_a = write_barrier::next_observer();
    let obs_b = write_barrier::next_observer();
    let g1 = write_barrier::try_begin(
        write_barrier::Domain::WebSearch,
        base,
        "ws-a",
        obs_a,
        wake.clone(),
    )
    .unwrap();
    let id1 = g1.id();
    g1.finish(false);
    let g2 = write_barrier::try_begin(
        write_barrier::Domain::WebSearch,
        base,
        "ws-b",
        obs_b,
        wake.clone(),
    )
    .unwrap();
    let id2 = g2.id();
    g2.finish(true);
    assert_eq!(
        write_barrier::settled_status(write_barrier::Domain::WebSearch, base, id1),
        Some(false)
    );
    assert_eq!(
        write_barrier::settled_status(write_barrier::Domain::WebSearch, base, id2),
        Some(true)
    );
    let seen_a = write_barrier::observe(
        write_barrier::Domain::WebSearch,
        base,
        "ws-a",
        obs_a,
        true,
        &wake,
    );
    assert!(seen_a.unseen_error);

    platform::block_on(async {
        let dir = Arc::new(Mutex::new(("/repo/a".to_owned(), false)));
        let dir_srv = dir.clone();
        let server = MockServer::start(move |method, path, _| {
            let (current_dir, fail_reads) = dir_srv.lock().unwrap().clone();
            match (method, path) {
                ("GET", "/workspaces/ws1/instance/api/provider")
                | ("GET", "/workspaces/ws1/instance/api/model") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": current_dir}, "data": []}).to_string(),
                ),
                ("GET", "/workspaces/ws1/instance/api/integration")
                | ("GET", "/workspaces/ws1/instance/api/websearch/provider") => (
                    200,
                    "application/json",
                    json!({"location": {"directory": current_dir}, "data": []}).to_string(),
                ),
                ("GET", p) if p.starts_with("/api/workspaces/ws1/image-settings") => {
                    if fail_reads {
                        return (
                            503,
                            "application/json",
                            json!({"error": "Unavailable"}).to_string(),
                        );
                    }
                    (
                        200,
                        "application/json",
                        json!({
                            "location": {"directory": current_dir},
                            "generation": {"global": true, "effective": true, "models": []},
                            "mediaStorage": {"global": false, "effective": false}
                        })
                        .to_string(),
                    )
                }
                ("PUT", "/api/workspaces/ws1/image-settings") => {
                    (200, "application/json", json!({"ok": true}).to_string())
                }
                _ => (
                    404,
                    "application/json",
                    json!({"message": "Not Found"}).to_string(),
                ),
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "models-load", |h| h.catalog.models_settled()).await;
        click_disclosure(&mut rt, 2);
        pump(&mut rt, "images-load-a", |h| {
            let img = h.catalog.images.borrow();
            img.has_snapshot() && img.is_idle()
        })
        .await;

        // Move session while post-move read fails: write authority must stay revoked.
        *dir.lock().unwrap() = ("/repo/b".into(), true);
        rt.update(|s, _| {
            if let Some(target) = &mut s.target {
                target.invalidate_location();
            }
        });
        pump(&mut rt, "post-move-failed", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;
        click(&mut rt, "images-storage-switch");
        rt.frame(0.02);
        assert_eq!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .filter(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/image-settings")
                .count(),
            0
        );

        // Once Refresh confirms /repo/b, writes are admitted and target /repo/b.
        dir.lock().unwrap().1 = false;
        click(&mut rt, "images-refresh");
        pump(&mut rt, "post-move-confirmed", |h| {
            h.catalog.images.borrow().is_idle()
        })
        .await;
        click(&mut rt, "images-storage-switch");
        pump(&mut rt, "write-on-b", |h| {
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/image-settings")
                && h.catalog.images.borrow().is_idle()
        })
        .await;
        let put_body = server
            .log
            .lock()
            .unwrap()
            .iter()
            .find(|(m, p, _)| m == "PUT" && p == "/api/workspaces/ws1/image-settings")
            .unwrap()
            .2
            .clone();
        assert!(put_body.contains("/repo/b"));
    });
}
