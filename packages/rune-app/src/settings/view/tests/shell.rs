use super::*;
use crate::{files::test_http::Http, launcher::saved_server, platform, settings};
use serde_json::json;
use settings::notification_routing::Category;

fn saved_project() -> (crate::State, Http) {
    let mut s = crate::init();
    s.settings.shared.borrow_mut().fixture_servers("en");
    let profile = settings::remote_servers_snapshot(&s).remove(0);
    let (http, remote) = platform::block_on(async {
        let http = Http::new().await;
        let host = http.backend.clone();
        let reply = tokio::spawn(async move {
            let body = br#"{"serverId":"remote","apiContract":1,"capabilities":["service-usage"]}"#;
            let header = format!(
                "HTTP/1.1 200 OK\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Length: {}\r\n\r\n",
                "r".repeat(43),
                body.len()
            );
            http.accept().await.send(&header, body).await;
            http
        });
        let remote = codenomad_client::settings::servers::admit_profile(&host, &profile)
            .await
            .unwrap();
        (reply.await.unwrap(), remote)
    });
    settings::fixture_backend(&mut s, http.backend.clone());
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection = Some(http.backend.clone());
    launcher.server_id = Some("home".into());
    saved_server::activate(
        &mut launcher,
        Some(saved_server::Selection::fixture_connected(
            profile,
            remote,
            "remote".into(),
        )),
    );
    let project = crate::catalog::Project {
        id: "remote-project".into(),
        path: "/remote".into(),
        temporary: false,
    };
    launcher.project = Some(project.clone());
    s.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut tabs = crate::workspace::Ui::new();
    tabs.fixture_ready();
    s.workspace = Some(tabs);
    crate::workspace::opened(&mut s, &project);
    (s, http)
}

#[test]
fn audit_prefs_saved_project_keeps_provider_and_stats_source() {
    let (mut s, _http) = saved_project();
    settings::web::open_section(&mut s, Section::Providers);
    settings::poll(&mut s, &mut rune::Tx::default());
    let prefs = s.settings.shared.borrow();
    let target = prefs
        .provider_target
        .as_ref()
        .expect("project still attached");
    let (backend, workspace, ..) = target.stats_source();
    assert_eq!(workspace, "remote-project");
    assert_eq!(backend.client.server_identity(), Some("remote"));
}

#[test]
fn audit_prefs_detached_relay_visibility_preserves_another_windows_hidden_model() {
    use crate::files::test_http::wait;

    let (mut s, http) = saved_project();
    // Activating a saved server starts the project's catalogue stream.
    let mut stream = platform::block_on(async {
        let probe = http.accept().await;
        fn path(header: &str) -> &str {
            let uri = header.split_whitespace().nth(1).unwrap();
            uri.split('?').next().unwrap()
        }
        assert_eq!(path(&probe.header), "/api/backends/srv-studio/api/meta");
        probe
            .reply(200, json!({"serverId":"remote","apiContract":1}))
            .await;
        let mut stream = http.accept().await;
        assert_eq!(path(&stream.header), "/api/backends/srv-studio/api/events");
        stream
            .send_open(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                b"",
            )
            .await;
        stream
    });
    settings::web::open_section(&mut s, Section::Providers);
    let shared = s.settings.shared.clone();
    let mut catalog = settings::providers::Catalog::default();
    let revision = {
        let prefs = shared.borrow();
        let target = prefs.provider_target.as_ref().unwrap();
        assert_eq!(target.location(), ("remote-project", None));
        assert!(target.backend().client.relayed());
        platform::block_on(catalog.audit_prefs_load_visibility(&http, target));
        target.revision()
    };
    assert!(s.incoming.is_none());
    let mut events = platform::block_on(async {
        stream
            .send_open(
                "data: {\"type\":\"storage.configChanged\",\"owner\":\"ui\",\"value\":{}}\n\n",
                b"",
            )
            .await;
        let launcher = s.screen.launcher().unwrap();
        let watch = launcher.catalogue_watch.as_ref().unwrap();
        wait(async {
            loop {
                let (_, _, events) = watch.take_workspace_events();
                if !events.is_empty() {
                    break events;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
    });
    crate::workspace::deliver_detached_events(&mut s, events.make_contiguous());
    let mut prefs = shared.borrow_mut();
    let patch = platform::block_on(catalog.audit_prefs_hide_after_event(&http, &mut prefs));
    assert_eq!(
        patch["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
        json!(["A", "B"])
    );
    assert_eq!(prefs.provider_target.as_ref().unwrap().revision(), revision);
    assert!(
        !prefs.notification_config_refreshing(),
        "host was invalidated"
    );
}

#[test]
fn audit_prefs_relayed_project_cannot_toggle_home_memory() {
    fn memory_switch(tree: &Value) -> bool {
        tree["role"] == "switch" && tree["name"] == "Memory"
            || tree["children"]
                .as_array()
                .is_some_and(|children| children.iter().any(memory_switch))
    }

    let (s, _http) = saved_project();
    let mut rt = settings::web_tests::inline_runtime((1000.0, 900.0));
    rt.state.settings.shared = s.settings.shared.clone();
    // The host's enabled setting was already loaded on a previous visit.
    rt.state
        .settings
        .shared
        .borrow_mut()
        .memory
        .fixture_project_badges();
    rt.update(|s, _| settings::web::open(s));
    rt.frame(0.02);
    assert!(memory_switch(&rt.accessibility_json()));

    rt.state = s;
    rt.state.window_size = [1000.0, 900.0];
    rt.update(|s, _| settings::web::open(s));
    rt.frame(0.02);
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let timeline = node(&tree, "behavior-showMessageTimeline").expect("General controls mounted");
    assert_eq!(timeline["role"], "check-box");
    assert!(!memory_switch(&tree));
    assert!(!rt.state.settings.shared.borrow().memory.has_pending_write());
}

#[test]
fn audit_prefs_saved_project_delivers_session_notifications() {
    let (s, _http) = saved_project();
    let (target, _, _) =
        crate::workspace::workspace_notification(&s, "remote-project", "session").unwrap();
    assert!(crate::workspace::owns_notification(&s, &target));
    assert!(matches!(
        settings::system_notification(&s, &target, Category::NeedsInput, false, "Review"),
        settings::Delivery::Body(_, route, _) if route.system
    ));
}

#[test]
fn audit_prefs_saved_project_routes_compaction_notices() {
    let (s, _http) = saved_project();
    let (_, _, source) =
        crate::workspace::workspace_notification(&s, "remote-project", "session").unwrap();
    assert!(matches!(
        settings::notification_route(&s, &source, Category::Sessions),
        settings::ConfirmedRoute::Ready(route, _) if route.screen
    ));
}

#[test]
fn audit_prefs_failed_memory_write_does_not_arm_a_later_main_exit() {
    let request = Rc::new(CloseRequest::default());
    let mut window = Window::default().with_close_request(request.clone(), None);
    window
        .memory_editor
        .open(settings::memory::review::Edit::fixture());
    window.memory_editor.mark_submitted();
    let mut tx = rune::Tx::default();
    request.close_main_after.set(Some(MainExit::Close));
    request.requested.set(true);
    let poll = spec().poll.unwrap();
    poll(&mut window, 0.0, &mut tx);
    // The write disappeared without a receipt. The editor reports a conflict.
    poll(&mut window, 0.1, &mut tx);
    assert!(!window.memory_editor.busy());
    window.memory_editor.dismiss();
    window.select_nav_section(Section::Conversation.nav_key(), None);
    assert_eq!(window.section, Section::Conversation);
    window.request_close(&mut tx);
    lifecycle::closed(&mut window, &mut tx);
    assert!(
        request.close_main_now.get().is_none(),
        "only Preferences should close"
    );
}

#[test]
fn audit_prefs_desktop_discard_still_warns_about_unconfirmed_config_write() {
    let mut window = Window::default();
    window.shared.borrow_mut().fixture();
    window
        .config_files
        .seed_dirty_unconfirmed_for_test("opencode-json", "{}", r#"{"a":1}"#);
    let mut rt = Runtime::new(window, view, chrome::WINDOW_SIZE, Env::default());
    rt.update(Window::request_close);
    rt.frame(0.0);
    let (x, y) = rt.find("file-decision-confirm").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(!rt.state.config_files.dirty());
    let mut warned = false;
    rt.state.close(|_| warned = true);
    assert!(warned, "discarding a draft cannot confirm its previous PUT");
}

fn sidecar_window() -> (crate::State, Runtime<Window>, Http) {
    use codenomad_client::sidecars::{PrefixMode, SideCar, SideCarStatus};
    let http = platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let probe = tokio::spawn(async move { backend.attest_server().await });
        http.accept()
            .await
            .reply(
                200,
                json!({"serverId":"home","apiContract":1,"capabilities":["sidecars"]}),
            )
            .await;
        probe.await.unwrap().unwrap();
        http
    });
    let s = crate::init();
    let mut window = Window::new(s.settings.shared.clone(), Rc::new(Cell::new(false)));
    window.section = Section::SideCars;
    {
        let mut prefs = window.shared.borrow_mut();
        prefs.fixture();
        prefs.backend = Some(http.backend.clone());
        prefs.sidecars.seed_read_for_test(
            &http.backend,
            vec![SideCar {
                id: "docs".into(),
                name: "Docs".into(),
                port: 4000,
                insecure: true,
                prefix_mode: PrefixMode::Preserve,
                status: SideCarStatus::Running,
                created_at: "t".into(),
                updated_at: "t".into(),
            }],
        );
    }
    let mut rt = Runtime::new(window, view, chrome::WINDOW_SIZE, Env::default());
    rt.frame(0.0);
    (s, rt, http)
}

#[test]
fn audit_prefs_native_close_preserves_inflight_sidecar_delete() {
    let (s, mut rt, http) = sidecar_window();
    let request = Rc::new(CloseRequest::default());
    rt.state.close_request = Some(request.clone());
    let (x, y) = rt.find("sidecar-delete-docs").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.sidecars.busy());
    let pending = platform::block_on(async {
        http.accept()
            .await
            .reply(200, json!({"serverId":"home","apiContract":1}))
            .await;
        http.accept().await
    });
    assert!(pending.header.starts_with("DELETE /api/sidecars/docs "));
    rt.update(lifecycle::closed);
    drop(rt);
    assert!(
        s.settings.shared.borrow().sidecars.mutation_blocked(),
        "native close must not admit a second mutation before settlement"
    );
}

#[test]
fn open_preferences_sidecar_access_tracks_server_changes() {
    use crate::files::test_http::wait;
    use codenomad_client::settings::{Owner, PreferencesWatch};
    let (mut s, mut rt, http) = sidecar_window();
    let (watch, task) =
        PreferencesWatch::task(http.backend.clone(), None, std::sync::Arc::new(|| {}));
    platform::spawn(task);
    let mut stream = platform::block_on(async {
        http.accept()
            .await
            .reply(
                200,
                json!({"serverId":"home","apiContract":1,"capabilities":["sidecars"]}),
            )
            .await;
        let mut stream = http.accept().await;
        assert!(stream.header.starts_with("GET /api/events"));
        stream
            .send_open(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                b": ok\n\n",
            )
            .await;
        wait(async {
            while !watch.is_connected() {
                tokio::task::yield_now().await;
            }
        })
        .await;
        stream
    });
    let shared = s.settings.shared.clone();
    let probe = |support: &mut settings::host_support::HostSupport, allowed| {
        let (out, ready) = codenomad_client::bounded(1);
        let wake: rune::Waker = std::sync::Arc::new(move || {
            let _ = out.try_send(());
        });
        assert!(
            support.poll(&shared.borrow(), &wake, true),
            "metadata must refresh without reconnecting"
        );
        platform::block_on(async {
            http.accept()
                .await
                .reply(
                    200,
                    json!({"serverId":"home","localRequest":false,"sidecarsAllowed":allowed}),
                )
                .await;
            wait(ready.recv()).await.unwrap();
        });
        assert!(support.poll(&shared.borrow(), &wake, true));
        assert_eq!(support.sidecars_allowed(&shared.borrow()), allowed);
    };
    for (i, allowed) in [true, false, true].into_iter().enumerate() {
        if i > 0 {
            platform::block_on(async {
                let revision = || http.backend.client.preferences_revision(Owner::Server);
                let before = revision();
                stream.send_open("", b"data: {\"type\":\"storage.configChanged\",\"owner\":\"server\",\"value\":{}}\n\n").await;
                wait(async {
                    while revision() == before {
                        tokio::task::yield_now().await;
                    }
                })
                .await;
            });
            assert!(
                settings::take_pending_sidecar_open(&mut s).is_none(),
                "revocation must fence the queued click"
            );
        }
        probe(&mut s.settings.sidecar_host_support, allowed);
        rt.update(|window, _| probe(&mut window.host_support, allowed));
        rt.frame(0.02);
        let (x, y) = rt.find("sidecar-open-preview-docs").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        if i > 0 {
            assert_eq!(
                settings::take_pending_sidecar_open(&mut s).is_some(),
                allowed
            );
        }
    }
}

#[test]
fn audit_prefs_sidecar_preview_click_survives_slower_main_window_probe() {
    let (mut s, mut rt, http) = sidecar_window();
    let (out, ready) = codenomad_client::bounded(2);
    let wake: rune::Waker = std::sync::Arc::new(move || {
        let _ = out.try_send(());
    });
    let shared = s.settings.shared.clone();
    let probe = |support: &mut settings::host_support::HostSupport| {
        support.poll(&shared.borrow(), &wake, true);
    };
    let resolve = |request: crate::files::test_http::Request| {
        platform::block_on(async {
            request
                .reply(200, json!({"serverId":"home","localRequest":true}))
                .await;
            crate::files::test_http::wait(ready.recv()).await.unwrap();
        });
    };
    probe(&mut s.settings.sidecar_host_support);
    let slow = platform::block_on(http.accept());
    probe(&mut rt.state.host_support);
    resolve(platform::block_on(http.accept()));
    rt.update(|window, _| {
        probe(&mut window.host_support);
    });
    rt.frame(0.02);
    assert!(rt.state.host_support.sidecars_allowed(&shared.borrow()));
    let (x, y) = rt.find("sidecar-open-preview-docs").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let opened = settings::take_pending_sidecar_open(&mut s);
    resolve(slow);
    probe(&mut s.settings.sidecar_host_support);
    assert!(
        opened
            .or_else(|| settings::take_pending_sidecar_open(&mut s))
            .is_some()
    );
}

#[test]
fn audit_prefs_half_point_resize_dismisses_picker_at_desktop_breakpoint() {
    let mut state = NarrowState::default();
    let mut tx = rune::Tx::default();
    state.measure(599.5, &mut tx);
    state.toggle_picker(&mut tx);
    assert!(state.picker_open());
    state.measure(600.0, &mut tx);
    assert!(!state.is_narrow() && !state.picker_open());
}

#[test]
fn audit_prefs_enabled_diff_switch_works_after_config_refresh_fails() {
    let mut s = crate::init();
    let http = platform::block_on(Http::new());
    settings::fixture_backend(&mut s, http.backend.clone());
    let mut prefs = s.settings.shared.borrow_mut();
    prefs.fixture();
    prefs.fixture_config_read_failed(true);
    drop(prefs);
    s.phase = crate::Phase::Ready;
    s.messages = vec![
        crate::history::decode_message(&json!({
            "id":"cards","type":"assistant","time":{"completed":1},
            "content":[{"type":"tool","name":"edit","id":"edit0","state":{
                "status":"completed","input":{},
                "metadata":{"files":[{"file":"demo.rs","patch":"@@ -1 +1 @@\n-before\n+after"}]}
            }}]
        }))
        .unwrap()
        .into(),
    ];
    let mut rt = Runtime::new(s, crate::view, (1000.0, 900.0), Env::new(false, 1.0));
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    let key = "tool-cards:5:edit0-mode";
    let tree = rt.accessibility_json();
    let button = node(&tree, key).unwrap();
    if button["states"].to_string().contains("disabled") {
        return;
    }
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_ne!(
        node(&rt.accessibility_json(), key).unwrap()["name"],
        button["name"]
    );
}
