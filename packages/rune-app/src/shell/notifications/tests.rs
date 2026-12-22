use super::*;
use crate::agent_api::Snapshot;
use serde_json::json;

#[test]
fn direct_compaction_waits_for_the_first_root_snapshot() {
    for directory in [Some("/fixture".to_owned()), None] {
        let mut attention = Attention::default();
        attention.compacted("first".into());
        attention.compacted("first".into());
        attention.compacted("second".into());
        assert!(attention.pending.is_empty());
        attention.observe(
            &Snapshot {
                models: None,
                current: None,
                agent: None,
                is_child: false,
                directory: None,
                session_known: true,
                running: false,
                root_directory: directory.clone(),
                permissions: None,
                forms: None,
                usage: None,
            },
            true,
        );
        let expected = directory
            .is_some()
            .then(|| {
                vec![
                    (Category::Sessions, "first".into()),
                    (Category::Sessions, "second".into()),
                ]
            })
            .unwrap_or_default();
        assert_eq!(attention.pending, expected);
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn preferences_focus_suppresses_the_main_windows_system_notices() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    s.notifications.record();
    s.notifications.focused = false;
    s.notifications.preferences_focused.set(true);
    emit(&mut s, Category::Updates, None, "Update");
    messages::poll(&mut s);
    assert!(s.notifications.recorded().is_empty());
    s.notifications.preferences_focused.set(false);
    emit(&mut s, Category::Updates, None, "Update");
    messages::poll(&mut s);
    assert_eq!(s.notifications.recorded().len(), 1);
}

#[test]
fn actions_translate_outside_the_render_using_the_app_locale() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    crate::settings::notification_test_config(&s, json!({"settings":{"locale":"fr"}}));
    let scope = s.input_scope.clone();
    let action = crate::screen::action(&scope, |s| {
        s.chat_title = crate::strings::t("toastHistory.title").into()
    });
    crate::strings::with_locale("en", || action(&mut s));
    assert_eq!(
        s.chat_title,
        crate::strings::with_locale("fr", || crate::strings::t("toastHistory.title"))
    );
}

#[test]
fn every_generic_category_uses_its_own_confirmed_system_route() {
    let categories = [
        Category::Updates,
        Category::Files,
        Category::Projects,
        Category::Sessions,
        Category::Opencode,
        Category::Copy,
        Category::Settings,
    ];
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    s.notifications.record();
    s.notifications.focused = false;
    for enabled in categories {
        let mut routing = serde_json::Map::new();
        for category in categories {
            routing.insert(category.key().into(), json!({"system":category == enabled}));
        }
        crate::settings::notification_test_config(
            &s,
            json!({"settings":{"notificationRouting":routing}}),
        );
        let prior = s.notifications.recorded().len();
        for category in categories {
            emit(&mut s, category, None, category.key());
        }
        messages::poll(&mut s);
        assert_eq!(s.notifications.recorded().len(), prior + 1);
        assert_eq!(s.notifications.recorded()[prior].2, enabled.key());
    }
    s.notifications.focused = true;
    emit(&mut s, Category::Settings, None, "Focused");
    messages::poll(&mut s);
    assert_eq!(s.notifications.recorded().len(), categories.len());
}

#[test]
fn the_same_native_event_notifies_once_per_window_even_after_its_first_tab_closes() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    s.notifications.record();
    s.notifications.focused = false;
    let target = Target {
        tab: Some("first".into()),
        backend_url: "http://127.0.0.1:9/".into(),
        server: None,
        occurrence: 3,
        workspace: "one".into(),
        session: "ses_root".into(),
    };
    let publish = |s: &mut State, target| {
        deliver(
            s,
            Notice {
                target,
                category: Category::NeedsInput,
                id: "1:form-1".into(),
                project: "Private project".into(),
                label: "Conversation".into(),
            },
        )
    };
    publish(&mut s, target.clone());
    s.notifications.forget_tab("first");
    publish(
        &mut s,
        Target {
            tab: Some("second".into()),
            occurrence: 4,
            workspace: "two".into(),
            ..target.clone()
        },
    );
    assert_eq!(s.notifications.recorded().len(), 1);
    let mut other = crate::init();
    crate::settings::notification_fixture(&other);
    other.notifications.record();
    other.notifications.focused = false;
    publish(&mut other, target);
    assert_eq!(other.notifications.recorded().len(), 1);
}

#[test]
fn notice_waits_for_the_confirmed_route_instead_of_claiming_delivery_early() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    s.notifications.record();
    s.notifications.focused = false;
    let target = Target {
        tab: None,
        backend_url: "http://127.0.0.1:9/".into(),
        server: None,
        occurrence: 0,
        workspace: "workspace".into(),
        session: "session".into(),
    };
    crate::settings::invalidate(&s, codenomad_client::settings::Owner::Config);
    for _ in 0..2 {
        deliver(
            &mut s,
            Notice {
                target: target.clone(),
                category: Category::NeedsInput,
                id: "1:question".into(),
                project: "Private project".into(),
                label: "Conversation".into(),
            },
        );
    }
    assert_eq!(s.notifications.deferred.len(), 1);
    assert!(s.notifications.delivered.is_empty());
    assert!(s.notifications.recorded().is_empty());
    crate::settings::notification_fixture(&s);
    let notice = s.notifications.deferred.pop_front().unwrap();
    deliver(&mut s, notice);
    assert_eq!(s.notifications.recorded().len(), 1);
}

#[test]
fn system_delivery_requires_confirmed_routing_and_the_focus_override() {
    let defaults = json!({});
    let allow = json!({"settings":{"osNotificationsAllowWhenVisible":true}});
    let disabled = json!({"settings":{"notificationRouting":{"needsInput":{"system":false}}}});
    assert!(!system_allowed(None, Category::NeedsInput, false));
    assert!(!system_allowed(
        Some(&disabled),
        Category::NeedsInput,
        false
    ));
    assert!(!system_allowed(Some(&defaults), Category::NeedsInput, true));
    assert!(system_allowed(Some(&defaults), Category::NeedsInput, false));
    assert!(system_allowed(Some(&allow), Category::SessionDone, true));
}

#[test]
fn notification_observation_requires_a_root_and_a_new_confirmed_idle() {
    use crate::agent_api::Form;
    let mut attention = Attention::default();
    let mut snapshot = Snapshot {
        models: None,
        current: None,
        agent: None,
        is_child: false,
        directory: None,
        session_known: true,
        running: false,
        root_directory: None,
        usage: None,
        permissions: None,
        forms: Some(vec![Form {
            id: "form-1".into(),
            title: "Question".into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
        }]),
    };
    attention.observe(&snapshot, true);
    assert!(attention.pending.is_empty());
    snapshot.root_directory = Some("/checkout".into());
    attention.observe(&snapshot, true);
    assert!(
        attention.pending.is_empty(),
        "revisiting does not announce existing requests"
    );
    attention.request(true, "form-1".into());
    attention.observe(&snapshot, true);
    attention.observe(&snapshot, true);
    assert_eq!(attention.pending.len(), 1);
    attention.execution(Some("done".into()));
    assert_eq!(
        attention.verify_idle(),
        Some(("done".into(), "/checkout".into()))
    );
    assert!(attention.verify_idle().is_none());
    attention.execution(None);
    attention.confirm_idle("done".into(), true);
    assert_eq!(attention.pending.len(), 1);
    attention.execution(Some("next".into()));
    attention.confirm_idle("next".into(), true);
    assert!(matches!(
        attention.pending.as_slice(),
        [(Category::NeedsInput, _), (Category::SessionDone, _)]
    ));
}

#[test]
fn clear_badge_resets_session_status_even_when_only_busy_progress_is_active() {
    let mut host = Host::default();
    host.set_session_status(Some(SessionStatus {
        waiting: 0,
        finished: 0,
        busy: true,
    }));
    assert_eq!(host.badge.get(), 0);
    assert!(host.session_status.is_some());

    host.clear_badge();
    assert_eq!(host.badge.get(), 0);
    assert_eq!(host.session_status, None);

    host.set_session_status(Some(SessionStatus {
        waiting: 2,
        finished: 1,
        busy: false,
    }));
    assert_eq!(host.badge.get(), 3);
    host.clear_badge();
    assert_eq!(host.badge.get(), 0);
    assert_eq!(host.session_status, None);
}

#[cfg(not(target_arch = "wasm32"))]
mod navigation {
    use super::*;
    use crate::{
        backend::Backend,
        files::test_http::{Http, wait},
        launcher::saved_server,
        settings, workspace,
    };
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};

    fn chat(home: Backend) -> (State, Target) {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        settings::notification_fixture_for(
            &s,
            home.clone(),
            json!({"settings":{"multiBackend":true}}),
        );
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let l = s.screen.launcher_mut().unwrap();
        l.server_id = home.client.server_identity().map(str::to_owned);
        l.connection = Some(home);
        let target = bind_chat(&mut s, "home-project");
        (s, target)
    }

    fn bind_chat(s: &mut State, id: &str) -> Target {
        let project = crate::catalog::Project {
            id: id.into(),
            path: "/repo".into(),
            temporary: false,
        };
        let l = s.screen.launcher_mut().unwrap();
        l.project = Some(project.clone());
        let mut backend = l.project_backend().unwrap();
        backend.session = "session".into();
        workspace::opened(s, &project);
        workspace::bound(s, &backend);
        s.show_chat();
        workspace::notification_target(s).unwrap().0
    }

    async fn two_servers(http: &Http) -> (State, Target, Target) {
        let mut home = http.backend.clone();
        home.workspace.clear();
        home.session.clear();
        let host = home.clone();
        let attest = tokio::spawn(async move { host.attest_server().await });
        http.accept()
            .await
            .reply(200, json!({"apiContract":1,"serverId":"home"}))
            .await;
        assert_eq!(wait(attest).await.unwrap().unwrap(), "home");
        let (mut s, local) = chat(home.clone());
        workspace::new_tab(&mut s, &mut Tx::default());
        let profile: RemoteServerProfile = serde_json::from_value(json!({
            "id":"studio", "name":"Studio", "baseUrl":"https://studio.test"
        }))
        .unwrap();
        settings::fixture_state(&mut s, json!({"remoteServers":[profile]}));
        let saved = profile.clone();
        let admit = tokio::spawn(async move { admit_profile(&home, &saved).await });
        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("GET /api/backends/studio/api/meta ")
        );
        let body = br#"{"apiContract":1,"serverId":"remote"}"#;
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-CodeNomad-Backend-Authority: {}\r\nConnection: close\r\n\r\n",
            body.len(),
            "a".repeat(43)
        );
        request.send(&headers, body).await;
        let relay = wait(admit).await.unwrap().unwrap();
        let l = s.screen.launcher_mut().unwrap();
        saved_server::activate(
            l,
            Some(saved_server::Selection::fixture_connected(
                profile,
                relay,
                "remote".into(),
            )),
        );
        let home = saved_server::host(s.screen.launcher().unwrap()).unwrap();
        assert_eq!(home.client.server_identity(), Some("home"));
        assert!(
            home.client
                .same_connection(&settings::bound_backend(&s).unwrap().client)
        );
        let remote = bind_chat(&mut s, "remote-project");
        assert_eq!(remote.server.as_deref(), Some("remote"));
        assert!(workspace::owns_notification(&s, &local));
        assert!(workspace::owns_notification(&s, &remote));
        (s, local, remote)
    }

    #[test]
    fn nav_owned_saved_server_request_is_delivered() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let (mut s, local, remote) = two_servers(&http).await;
            s.notifications.record();
            set_focus_for_test(&mut s, false);
            let mut agent =
                crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
            agent.fixture_ready();
            agent.attention.observe_session(true, Some("/repo"));
            s.agent = Some(agent);
            let mut stale = remote.clone();
            stale.occurrence += 1;
            assert!(!workspace::owns_notification(&s, &stale));
            for enabled in [false, true] {
                settings::fixture_config_doc(
                    &mut s,
                    json!({"settings":{
                        "multiBackend":true, "notificationRouting":{
                            "needsInput":{"screen":false,"history":false,"system":enabled}
                        }
                    }}),
                );
                let route = |target| {
                    settings::system_notification(
                        &s,
                        target,
                        Category::NeedsInput,
                        false,
                        "question",
                    )
                };
                assert_eq!(
                    matches!(route(&local), settings::Delivery::Body(..)),
                    enabled
                );
                assert!(matches!(route(&stale), settings::Delivery::Suppressed));
                let id = if enabled { "allowed" } else { "muted" };
                let attention = &mut s.agent.as_mut().unwrap().attention;
                attention.request(true, id.into());
                attention.observe_kind(1, std::iter::once(id.to_owned()), true);
                collect(&mut s, workspace::notification_target);
                assert_eq!(s.notifications.recorded().len(), usize::from(enabled));
            }
            assert_eq!(s.notifications.routes[0].1, remote);
        });
    }

    fn preview_chat() -> (State, Target) {
        let (mut s, target) = chat(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        s.preview.sessions.insert(
            target.session.clone(),
            crate::preview::SessionPreview::new("http://127.0.0.1:9/".into(), false),
        );
        s.preview
            .shown
            .insert((target.tab.clone().unwrap(), target.session.clone()));
        assert!(crate::preview::is_showing_for_active_session(&s));
        (s, target)
    }

    fn history(s: &mut State, target: Target) {
        s.notifications.in_app.push(
            "Project",
            "Finished",
            Some(target),
            &notification_routing::Route {
                screen: false,
                history: true,
                system: false,
            },
            in_app::BubbleOptions::Default,
        );
    }

    fn finished(s: &mut State, id: &str) {
        let (target, project) = workspace::notification_target(s).unwrap();
        deliver(
            s,
            Notice {
                target,
                project,
                category: Category::SessionDone,
                id: id.into(),
                label: "Conversation".into(),
            },
        );
    }

    #[test]
    fn nav_remote_notice_uses_the_current_verified_server_name() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let (mut s, _, remote) = two_servers(&http).await;
            s.notifications.record();
            set_focus_for_test(&mut s, false);
            let profile = |url| {
                json!({"remoteServers":[{
                    "id":"studio", "name":"Render farm", "baseUrl":url
                }]})
            };
            settings::fixture_state(&mut s, profile("https://studio.test"));
            finished(&mut s, "done");
            let (_, title, body) = &s.notifications.recorded()[0];
            assert!(title.contains("Render farm") || body.contains("Render farm"));
            assert!(title.contains("repo"));
            assert_eq!(s.notifications.routes[0].1, remote);

            settings::fixture_state(&mut s, profile("https://other.test"));
            finished(&mut s, "stale");
            assert_eq!(s.notifications.recorded().len(), 1);
        });
    }

    #[test]
    fn nav_detaching_remote_tab_clears_only_its_notices() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let (mut s, local, remote) = two_servers(&http).await;
            settings::fixture_config_doc(
                &mut s,
                json!({"settings":{"notificationRouting":{
                    "sessionDone":{"screen":true,"history":true,"system":true}
                }}}),
            );
            s.notifications.record();
            set_focus_for_test(&mut s, false);
            history(&mut s, local.clone());
            finished(&mut s, "done");
            let mut tx = Tx::default();
            workspace::select(&mut s, local.tab.as_deref().unwrap(), &mut tx);
            assert_eq!(workspace::notification_target(&s).unwrap().0, local);
            poll(&mut s, &mut tx);
            poll_app_notices(&mut s, 0.0, &mut tx);
            assert_eq!(s.notifications.badge.get(), 2);
            assert!(s.notifications.has_visible_bubbles());
            assert_eq!(s.notifications.routes[0].1, remote);

            workspace::close(&mut s, remote.tab.as_deref().unwrap(), &mut tx);
            assert!(!workspace::owns_notification(&s, &remote));
            poll(&mut s, &mut tx);
            poll_app_notices(&mut s, 0.1, &mut tx);
            assert_eq!(s.notifications.in_app.unread(), 1);
            assert_eq!(s.notifications.badge.get(), 1);
            assert!(!s.notifications.has_visible_bubbles());
            assert!(s.notifications.routes.is_empty());
            set_focus_for_test(&mut s, true);
            poll(&mut s, &mut tx);
            assert_eq!(s.notifications.in_app.unread(), 0);
        });
    }

    #[test]
    fn nav_pending_selection_does_not_read_the_departing_chat() {
        let (mut s, target) = chat(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        history(&mut s, target);
        crate::launcher::fixture_pending_selection(&mut s, "next", "Next");
        assert!(crate::launcher::pending_selection(&s).is_some());
        let mut tx = Tx::default();
        poll(&mut s, &mut tx);
        assert_eq!(s.notifications.in_app.unread(), 1);
        s.notifications.supersede_navigation();
        assert!(crate::launcher::pending_selection(&s).is_none());
        poll(&mut s, &mut tx);
        assert_eq!(s.notifications.in_app.unread(), 0);
    }

    #[test]
    fn nav_notification_reveals_chat_over_web_preview() {
        let (mut s, target) = preview_chat();
        let ticket = s.notifications.supersede_navigation();
        s.notifications.activation = Some((Click { target, ticket }, false));
        assert!(poll(&mut s, &mut Tx::default()));
        assert!(!crate::preview::is_showing_for_active_session(&s));
        assert_eq!(workspace::active_session(&s), Some("session"));
    }

    #[test]
    fn nav_preview_does_not_read_hidden_conversation() {
        let (mut s, target) = preview_chat();
        history(&mut s, target);
        let mut tx = Tx::default();
        poll(&mut s, &mut tx);
        assert_eq!(s.notifications.in_app.unread(), 1);
        crate::preview::show_chat(&mut s, &mut tx);
        poll(&mut s, &mut tx);
        assert_eq!(s.notifications.in_app.unread(), 0);
    }

    #[test]
    fn nav_read_receipt_is_scoped_to_server() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let (mut s, local, remote) = two_servers(&http).await;
            assert_eq!(local.session, remote.session);
            assert_eq!(workspace::notification_target(&s).unwrap().0, remote);
            history(&mut s, remote);
            poll(&mut s, &mut Tx::default());
            assert_eq!(s.notifications.in_app.unread(), 0);
            history(&mut s, local);
            poll(&mut s, &mut Tx::default());
            assert_eq!(s.notifications.in_app.unread(), 1);
        });
    }

    #[test]
    fn nav_silent_update_does_not_erase_unrelated_error() {
        use crate::platform::updater;
        let mut s = crate::init();
        settings::notification_fixture(&s);
        settings::notification_test_config(
            &s,
            json!({
                "settings":{"notificationRouting":{
                    "updates":{"screen":false,"history":false,"system":false}
                }}
            }),
        );
        let offer = updater::fixture_offer("2.0.0-alpha.1", updater::UpdateFeed::Alpha);
        desktop_notice(
            &mut s,
            DesktopNotice::Available {
                offer: &offer,
                keep_visible: false,
            },
        );
        assert!(test_update_bubbles(&s).is_empty());
        emit_outcome(&mut s, Category::Files, None, "Save failed", true);
        messages::poll(&mut s);
        assert_eq!(test_update_bubbles(&s), [("Save failed", false)]);
        desktop_notice(&mut s, DesktopNotice::Checking);
        assert!(test_update_bubbles(&s).contains(&("Save failed", false)));
    }

    #[test]
    fn nav_background_remote_tab_delivers_session_done_while_other_server_active() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use std::time::{Duration, Instant};

        crate::platform::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let remote_sse_open = Arc::new(AtomicUsize::new(0));
            let send_done = Arc::new(AtomicBool::new(false));

            let stop_srv = stop.clone();
            let remote_sse_open_srv = remote_sse_open.clone();
            let send_done_srv = send_done.clone();
            let server = std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    if stop_srv.load(Ordering::SeqCst) {
                        break;
                    }
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        continue;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_owned();
                    if path.starts_with("/api/backends/studio/api/events") {
                        let open = remote_sse_open_srv.clone();
                        let send = send_done_srv.clone();
                        let stop_sse = stop_srv.clone();
                        std::thread::spawn(move || {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n",
                            );
                            let _ = stream.flush();
                            open.fetch_add(1, Ordering::SeqCst);
                            let mut sent = false;
                            while !stop_sse.load(Ordering::SeqCst) {
                                if !sent && send.load(Ordering::SeqCst) {
                                    let _ = stream.write_all(
                                        b"data: {\"type\":\"instance.event\",\"instanceId\":\"remote-project\",\"event\":{\"type\":\"session.execution.succeeded\",\"id\":\"done-bg\",\"data\":{\"sessionID\":\"session\"}}}\n\n",
                                    );
                                    let _ = stream.flush();
                                    sent = true;
                                }
                                std::thread::sleep(Duration::from_millis(5));
                            }
                        });
                        continue;
                    }
                    if path.starts_with("/api/events") {
                        let stop_sse = stop_srv.clone();
                        std::thread::spawn(move || {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n",
                            );
                            let _ = stream.flush();
                            while !stop_sse.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(10));
                            }
                        });
                        continue;
                    }
                    let (extra_headers, body) = if path.starts_with("/api/backends/studio/api/meta")
                    {
                        (
                            format!("X-CodeNomad-Backend-Authority: {}\r\n", "a".repeat(43)),
                            r#"{"apiContract":1,"serverId":"remote"}"#.to_owned(),
                        )
                    } else if path.starts_with("/api/meta") {
                        (
                            String::new(),
                            r#"{"apiContract":1,"serverId":"home"}"#.to_owned(),
                        )
                    } else if path.contains("/instance/api/session/active") {
                        (String::new(), r#"{"data":{}}"#.to_owned())
                    } else if path.contains("/api/session/active") {
                        (
                            String::new(),
                            r#"{"active":[],"incomplete":false}"#.to_owned(),
                        )
                    } else if path.contains("/instance/api/session/session") {
                        (
                            String::new(),
                            r#"{"data":{"id":"session","parentID":null,"title":"Remote Task","location":{"directory":"/repo"},"time":{"busy":10,"idle":20}}}"#
                                .to_owned(),
                        )
                    } else {
                        (String::new(), r#"{"data":[]}"#.to_owned())
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                        extra_headers,
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            });

            let mut home = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            home.workspace.clear();
            home.session.clear();
            assert_eq!(home.attest_server().await.unwrap(), "home");

            let (mut s, _local) = chat(home.clone());
            settings::fixture_config_doc(
                &mut s,
                json!({"settings":{
                    "multiBackend":true,
                    "notificationRouting":{
                        "sessionDone":{"screen":false,"history":false,"system":true}
                    }
                }}),
            );
            workspace::new_tab(&mut s, &mut Tx::default());
            let profile: RemoteServerProfile = serde_json::from_value(json!({
                "id":"studio", "name":"Studio", "baseUrl":"https://studio.test"
            }))
            .unwrap();
            settings::fixture_state(&mut s, json!({"remoteServers":[profile]}));
            let relay = admit_profile(&home, &profile).await.unwrap();
            saved_server::activate(
                s.screen.launcher_mut().unwrap(),
                Some(saved_server::Selection::fixture_connected(
                    profile,
                    relay,
                    "remote".into(),
                )),
            );
            let remote = bind_chat(&mut s, "remote-project");
            // Switch back to Tab 0 ("home") so the "Studio" remote tab is parked in background.
            workspace::select_index(&mut s, 0, &mut Tx::default());
            let sse_before = remote_sse_open.load(Ordering::SeqCst);
            s.notifications.record();
            set_focus_for_test(&mut s, false);

            // Sync the background watch for "Studio" while Tab 0 ("home") stays active.
            workspace::poll(&mut s, 1.0, &mut Tx::default());
            let connect_deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < connect_deadline
                && remote_sse_open.load(Ordering::SeqCst) == sse_before
                && remote_sse_open.load(Ordering::SeqCst) == 0
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            send_done.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut clock = 1.1;
            while Instant::now() < deadline && s.notifications.recorded().is_empty() {
                workspace::poll(&mut s, clock, &mut Tx::default());
                poll(&mut s, &mut Tx::default());
                clock += 0.05;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(
                s.notifications.recorded().len(),
                1,
                "finished main session on hidden remote server tab must deliver a notification"
            );
            let (_, _, body) = &s.notifications.recorded()[0];
            assert!(
                body.contains("Studio") && body.contains("Remote Task"),
                "remote notification body must identify the server and session, got: {body}"
            );
            assert_eq!(s.notifications.routes[0].1, remote);

            if let Some(l) = s.screen.launcher_mut() {
                l.catalogue_watch = None;
            }
            s.workspace = None;
            stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(addr);
            let _ = server.join();
        });
    }

    #[test]
    fn nav_unwatched_background_server_keeps_local_session_execution_attention() {
        use codenomad_client::stream::CatalogueWatch;
        use codenomad_client::transport::{Event, WorkspaceEvent};

        let backend_a = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let backend_b = Backend::unauthenticated("http://127.0.0.1:10/").unwrap();
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let (watch_a, _task_a) = CatalogueWatch::new(backend_a.clone(), s.wake.clone());
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend_a.clone());
            l.catalogue_watch = Some(watch_a);
        }
        assert!(workspace::backend_has_watch(&s, &backend_a));
        assert!(
            !workspace::backend_has_watch(&s, &backend_b),
            "a watch on server A must not claim coverage for server B"
        );

        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_b"));
        agent.fixture_ready();
        agent.attention.observe_session(true, Some("/repo"));
        s.agent = Some(agent);
        let (tx, rx) = codenomad_client::bounded(4);
        s.incoming = Some(rx);

        // Watched backend (`workspace_attention = true`) defers SessionExecution to the watch.
        tx.try_send(Event::Workspace(WorkspaceEvent::SessionExecution {
            notice: Some("watched-skip".into()),
        }))
        .unwrap();
        let _ = crate::chat::events::poll_hidden_chat_with_peer(&mut s, 8, false, false, true);
        s.agent
            .as_mut()
            .unwrap()
            .attention
            .confirm_idle("watched-skip".into(), true);
        assert!(s.agent.as_ref().unwrap().attention.pending.is_empty());

        // Unwatched backend (`workspace_attention = false`) keeps local SessionExecution attention.
        tx.try_send(Event::Workspace(WorkspaceEvent::SessionExecution {
            notice: Some("done-unwatched".into()),
        }))
        .unwrap();
        let poll_res =
            crate::chat::events::poll_hidden_chat_with_peer(&mut s, 8, false, false, false);
        assert!(poll_res.changed);
        s.agent
            .as_mut()
            .unwrap()
            .attention
            .confirm_idle("done-unwatched".into(), true);
        assert!(
            s.agent
                .as_ref()
                .unwrap()
                .attention
                .pending
                .iter()
                .any(|(cat, id)| *cat == Category::SessionDone && id == "done-unwatched"),
            "unwatched hidden tab must retain local SessionExecution completion notice"
        );
        drop(tx);
    }
}
