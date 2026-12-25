use super::*;
use crate::strings::with_locale;
use rune::{Env, Runtime};
use rune_theme_codenomad::layout;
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
    prefs
        .server_choices
        .opened_from(None, Target::Remote("studio".into()));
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
                        h.section.target_view(
                            &h.shared,
                            ServersSupport::Usable,
                            &mut layers,
                            true,
                            true,
                            |h: &mut Harness| &mut h.section,
                        )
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
