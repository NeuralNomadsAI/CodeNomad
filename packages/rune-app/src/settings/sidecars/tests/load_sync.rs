use super::*;

#[test]
fn sse_event_before_initial_load_never_marks_sidecars_loaded() {
    let mut cache = SharedSideCars::default();
    assert!(!cache.loaded());
    let changed = cache.apply_event(WorkspaceEvent::SidecarUpdated(SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: false,
        prefix_mode: PrefixMode::Strip,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    }));
    assert!(!changed);
    assert!(!cache.loaded());
    assert!(cache.items().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_read_settles_with_the_events_received_while_it_ran_and_lists_only_when_settled() {
    let sidecar = |id: &str| SideCar {
        id: id.into(),
        name: id.into(),
        port: 4000,
        insecure: false,
        prefix_mode: PrefixMode::Strip,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    };
    let ids = |cache: &SharedSideCars, backend| {
        cache
            .listed(backend)
            .map(|items| items.iter().map(|i| i.id.clone()).collect::<Vec<_>>())
    };
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut cache = SharedSideCars::default();
    cache.owner = Some(backend.client_id.clone());
    let read = |cache: &mut SharedSideCars, seq| {
        let (tx, rx) = bounded(1);
        cache.loading = true;
        cache.flight = Some((LoadStamp::for_backend(&backend, seq), rx));
        tx
    };

    // First read: the server answered with "docs" before the removal reached this window.
    let tx = read(&mut cache, 1);
    cache.apply_event(WorkspaceEvent::SidecarRemoved { id: "docs".into() });
    assert_eq!(
        ids(&cache, &backend),
        None,
        "nothing is listed before a read settles"
    );
    tx.try_send(complete_read(vec![sidecar("docs"), sidecar("api")]))
        .ok()
        .unwrap();
    cache.poll(Some(&backend));
    assert_eq!(ids(&cache, &backend), Some(vec!["api".into()]));

    // A later read: an older update delivered while it ran never overrides its answer.
    let tx = read(&mut cache, 2);
    assert_eq!(
        ids(&cache, &backend),
        None,
        "a pending refresh lists nothing"
    );
    let mut older = sidecar("api");
    older.name = "before the edit".into();
    cache.apply_event(WorkspaceEvent::SidecarUpdated(older));
    tx.try_send(complete_read(vec![sidecar("api")]))
        .ok()
        .unwrap();
    cache.poll(Some(&backend));
    assert_eq!(cache.listed(&backend).unwrap()[0].name, "api");

    // A read from an earlier connection of the host asks for one fresh read.
    let later = crate::backend::Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
    assert!(!cache.stale_for(&backend));
    assert!(cache.stale_for(&later));
    assert_eq!(ids(&cache, &later), None);

    // A failed refresh lists nothing until the next successful one.
    let tx = read(&mut cache, 3);
    tx.try_send(Err("HTTP 401".into())).ok().unwrap();
    cache.poll(Some(&backend));
    assert_eq!(ids(&cache, &backend), None);
}

#[test]
fn ensure_loaded_parks_after_error_until_forced_or_reset() {
    let mut cache = SharedSideCars::default();
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    // Simulate a completed failed fetch for this owner.
    cache.owner = Some(backend.client_id.clone());
    cache.parked = true;
    cache.error = Some("HTTP 500".into());

    assert!(
        !cache.ensure_loaded(Some(&backend), None, false),
        "non-forced ensure_loaded must park after a failed load instead of spinning"
    );
    assert!(cache.flight.is_none());
    assert_eq!(cache.error(), Some("HTTP 500"));

    // Dropping the backend (e.g. auth loss or disconnect) resets cached error and items.
    cache.items.push(SideCar {
        id: "docs".into(),
        name: "Docs".into(),
        port: 4000,
        insecure: false,
        prefix_mode: PrefixMode::Strip,
        status: SideCarStatus::Running,
        created_at: "t".into(),
        updated_at: "t".into(),
    });
    assert!(!cache.ensure_loaded(None, None, false));
    assert!(cache.items().is_empty());
    assert!(cache.error().is_none());
    assert!(!cache.loaded());
    assert!(!cache.parked());

    // Preferences::poll with authentication_required or unattested backend never starts a fetch
    // or ping-pongs with Home's ensure_sidecars_loaded.
    let mut prefs = Preferences::default();
    prefs.backend = Some(backend);
    prefs.require_authentication();
    assert!(prefs.sidecars_backend().is_none());
    let mut section = SideCarsSection::default();
    assert!(
        !section.poll(&mut prefs, true),
        "Preferences SideCarsSection::poll must not fetch while authentication_required is true"
    );
    assert!(prefs.sidecars.flight.is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn force_refresh_while_load_in_flight_coalesces_into_trailing_refresh_preserving_optimistic_mutation()
 {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let release_first = Arc::new(AtomicBool::new(false));
    let get_count = Arc::new(AtomicUsize::new(0));
    let release_srv = release_first.clone();
    let count_srv = get_count.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let n = count_srv.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                while !release_srv.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            let body = if n == 1 {
                serde_json::json!({ "sidecars": [] }).to_string()
            } else {
                serde_json::json!({
                    "sidecars": [{
                        "id": "storybook",
                        "kind": "port",
                        "name": "Storybook",
                        "port": 6006,
                        "insecure": false,
                        "prefixMode": "strip",
                        "status": "running",
                        "createdAt": "2026-01-01T00:00:00Z",
                        "updatedAt": "2026-01-01T00:00:00Z"
                    }]
                })
                .to_string()
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let mut cache = SharedSideCars::default();
    assert!(cache.ensure_loaded(Some(&backend), None, false));
    assert!(cache.loading());

    // While GET #1 is still in flight, a forced refresh + optimistic upsert sets trailing_refresh.
    assert!(!cache.ensure_loaded(Some(&backend), None, true));
    cache.upsert(SideCar {
        id: "storybook".into(),
        name: "Storybook".into(),
        port: 6006,
        insecure: false,
        prefix_mode: PrefixMode::Strip,
        status: SideCarStatus::Running,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    });
    release_first.store(true, Ordering::SeqCst);

    // Poll until GET #1 completes -> must keep optimistic item AND immediately start GET #2.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while get_count.load(Ordering::SeqCst) < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "trailing refresh GET #2 never started"
        );
        if cache.poll(Some(&backend)) {
            assert_eq!(
                cache.items().len(),
                1,
                "stale pre-mutation GET #1 must not wipe optimistic SideCar while trailing refresh runs"
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    // Wait for authoritative GET #2 to settle.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while cache.loading() {
        assert!(
            std::time::Instant::now() < deadline,
            "trailing refresh GET #2 never finished"
        );
        cache.poll(Some(&backend));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(cache.loaded());
    assert_eq!(cache.items().len(), 1);
    assert_eq!(cache.items()[0].id, "storybook");
}
