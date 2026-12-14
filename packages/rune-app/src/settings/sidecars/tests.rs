use super::*;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod audit;
#[cfg(not(target_arch = "wasm32"))]
use crate::strings::with_locale;
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::bounded;
use codenomad_client::{sidecars::SideCarStatus, transport::WorkspaceEvent};
#[cfg(not(target_arch = "wasm32"))]
use rune::{Env, Runtime};
#[cfg(not(target_arch = "wasm32"))]
use rune_theme_codenomad::layout;
#[cfg(not(target_arch = "wasm32"))]
use std::{cell::RefCell, rc::Rc};

#[cfg(not(target_arch = "wasm32"))]
struct Harness {
    section: SideCarsSection,
    shared: Rc<RefCell<Preferences>>,
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn selected_server_owns_sidecar_list_edits_and_preview() {
    use crate::settings::opencode::remote::{ServersSupport, Target};
    use serde_json::json;
    let server = crate::launcher::view::sidecars_tests::CrudMockServer::start(vec![json!({
        "id":"docs","name":"Remote Docs","port":4000,"kind":"port","status":"running",
        "prefixMode":"strip","insecure":false,"createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"
    })]);
    let mut prefs = Preferences::default();
    prefs.backend = Some(server.backend.clone());
    prefs.main_wake = Some(std::sync::Arc::new(|| {}));
    prefs.fixture_config_doc(json!({"settings":{"multiBackend":true}}));
    prefs.fixture_state(json!({"remoteServers":[{
        "id":"studio","name":"Studio","baseUrl":"https://studio.example:9898","skipTlsVerify":false
    }]}));
    prefs.sidecar_request = Some(Target::Remote("studio".into()));
    let shared = Rc::new(RefCell::new(prefs));
    let mut rt = Runtime::new(
        Harness {
            section: SideCarsSection::default(),
            shared: shared.clone(),
        },
        |h, cx| {
            layout::render(cx, |_| {
                with_locale("en", || {
                    let mut layers = Vec::new();
                    use rune_theme_codenomad::settings as chrome;
                    let body = chrome::with_stacked(true, || {
                        chrome::with_legacy_scale(|| {
                            h.section.target_view(
                                &h.shared,
                                ServersSupport::Usable,
                                &mut layers,
                                true,
                                true,
                                |h: &mut Harness| &mut h.section,
                            )
                        })
                    });
                    layout::with_overlays(body, layers)
                })
            })
        },
        (360.0, 980.0),
        Env::new(true, 1.0),
    );
    let settle = |rt: &mut Runtime<Harness>| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            rt.update(|h, _| {
                h.section
                    .poll_target(&mut h.shared.borrow_mut(), ServersSupport::Usable, true);
            });
            rt.frame(0.05);
            let prefs = shared.borrow();
            let cache = prefs.managed_sidecars();
            let backend = prefs.managed_backend();
            if backend.is_some_and(|b| cache.listed(b).is_some()) && !rt.state.section.busy() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "loading={}, error={:?}, verified={}, connected={}, requests={:?}",
                cache.loading(),
                cache.error(),
                backend.is_some_and(crate::settings::ServerOwner::backend_verified),
                rt.state
                    .section
                    .watch
                    .as_ref()
                    .is_some_and(|w| w.is_connected()),
                server.requests.lock().unwrap()
            );
            drop(prefs);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    settle(&mut rt);
    assert!(rt.find("sidecars-server-trigger").is_some());
    let elements = rt.elements();
    let endpoint = elements
        .iter()
        .find(|e| e.text.as_deref() == Some("https://127.0.0.1:4000"))
        .unwrap()
        .rect;
    let preview = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("sidecar-open-preview-docs"))
        .unwrap()
        .rect;
    assert!(
        endpoint[1] + endpoint[3] <= preview[1],
        "the endpoint must stay visible above the actions: {endpoint:?} {preview:?}"
    );
    assert!(rt.find("sidecar-open-external-docs").is_none());
    assert!(rt.find("sidecars-direct-https-switch").is_none());
    let click = |rt: &mut Runtime<Harness>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.05);
    };
    click(&mut rt, "sidecar-open-preview-docs");
    let pending = shared
        .borrow_mut()
        .managed_sidecars_mut()
        .take_pending_open()
        .unwrap();
    assert!(pending.backend.client.relayed());
    assert_eq!(pending.sidecar.name, "Remote Docs");
    // The main window opened this tab through a separate admission of Studio.
    let profile = shared.borrow().remote_servers().remove(0);
    let tab_backend = crate::platform::block_on(
        codenomad_client::settings::servers::admit_profile(&server.backend, &profile),
    )
    .unwrap();
    assert_ne!(tab_backend.client_id, pending.backend.client_id);
    let mut main = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(server.backend.clone());
    launcher.server_id = Some("srv-crud".into());
    main.screen = crate::Screen::Launcher(Box::new(launcher));
    main.settings.shared = shared.clone();
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    main.workspace = Some(ui);
    let mut tx = rune::Tx::default();
    assert!(crate::workspace::open_remote_sidecar_in_tab(
        &mut main,
        pending.sidecar,
        tab_backend.clone(),
        &mut tx,
    ));
    let key = crate::workspace::active_sidecar_tab_key(&main).unwrap();
    crate::workspace::new_tab(&mut main, &mut tx);
    click(&mut rt, "sidecar-edit-docs");
    rt.update(|h, _| h.section.port = TextEdit::new("4500"));
    rt.frame(0.05);
    click(&mut rt, "sidecars-form-submit");
    settle(&mut rt);
    assert_eq!(shared.borrow().managed_sidecars().items()[0].port, 4500);
    assert!(shared.borrow().sidecars.items().is_empty());
    assert!(server.requests.lock().unwrap().iter().any(
        |(method, path, _)| method == "PUT" && path == "/api/backends/studio/api/sidecars/docs"
    ));
    // Defer the blank home-launcher tab's periodic SideCar refresh so the Studio-only request assertion below stays scoped to Settings traffic.
    main.settings.sidecar_refresh =
        Some(codenomad_client::runtime::Instant::now() + std::time::Duration::from_secs(60));
    crate::settings::poll(&mut main, &mut tx);
    crate::workspace::select(&mut main, &key, &mut tx);
    let preview = main.preview.active_sidecar.as_ref().unwrap();
    assert_eq!(preview.backend.client_id, tab_backend.client_id);
    assert_eq!(preview.sidecar.port, 4500);
    rt.update(|h, _| {
        let prefs = h.shared.borrow();
        let backend = prefs.managed_backend().unwrap();
        h.section.record_form_binding(Some((
            crate::settings::ServerOwner::from_backend(backend),
            prefs.binding_epoch(),
        )));
        h.section.name = TextEdit::new("Monitor");
        h.section.port = TextEdit::new("4400");
    });
    rt.frame(0.05);
    click(&mut rt, "sidecars-form-submit");
    settle(&mut rt);
    assert_eq!(shared.borrow().managed_sidecars().items().len(), 2);
    click(&mut rt, "sidecar-delete-monitor");
    settle(&mut rt);
    assert_eq!(shared.borrow().managed_sidecars().items().len(), 1);
    rt.state.section.close();
    server.store.lock().unwrap().clear();
    settle(&mut rt);
    assert!(shared.borrow().managed_sidecars().items().is_empty());
    assert!(
        server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, path, _)| path.contains("/api/sidecars"))
            .all(|(_, path, _)| path.starts_with("/api/backends/studio/"))
    );
    // A read that disagrees with a pending delete blocks only the originating server.
    {
        let mut prefs = shared.borrow_mut();
        let backend = prefs.managed_backend().unwrap();
        let write = UncertainSideCarWrite {
            section: Rc::downgrade(&rt.state.section.instance),
            owner: crate::settings::ServerOwner::from_backend(backend),
            binding_epoch: prefs.binding_epoch(),
            is_form: false,
            draft_rev: None,
            expected_op: ExpectedSideCarOp::Deleted { id: "docs".into() },
            reconcile: ReconcileState::Failed {
                after_seq: prefs.managed_sidecars().ok_load_seq_for(backend).unwrap(),
                drop_generation: backend.client.drop_generation(),
                stream_drop_epoch: backend.client.stream_drop_epoch(),
            },
            close_warning_acknowledged: false,
        };
        prefs.managed_sidecars_mut().uncertain = Some(write);
    }
    click(&mut rt, "sidecars-server-trigger");
    click(&mut rt, "option0");
    assert!(rt.state.section.server.is_local());
    assert!(!shared.borrow().managed_sidecars().mutation_blocked());
    assert!(shared.borrow().sidecar_warning_pending());
    click(&mut rt, "sidecars-server-trigger");
    click(&mut rt, "option1");
    settle(&mut rt);
    assert!(shared.borrow().managed_backend().unwrap().client.relayed());
    assert!(!shared.borrow().sidecar_warning_pending());

    // The host can require login after dispatch but before the settings window polls the reply.
    let mut prefs = shared.borrow_mut();
    let owner = crate::settings::ServerOwner::from_backend(prefs.managed_backend().unwrap());
    rt.state
        .section
        .delete(&prefs, "docs".into(), (owner, prefs.binding_epoch()));
    assert!(rt.state.section.busy());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !server
        .requests
        .lock()
        .unwrap()
        .iter()
        .any(|(method, path, _)| method == "DELETE" && path.ends_with("/docs"))
    {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    prefs.require_authentication();
    while rt.state.section.busy() {
        assert!(std::time::Instant::now() < deadline);
        rt.state
            .section
            .poll_target(&mut prefs, ServersSupport::Usable, false);
        std::thread::yield_now();
    }
    assert!(!prefs.sidecars.has_unconfirmed());
    assert_eq!(prefs.parked_sidecar_writes.len(), 1);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sidecars_section_renders_list_edit_mode_and_sse_updates() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-docs","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#;
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    crate::platform::block_on(backend.attest_server()).unwrap();
    let prefs = Rc::new(RefCell::new(Preferences::default()));
    {
        let mut locked = prefs.borrow_mut();
        locked.bind(Some(backend.clone()));
        locked.sidecars.owner = Some(backend.client_id.clone());
        locked.sidecars.seed_for_test(vec![SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: true,
            prefix_mode: PrefixMode::Preserve,
            status: SideCarStatus::Running,
            created_at: "t".into(),
            updated_at: "t".into(),
        }]);
    }
    let mut rt = Runtime::new(
        Harness {
            section: SideCarsSection::default(),
            shared: prefs.clone(),
        },
        |harness, cx| {
            layout::render(cx, |_| {
                with_locale("en", || {
                    harness
                        .section
                        .view(&harness.shared, true, true, |h: &mut Harness| {
                            &mut h.section
                        })
                })
            })
        },
        (920.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Docs"), "{tree}");
    assert!(tree.contains("Running"), "{tree}");
    assert!(rt.find("sidecar-open-preview-docs").is_some());
    assert!(rt.find("sidecar-edit-docs").is_some());
    assert!(rt.find("sidecar-delete-docs").is_some());
    assert!(rt.find("sidecars-direct-https-switch").is_some());

    // Clicking Edit populates the form with existing values.
    let edit_btn = rt.find("sidecar-edit-docs").unwrap();
    rt.pointer_down(edit_btn.0, edit_btn.1);
    rt.pointer_up(edit_btn.0, edit_btn.1);
    rt.frame(0.02);
    assert_eq!(rt.state.section.editing_id.as_deref(), Some("docs"));
    assert_eq!(rt.state.section.name.text, "Docs");
    assert_eq!(rt.state.section.port.text, "4000");
    assert!(rt.state.section.insecure);
    assert_eq!(rt.state.section.prefix_mode, PrefixMode::Preserve);

    // Transient outage on the same server preserves the edit draft (read-only), while
    // switching to a different server resets it.
    rt.update(|harness, _| {
        let mut prefs = harness.shared.borrow_mut();
        prefs.require_authentication();
        harness.section.poll(&mut prefs, false);
    });
    rt.frame(0.03);
    assert_eq!(
        rt.state.section.editing_id.as_deref(),
        Some("docs"),
        "transient auth outage on same server must preserve SideCar edit draft"
    );
    assert_eq!(rt.state.section.name.text, "Docs");

    let other = crate::backend::Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
    rt.update(|harness, _| {
        let mut prefs = harness.shared.borrow_mut();
        prefs.bind(Some(other));
        harness.section.poll(&mut prefs, false);
    });
    assert!(
        rt.state.section.editing_id.is_none(),
        "switching to a different server must clear the SideCar edit draft"
    );
    assert!(rt.state.section.name.text.is_empty());

    // SSE SidecarRemoved cleans up the list immediately.
    rt.update(|harness, tx| {
        harness
            .shared
            .borrow_mut()
            .sidecars
            .apply_event(WorkspaceEvent::SidecarRemoved { id: "docs".into() });
        tx.instant();
    });
    rt.frame(0.04);
    assert!(rt.find("sidecar-row-docs").is_none());
}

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
fn complete_read(items: Vec<SideCar>) -> LoadOutcome {
    Ok(sidecars::Catalog {
        items,
        complete: true,
    })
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
fn uncertain_sidecar_write_waits_for_post_mutation_read_and_preserves_newer_draft() {
    use std::io::{Read, Write};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let list_calls = Arc::new(AtomicUsize::new(0));
    let list_calls_bg = list_calls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(16) {
            let Ok(mut stream) = stream else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let (status, body) = if first_line.starts_with("GET /api/meta") {
                (
                    "200 OK",
                    r#"{"serverId":"srv-sc","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#.to_owned(),
                )
            } else {
                let call = list_calls_bg.fetch_add(1, Ordering::SeqCst);
                if call == 0 {
                    ("200 OK", r#"{"sidecars":[]}"#.to_owned())
                } else {
                    (
                        "200 OK",
                        r#"{"sidecars":[{"id":"docs","name":"Docs","port":4000,"insecure":false,"prefixMode":"strip","status":"running","createdAt":"t","updatedAt":"t"}]}"#.to_owned(),
                    )
                }
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });

    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    crate::platform::block_on(backend.attest_server()).unwrap();
    let mut prefs = Preferences::default();
    prefs.bind(Some(backend.clone()));
    prefs.sidecars.owner = Some(backend.client_id.clone());
    let owner = super::super::ServerOwner::from_backend(&backend);
    let epoch = prefs.binding_epoch();

    // Simulate an older GET already in flight before the uncertain mutation settles.
    let (old_tx, old_rx) = bounded(1);
    prefs.sidecars.next_load_seq = 1;
    prefs.sidecars.loading = true;
    prefs.sidecars.flight = Some((LoadStamp::for_backend(&backend, 1), old_rx));

    // Simulate an uncertain mutation whose HTTP reply dropped while SSE stayed healthy.
    let mut section = SideCarsSection::default();
    section.name = TextEdit::new("Docs");
    section.port = TextEdit::new("4000");
    section.form_binding = Some((owner.clone(), epoch));
    section.sync_form_draft_rev();
    let submitted_rev = section.form_draft_rev;
    let (mut_tx, mut_rx) = bounded(1);
    section.submitting = true;
    section.flight = Some(MutationFlight {
        owner: owner.clone(),
        remote: false,
        binding_epoch: epoch,
        prefs_gen: prefs.authority_handle().load(Ordering::SeqCst),
        drop_generation: backend.client.drop_generation(),
        stream_drop_epoch: backend.client.stream_drop_epoch(),
        is_form: true,
        draft_rev: Some(submitted_rev),
        expected_op: ExpectedSideCarOp::Saved {
            id: None,
            input: SideCarInput {
                name: "Docs".into(),
                port: 4000,
                insecure: false,
                prefix_mode: PrefixMode::Strip,
            },
        },
        rx: mut_rx,
        _guard: None,
    });
    let _ = mut_tx.try_send(MutationOutcome::Uncertain {
        is_form: true,
        message: "connection reset".into(),
        #[cfg(target_arch = "wasm32")]
        unauthorized: false,
    });

    // Poll settles the uncertain flight: because older GET #1 is still in flight,
    // reconciliation must stay PendingStart and NOT settle against GET #1.
    section.poll(&mut prefs, false);
    assert!(prefs.sidecars.has_unconfirmed());
    assert!(matches!(
        prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
        Some(ReconcileState::PendingStart)
    ));

    // While uncertain reconciliation is pending, a second submit or delete must be refused
    // without clobbering the unresolved first mutation.
    section.submit(&prefs, Some((owner.clone(), epoch)));
    assert!(
        section.flight.is_none(),
        "second SideCar submit must be gated while an unconfirmed write is reconciling"
    );
    section.delete(&prefs, "docs".into(), (owner.clone(), epoch));
    assert!(
        section.flight.is_none(),
        "second SideCar delete must be gated while an unconfirmed write is reconciling"
    );
    assert!(prefs.sidecars.has_unconfirmed());
    assert!(prefs.sidecars.has_unacknowledged_unconfirmed());
    // Closing Settings and confirming the warning only dismisses the close prompt;
    // uncertain reconciliation and mutation gating must remain armed across reopen
    // (including a freshly constructed desktop Preferences SideCarsSection).
    prefs.sidecars.acknowledge_close_warning();
    assert!(!prefs.sidecars.has_unacknowledged_unconfirmed());
    assert!(prefs.sidecars.has_unconfirmed());
    let mut reopened_section = SideCarsSection {
        name: TextEdit::new("Reopen Attempt"),
        port: TextEdit::new("4500"),
        form_binding: Some((owner.clone(), epoch)),
        ..SideCarsSection::default()
    };
    reopened_section.submit(&prefs, Some((owner.clone(), epoch)));
    assert!(
        reopened_section.flight.is_none(),
        "reopening Preferences must not unlock SideCar mutations before readback"
    );

    // Complete the older pre-mutation GET #1 with an empty list: uncertain write MUST NOT
    // settle against that older list.
    let _ = old_tx.try_send(complete_read(Vec::new()));
    prefs.sidecars.poll(Some(&backend));
    assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(1));

    // User edits the form to a newer draft while readback is pending.
    section.name = TextEdit::new("Newer Draft");
    section.port = TextEdit::new("5000");

    // Next poll starts fresh post-mutation GET #2.
    section.poll(&mut prefs, false);
    assert!(matches!(
        prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
        Some(ReconcileState::Waiting { seq: 2, .. })
    ));
    crate::platform::block_on(async {
        for _ in 0..40 {
            prefs.sidecars.poll(Some(&backend));
            if prefs.sidecars.ok_load_seq_for(&backend) == Some(2) {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(2));
    // Poll after GET #2 (empty list): because the server has NOT confirmed Docs yet,
    // uncertain must remain armed and mutations must stay gated.
    section.poll(&mut prefs, false);
    assert!(
        prefs.sidecars.has_unconfirmed(),
        "disagreeing readback must keep uncertain armed instead of unlocking mutations"
    );
    section.submit(&prefs, Some((owner.clone(), epoch)));
    assert!(
        section.flight.is_none(),
        "mutations must stay gated after a disagreeing readback"
    );
    // Now trigger fresh GET #3 which returns Docs and verify confirmation preserves the newer draft.
    let seq3 = prefs
        .sidecars
        .request_fresh_load(Some(&backend), None)
        .expect("fresh GET #3 must start");
    assert_eq!(seq3, 3);
    crate::platform::block_on(async {
        for _ in 0..40 {
            prefs.sidecars.poll(Some(&backend));
            if prefs.sidecars.ok_load_seq_for(&backend) == Some(3) {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    assert_eq!(prefs.sidecars.ok_load_seq_for(&backend), Some(3));
    section.poll(&mut prefs, false);
    assert!(!prefs.sidecars.has_unconfirmed());
    assert_eq!(
        section.name.text, "Newer Draft",
        "delayed readback confirmation must never erase a newer draft edited during reconciliation"
    );
    assert_eq!(section.port.text, "5000");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sidecar_reconcile_fences_transport_drop_and_delete_preserves_newer_draft() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::Ordering;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-del","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"localRequest":true}"#;
        for _ in 0..16 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if req.starts_with("GET /api/meta") {
                meta
            } else {
                r#"{"sidecars":[]}"#
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes());
        }
    });

    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    crate::platform::block_on(backend.attest_server()).unwrap();
    let mut prefs = Preferences::default();
    prefs.bind(Some(backend.clone()));
    prefs.sidecars.owner = Some(backend.client_id.clone());
    let owner = super::super::ServerOwner::from_backend(&backend);
    let epoch = prefs.binding_epoch();

    // Start editing "docs", then simulate a delete flight that turns uncertain.
    let mut section = SideCarsSection::default();
    section.begin_edit(
        &SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Stopped,
            created_at: "t".into(),
            updated_at: "t".into(),
        },
        (owner.clone(), epoch),
    );
    let delete_draft_rev = section.form_draft_rev;
    let (mut_tx, mut_rx) = bounded(1);
    section.busy_id = Some("docs".into());
    section.flight = Some(MutationFlight {
        owner: owner.clone(),
        remote: false,
        binding_epoch: epoch,
        prefs_gen: prefs.authority_handle().load(Ordering::SeqCst),
        drop_generation: backend.client.drop_generation(),
        stream_drop_epoch: backend.client.stream_drop_epoch(),
        is_form: false,
        draft_rev: Some(delete_draft_rev),
        expected_op: ExpectedSideCarOp::Deleted { id: "docs".into() },
        rx: mut_rx,
        _guard: None,
    });
    let _ = mut_tx.try_send(MutationOutcome::Uncertain {
        is_form: false,
        message: "connection reset".into(),
        #[cfg(target_arch = "wasm32")]
        unauthorized: false,
    });

    // Settle uncertain delete -> enters Waiting on pre-drop transport generation.
    section.poll(&mut prefs, false);
    assert!(prefs.sidecars.has_unconfirmed());
    // Simulate an in-flight GET stamped from an earlier transport generation (pre-drop).
    let pre_drop_stamp = LoadStamp {
        owner: backend.client_id.clone(),
        expected_server: backend.client.server_identity().map(str::to_owned),
        drop_generation: backend.client.drop_generation().wrapping_sub(1),
        stream_drop_epoch: backend.client.stream_drop_epoch(),
        seq: 99,
    };
    let (pre_tx, pre_rx) = bounded(1);
    prefs.sidecars.flight = Some((pre_drop_stamp.clone(), pre_rx));
    prefs.sidecars.uncertain.as_mut().unwrap().reconcile = ReconcileState::Waiting {
        seq: 99,
        drop_generation: pre_drop_stamp.drop_generation,
        stream_drop_epoch: pre_drop_stamp.stream_drop_epoch,
    };
    let _ = pre_tx.try_send(complete_read(Vec::new()));
    // Polling SharedSideCars must discard the pre-drop GET response completely.
    prefs.sidecars.poll(Some(&backend));
    assert_eq!(
        prefs.sidecars.ok_load_seq_for(&backend),
        None,
        "pre-drop GET response must not be accepted as a post-drop authoritative list"
    );

    // User edits the form for "docs" while reconciliation is still pending.
    section.name = TextEdit::new("Docs Revised");
    section.port = TextEdit::new("4100");

    // Poll detects transport generation drift and starts a fresh post-drop GET.
    section.poll(&mut prefs, false);
    assert!(prefs.sidecars.has_unconfirmed());
    assert!(matches!(
        prefs.sidecars.uncertain.as_ref().map(|u| &u.reconcile),
        Some(ReconcileState::Waiting { drop_generation, .. })
            if *drop_generation == backend.client.drop_generation()
    ));

    crate::platform::block_on(async {
        for _ in 0..40 {
            prefs.sidecars.poll(Some(&backend));
            if prefs.sidecars.ok_load_seq_for(&backend).is_some() {
                break;
            }
            crate::platform::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    assert!(prefs.sidecars.ok_load_seq_for(&backend).is_some());

    // Post-drop empty list confirms the delete: newer draft must be preserved, editing_id cleared,
    // and form_error set to not-found.
    section.poll(&mut prefs, false);
    assert!(!prefs.sidecars.has_unconfirmed());
    assert_eq!(section.editing_id, None);
    assert_eq!(section.name.text, "Docs Revised");
    assert_eq!(section.port.text, "4100");
    assert_eq!(
        section.form_error.as_deref(),
        Some(t("sidecars.open.notFound"))
    );

    // Editing a SideCar BEFORE clicking Delete must also preserve the dirty edit draft
    // even when no additional edits happen after Delete is dispatched.
    section.begin_edit(
        &SideCar {
            id: "docs".into(),
            name: "Docs".into(),
            port: 4000,
            insecure: false,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Stopped,
            created_at: "t".into(),
            updated_at: "t".into(),
        },
        (owner, epoch),
    );
    section.name = TextEdit::new("Edited Before Delete");
    section.sync_form_draft_rev();
    let pre_delete_rev = section.form_draft_rev;
    section.on_deleted_confirmed("docs", Some(pre_delete_rev));
    assert_eq!(section.editing_id, None);
    assert_eq!(
        section.name.text, "Edited Before Delete",
        "deleting a SideCar must not discard a dirty edit draft entered before clicking Delete"
    );
    assert_eq!(
        section.form_error.as_deref(),
        Some(t("sidecars.open.notFound"))
    );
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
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
