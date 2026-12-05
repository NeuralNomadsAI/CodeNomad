use super::*;
use crate::State;
use crate::files::test_http::{Http, Request as HttpRequest, wait};
use codenomad_client::transport::{Event, WorkspaceEvent};
use rune::Tx;
use serde_json::{Value, json};

fn frame(s: &mut State) {
    let mut tx = Tx::default();
    crate::chat::events::poll_chat(s, 64);
    crate::workspace::poll(s, 1.0, &mut tx);
    poll(s, 1.0, &mut tx);
}

async fn settle_listing(s: &mut State, http: &Http) {
    reply_to_listing(s, http.accept().await, 200, serde_json::json!([])).await;
}

async fn reply_to_listing(
    s: &mut State,
    request: HttpRequest,
    status: u16,
    rows: serde_json::Value,
) {
    assert!(request.header.starts_with("GET /api/panel-scripts "));
    let pending = s.panel_scripts.listing.as_ref().unwrap().clone();
    request.reply(status, rows).await;
    wait(async {
        while pending.is_empty() && !pending.is_closed() {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    })
    .await;
    frame(s);
}

fn ready(http: &Http) -> State {
    let mut s = crate::init();
    s.workspace = Some(crate::workspace::Ui::new());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
    };
    s.conversation_stream_connected = true;
    s.panel_scripts.attach(Some(&http.backend));
    if !s.shell.visible(1) {
        crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
    }
    s
}

fn package_row() -> Value {
    json!({
        "manifest": {
            "id":"test.design", "name":"Design", "version":"1.0.0", "author":"Example",
            "license":"MIT", "repository":"https://github.com/example/design",
            "apiVersion":1, "permissions":["session.context","panel.preferences"],
        },
        "digest":"reviewed",
    })
}

async fn until(s: &mut State, ready: impl Fn(&Host) -> bool) {
    wait(async {
        while !ready(&s.panel_scripts) {
            frame(s);
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    })
    .await;
}

#[test]
fn a_project_without_a_conversation_can_import_and_scope_changes_cancel_its_picker() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        s.conversation_stream_connected = false;
        s.panel_scripts.attach(None);
        let mut launcher = crate::launcher::Launcher::fixture();
        let mut connection = http.backend.clone();
        connection.workspace.clear();
        connection.session.clear();
        launcher.connection = Some(connection);
        launcher.authentication_required = false;
        launcher.project = Some(codenomad_client::catalog::Project {
            id: http.backend.workspace.clone(),
            path: "/project".into(),
            temporary: false,
        });
        s.screen = crate::Screen::Launcher(Box::new(launcher));
        poll(&mut s, 1.0, &mut Tx::default());
        settle_listing(&mut s, &http).await;
        assert!(s.panel_scripts.can_review());
        assert!(
            s.panel_scripts
                .backend
                .as_ref()
                .is_some_and(|backend| backend.session.is_empty())
        );
        s.status_services.customize.popover_open = true;
        s.panel_scripts.section_open = true;
        choose_zip(&mut s, &mut Tx::default());
        assert!(s.panel_scripts.busy());
        s.renew_scope();
        assert!(s.panel_scripts.can_review());
    });
}

#[test]
fn zip_import_requires_a_current_review_and_explicit_trust() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        frame(&mut s);
        let mut installed = package_row();
        installed["manifest"]["name"] = json!("Installed Design");
        installed["digest"] = json!("observed");
        reply_to_listing(&mut s, http.accept().await, 200, json!([installed])).await;
        s.status_services.customize.popover_open = true;
        s.panel_scripts.section_open = true;
        s.panel_scripts.solid = Some(Ok(Vec::new()));
        let selected = || rune::file_dialog::FileHandle::from_bytes("panel.zip", b"ZIP".to_vec());
        let oversized = rune::file_dialog::FileHandle::from_bytes(
            "oversized.zip",
            vec![0; codenomad_client::panel_scripts::ZIP_BYTES + 1],
        );
        import::inspect(&mut s.panel_scripts, oversized, &s.wake);
        until(&mut s, |host| !host.busy()).await;
        assert_eq!(
            s.panel_scripts.error(),
            Some("panelExtensions.zip.tooLarge")
        );
        http.quiet().await;
        import::inspect(&mut s.panel_scripts, selected(), &s.wake);
        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("POST /api/panel-scripts/inspect ")
        );
        assert_eq!(request.body, json!({"archiveBase64":"WklQ"}));
        request
            .reply(400, json!({"error":"panel-extension-manifest"}))
            .await;
        until(&mut s, |host| !host.busy()).await;
        assert_eq!(
            s.panel_scripts.error(),
            Some("panelExtensions.zip.manifest")
        );
        s.panel_scripts.install(&s.wake);
        http.quiet().await;

        import::inspect(&mut s.panel_scripts, selected(), &s.wake);
        let stale = http.accept().await;
        s.panel_scripts.forget_pending();
        stale.reply(200, package_row()).await;
        frame(&mut s);
        assert!(s.panel_scripts.reviewed.is_none());

        import::inspect(&mut s.panel_scripts, selected(), &s.wake);
        http.accept().await.reply(200, package_row()).await;
        until(&mut s, |host| host.reviewed.is_some()).await;
        assert_eq!(
            s.panel_scripts.replaces.as_ref().unwrap().name,
            "Installed Design"
        );
        assert_eq!(
            s.panel_scripts.reviewed.as_ref().unwrap().permissions,
            ["session.context", "panel.preferences"]
        );
        s.panel_scripts.install(&s.wake);
        http.quiet().await;
        s.panel_scripts.trusted = true;
        s.panel_scripts.install(&s.wake);
        let request = http.accept().await;
        assert!(request.header.starts_with("POST /api/panel-scripts "));
        assert_eq!(
            request.body,
            json!({
                "archiveBase64":"WklQ", "digest":"reviewed", "installed":"observed", "acknowledged":true,
            })
        );
        request.reply(200, json!({"installed":true})).await;
        until(&mut s, |host| host.reviewed.is_none()).await;
        reply_to_listing(&mut s, http.accept().await, 200, json!([package_row()])).await;
        assert!(!s.panel_scripts.installed()[0].enabled);
    });
}

#[test]
fn solid_continuity_only_reviews_the_available_counterpart() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        frame(&mut s);
        settle_listing(&mut s, &http).await;
        s.status_services.customize.popover_open = true;
        s.panel_scripts.open_section(&s.wake);
        let catalog = http.accept().await;
        assert!(
            catalog
                .header
                .starts_with("GET /api/panel-scripts/catalog ")
        );
        catalog.reply(200, json!([package_row()])).await;
        frame(&mut s);
        let solid = http.accept().await;
        assert!(solid.header.starts_with("GET /api/panel-scripts/solid "));
        solid.reply(200, json!([
            {"id":"test.design","name":"Design","version":"2.0.0","repository":"https://github.com/example/design","digest":"legacy"},
            {"id":"test.other","name":"Other","version":"2.0.0","repository":"https://github.com/example/other","digest":"other"},
        ])).await;
        until(&mut s, |host| !host.reading()).await;
        let rows = s.panel_scripts.solid_extensions().to_vec();
        let offered = s.panel_scripts.offered()[0].clone();
        s.panel_scripts
            .review_solid(rows[1].clone(), offered.clone());
        assert!(s.panel_scripts.reviewed.is_none());
        s.panel_scripts.review_solid(rows[0].clone(), offered);
        assert_eq!(s.panel_scripts.reviewed.as_ref().unwrap().id, "test.design");
        s.panel_scripts.install(&s.wake);
        http.quiet().await;
        s.panel_scripts.trusted = true;
        s.panel_scripts.install(&s.wake);
        let install = http.accept().await;
        assert!(
            install
                .header
                .starts_with("POST /api/panel-scripts/catalog/install ")
        );
        assert_eq!(install.body["solidDigest"], "legacy");
        assert_eq!(install.body["manifest"], package_row()["manifest"]);
        assert_eq!(install.body["digest"], "reviewed");
        assert_eq!(install.body["acknowledged"], true);
        assert!(install.body["installed"].is_null());
        install.reply(200, json!({"installed":true})).await;
        until(&mut s, |host| host.reviewed.is_none()).await;
        reply_to_listing(&mut s, http.accept().await, 200, json!([package_row()])).await;
        let refreshed = http.accept().await;
        assert!(
            refreshed
                .header
                .starts_with("GET /api/panel-scripts/solid ")
        );
        refreshed.reply(200, json!([{
            "id":"test.other","name":"Other","version":"2.0.0","repository":"https://github.com/example/other","digest":"other",
        }])).await;
        until(&mut s, |host| !host.reading()).await;
        assert_eq!(s.panel_scripts.solid_extensions()[0].id, "test.other");
    });
}

#[test]
fn quiet_panel_lists_only_on_demand_and_invalidations() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        let (events, incoming) = bounded(1);
        s.incoming = Some(incoming);
        assert!(s.shell.visible(1));
        frame(&mut s);
        let unavailable = http.accept().await;
        assert!(unavailable.header.starts_with("GET /api/panel-scripts "));
        unavailable
            .send(
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n",
                b"[",
            )
            .await;
        reply_to_listing(&mut s, http.accept().await, 503, serde_json::json!({})).await;
        http.quiet().await;
        let retry = s
            .panel_scripts
            .list_retry_at
            .expect("503 schedules recovery");
        poll(&mut s, retry, &mut Tx::default());
        settle_listing(&mut s, &http).await;
        assert!(s.panel_scripts.error().is_none());
        for _ in 0..8 {
            frame(&mut s);
        }
        assert!(s.panel_scripts.listing.is_none());
        http.quiet().await;

        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        let stale = http.accept().await;
        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        http.quiet().await;
        reply_to_listing(&mut s, stale, 200, serde_json::json!([])).await;
        settle_listing(&mut s, &http).await;

        let (saved, pending) = bounded(1);
        s.panel_scripts
            .change(&s.wake, After::Nothing, move |_| async move {
                pending
                    .recv()
                    .await
                    .map_err(|_| "panelExtensions.error")
                    .map(|_: bool| ())
            });
        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        http.quiet().await;
        saved.try_send(true).unwrap();
        wait(async {
            while s.panel_scripts.changing.is_some() {
                frame(&mut s);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        settle_listing(&mut s, &http).await;

        events.try_send(Event::ConnectionLost).unwrap();
        frame(&mut s);
        http.quiet().await;
        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        settle_listing(&mut s, &http).await;
        events.try_send(Event::AgentHint(true)).unwrap();
        frame(&mut s);
        settle_listing(&mut s, &http).await;
        frame(&mut s);
        http.quiet().await;

        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        let package = serde_json::json!([{
            "manifest": {"id": "test.retry", "name": "Retry", "version": "1.0", "permissions": []},
            "digest": "fixture",
            "enabled": true
        }]);
        reply_to_listing(&mut s, http.accept().await, 200, package.clone()).await;
        let old_sources = http.accept().await;
        assert!(
            old_sources
                .header
                .starts_with("GET /api/panel-scripts/test.retry/sources?")
        );
        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        reply_to_listing(&mut s, http.accept().await, 200, package.clone()).await;
        old_sources.reply(403, serde_json::json!({})).await;
        wait(async {
            while s.panel_scripts.list_retry_at.is_none() {
                frame(&mut s);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        let retry = s.panel_scripts.list_retry_at.unwrap();
        poll(&mut s, retry, &mut Tx::default());
        reply_to_listing(&mut s, http.accept().await, 200, package).await;
        assert!(
            http.accept()
                .await
                .header
                .starts_with("GET /api/panel-scripts/test.retry/sources?")
        );
    });
}

#[test]
fn same_project_conversation_switch_reuses_listing_while_project_change_and_refresh_revalidate() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        let (events, incoming) = bounded(4);
        s.incoming = Some(incoming);
        frame(&mut s);
        let installed = json!([package_row()]);
        reply_to_listing(&mut s, http.accept().await, 200, installed.clone()).await;
        assert_eq!(s.panel_scripts.installed().len(), 1);
        assert_eq!(s.panel_scripts.installed()[0].id, "test.design");
        http.quiet().await;

        // Switching conversations in the same project (with launcher) through the real
        // `Event::AgentHint(true)` stream-connect path keeps the already-listed catalogue.
        let mut next_session = http.backend.clone();
        next_session.session = "session-2".into();
        s.loading_from_connected_workspace = true;
        s.conversation_stream_connected = false;
        s.panel_scripts.attach(Some(&next_session));
        frame(&mut s);
        s.panel_scripts.bind(Some(&next_session));
        events.try_send(Event::AgentHint(true)).unwrap();
        for _ in 0..4 {
            frame(&mut s);
        }
        assert!(s.conversation_stream_connected);
        assert_eq!(s.panel_scripts.installed().len(), 1);
        http.quiet().await;

        // Switching conversations in the same connected workspace without a launcher also keeps
        // demand steady across the transient stream handoff and real `AgentHint(true)`.
        s.screen = crate::Screen::Chat { launcher: None };
        let mut third_session = http.backend.clone();
        third_session.session = "session-3".into();
        s.loading_from_connected_workspace = true;
        s.conversation_stream_connected = false;
        s.panel_scripts.attach(Some(&third_session));
        frame(&mut s);
        s.panel_scripts.bind(Some(&third_session));
        events.try_send(Event::AgentHint(true)).unwrap();
        for _ in 0..4 {
            frame(&mut s);
        }
        assert!(s.conversation_stream_connected);
        assert_eq!(s.panel_scripts.installed().len(), 1);
        http.quiet().await;

        // A real disconnect while a listing is in flight must fence the pre-disconnect reply
        // even if `Event::Preferences` sets `conversation_stream_connected` before
        // `Event::AgentHint(true)` arrives.
        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        let pre_disconnect = http.accept().await;
        events.try_send(Event::ConnectionLost).unwrap();
        frame(&mut s);
        events
            .try_send(Event::Preferences(
                codenomad_client::settings::Owner::Config,
            ))
            .unwrap();
        events.try_send(Event::AgentHint(true)).unwrap();
        frame(&mut s);
        let mut post_reconnect_row = package_row();
        post_reconnect_row["digest"] = json!("after-reconnect");
        reply_to_listing(&mut s, pre_disconnect, 200, json!([])).await;
        assert_eq!(s.panel_scripts.installed().len(), 1);
        reply_to_listing(
            &mut s,
            http.accept().await,
            200,
            json!([post_reconnect_row]),
        )
        .await;
        assert_eq!(s.panel_scripts.installed()[0].digest, "after-reconnect");
        http.quiet().await;

        // Even with an authenticated launcher where `ConnectionLost` + `Preferences` +
        // `AgentHint(true)` drain in one frame while the panel is hidden, reopening the panel
        // fences the pre-disconnect in-flight reply and fetches fresh inventory.
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(crate::launcher::Launcher::fixture())),
        };
        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        frame(&mut s);
        let hidden_pre_disconnect = http.accept().await;
        crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
        frame(&mut s);
        events.try_send(Event::ConnectionLost).unwrap();
        events
            .try_send(Event::Preferences(
                codenomad_client::settings::Owner::Config,
            ))
            .unwrap();
        events.try_send(Event::AgentHint(true)).unwrap();
        frame(&mut s);
        crate::shell::toggle_panel(&mut s, 1, &mut Tx::default());
        frame(&mut s);
        reply_to_listing(&mut s, hidden_pre_disconnect, 200, json!([])).await;
        assert_eq!(s.panel_scripts.installed()[0].digest, "after-reconnect");
        reply_to_listing(&mut s, http.accept().await, 200, installed.clone()).await;
        assert_eq!(s.panel_scripts.installed()[0].digest, "reviewed");
        http.quiet().await;

        // Explicit refresh revalidates both the installed inventory and the online catalogue.
        s.panel_scripts.refresh(&s.wake);
        let mut seen_list = false;
        let mut seen_catalog = false;
        for _ in 0..2 {
            let request = http.accept().await;
            if request.header.starts_with("GET /api/panel-scripts ") {
                seen_list = true;
                reply_to_listing(&mut s, request, 200, installed.clone()).await;
            } else {
                assert!(
                    request
                        .header
                        .starts_with("GET /api/panel-scripts/catalog ")
                );
                seen_catalog = true;
                request.reply(200, json!([])).await;
            }
        }
        assert!(seen_list && seen_catalog);
        until(&mut s, |host| !host.reading()).await;
        http.quiet().await;

        // A mutation revalidates immediately after settling.
        let target = s.panel_scripts.installed()[0].clone();
        s.panel_scripts.set_enabled(&target, true, &s.wake);
        let mutate = http.accept().await;
        assert!(
            mutate
                .header
                .starts_with("PATCH /api/panel-scripts/test.design ")
        );
        mutate.reply(200, json!({"ok": true})).await;
        until(&mut s, |host| host.changing.is_none()).await;
        reply_to_listing(&mut s, http.accept().await, 200, installed).await;
        http.quiet().await;

        // Changing project/workspace clears the prior listing and fetches once for the new one.
        let mut other_project = http.backend.clone();
        other_project.workspace = "workspace-other".into();
        other_project.session = "session-other".into();
        s.panel_scripts.attach(Some(&other_project));
        assert!(s.panel_scripts.installed().is_empty());
        frame(&mut s);
        settle_listing(&mut s, &http).await;
        for _ in 0..4 {
            frame(&mut s);
        }
        http.quiet().await;
    });
}

#[test]
fn failed_source_does_not_loop_on_unchanged_digest_and_list_errors_back_off() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        let mut now = 10.0;
        let step = |s: &mut State, t: f64| {
            let mut tx = Tx::default();
            poll(s, t, &mut tx);
        };

        // Transient list errors back off 4s -> 8s -> 16s -> 32s -> 60s -> 60s, then reset on Ok.
        step(&mut s, now);
        for expected_delay in [4.0, 8.0, 16.0, 32.0, 60.0, 60.0] {
            // `retry_read` retries transient errors once after 250ms before settling.
            let first = http.accept().await;
            assert!(first.header.starts_with("GET /api/panel-scripts "));
            first.reply(503, json!({})).await;
            let second = http.accept().await;
            assert!(second.header.starts_with("GET /api/panel-scripts "));
            let pending = s.panel_scripts.listing.as_ref().unwrap().clone();
            second.reply(503, json!({})).await;
            wait(async {
                while pending.is_empty() && !pending.is_closed() {
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
            })
            .await;
            step(&mut s, now);
            assert_eq!(s.panel_scripts.list_retry_at, Some(now + expected_delay));
            now += expected_delay;
            step(&mut s, now);
        }

        // A clean Ok resets the list backoff back to 0 and loads the enabled package.
        let pkg = |digest: &str| {
            json!([{
                "manifest": {"id": "test.broken", "name": "Broken", "version": "1.0", "permissions": []},
                "digest": digest,
                "enabled": true
            }])
        };
        reply_to_listing(&mut s, http.accept().await, 200, pkg("v1")).await;
        assert_eq!(s.panel_scripts.list_retry_failures, 0);
        assert!(s.panel_scripts.list_retry_at.is_none());

        // Source load fails with no intervening listing change.
        let src = http.accept().await;
        assert!(
            src.header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );
        src.reply(500, json!({})).await;
        wait(async {
            while s.panel_scripts.list_retry_at.is_none() {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;

        // Confirmation list returns the same (id, digest): failed_loads retains it and stays quiet.
        let retry_at = s.panel_scripts.list_retry_at.unwrap();
        now = retry_at;
        step(&mut s, now);
        reply_to_listing(&mut s, http.accept().await, 200, pkg("v1")).await;
        assert!(s.panel_scripts.list_retry_at.is_none());
        assert!(s.panel_scripts.failed_loads.contains_key("test.broken"));
        for offset in 1..=5 {
            step(&mut s, now + f64::from(offset) * 10.0);
        }
        http.quiet().await;

        // Changing the digest clears the failed entry and retries sources once.
        s.panel_scripts.revalidate();
        step(&mut s, now + 60.0);
        reply_to_listing(&mut s, http.accept().await, 200, pkg("v2")).await;
        assert!(!s.panel_scripts.failed_loads.contains_key("test.broken"));
        let next_src = http.accept().await;
        assert!(
            next_src
                .header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );
        assert!(next_src.header.contains("digest=v2"));
        next_src.reply(500, json!({})).await;
    });
}

async fn reply_to_listing_at(
    s: &mut State,
    request: HttpRequest,
    status: u16,
    rows: serde_json::Value,
    now: f64,
) {
    assert!(request.header.starts_with("GET /api/panel-scripts "));
    let pending = s.panel_scripts.listing.as_ref().unwrap().clone();
    request.reply(status, rows).await;
    wait(async {
        while pending.is_empty() && !pending.is_closed() {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    })
    .await;
    let mut tx = Tx::default();
    crate::chat::events::poll_chat(s, 64);
    crate::workspace::poll(s, now, &mut tx);
    poll(s, now, &mut tx);
}

#[test]
fn in_flight_source_failure_after_refresh_or_mutation_retries_after_new_listing() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        let now = 10.0;
        let step = |s: &mut State, t: f64| {
            let mut tx = Tx::default();
            poll(s, t, &mut tx);
        };
        let pkg = json!([{
            "manifest": {"id": "test.broken", "name": "Broken", "version": "1.0", "permissions": []},
            "digest": "v1",
            "enabled": true
        }]);

        step(&mut s, now);
        reply_to_listing_at(&mut s, http.accept().await, 200, pkg.clone(), now).await;
        let stale_src = http.accept().await;
        assert!(
            stale_src
                .header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );

        // Explicit refresh while sources are still in flight: failing the pre-refresh source
        // before the refresh listing settles marks `retry_once` and retries once the listing lands.
        s.panel_scripts.refresh(&s.wake);
        let mut refresh_list = None;
        for _ in 0..2 {
            let request = http.accept().await;
            if request.header.starts_with("GET /api/panel-scripts ") {
                refresh_list = Some(request);
            } else {
                assert!(
                    request
                        .header
                        .starts_with("GET /api/panel-scripts/catalog ")
                );
                request.reply(200, json!([])).await;
            }
        }
        stale_src.reply(500, json!({})).await;
        wait(async {
            while s.panel_scripts.loading.contains_key("test.broken") {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        assert!(
            s.panel_scripts
                .failed_loads
                .get("test.broken")
                .is_some_and(|failed| failed.retry_once)
        );
        reply_to_listing_at(&mut s, refresh_list.unwrap(), 200, pkg.clone(), now).await;
        assert!(!s.panel_scripts.failed_loads.contains_key("test.broken"));
        wait(async {
            while s.panel_scripts.cataloguing.is_some() {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        let after_refresh_src = http.accept().await;
        assert!(
            after_refresh_src
                .header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );

        // Completed mutation (`done.is_ok()`) while sources are in flight: failing the pre-mutation
        // source before the post-mutation listing settles also marks `retry_once` and retries.
        let target = s.panel_scripts.installed()[0].clone();
        s.panel_scripts.set_enabled(&target, true, &s.wake);
        let mutate = http.accept().await;
        assert!(
            mutate
                .header
                .starts_with("PATCH /api/panel-scripts/test.broken ")
        );
        mutate.reply(200, json!({"ok": true})).await;
        wait(async {
            while s.panel_scripts.changing.is_some() {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        let post_mutation_list = http.accept().await;
        assert!(
            post_mutation_list
                .header
                .starts_with("GET /api/panel-scripts ")
        );
        after_refresh_src.reply(500, json!({})).await;
        wait(async {
            while s.panel_scripts.loading.contains_key("test.broken") {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        assert!(
            s.panel_scripts
                .failed_loads
                .get("test.broken")
                .is_some_and(|failed| failed.retry_once)
        );
        reply_to_listing_at(&mut s, post_mutation_list, 200, pkg, now).await;
        assert!(!s.panel_scripts.failed_loads.contains_key("test.broken"));
        let after_mutation_src = http.accept().await;
        assert!(
            after_mutation_src
                .header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );
        after_mutation_src.reply(500, json!({})).await;
    });
}

#[test]
fn revalidate_retries_failed_source_once_on_unchanged_digest_then_stays_quiet() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = ready(&http);
        let (events, incoming) = bounded(4);
        s.incoming = Some(incoming);
        let mut now = 10.0;
        let step = |s: &mut State, t: f64| {
            let mut tx = Tx::default();
            crate::chat::events::poll_chat(s, 64);
            crate::workspace::poll(s, t, &mut tx);
            poll(s, t, &mut tx);
        };
        let pkg = json!([{
            "manifest": {"id": "test.broken", "name": "Broken", "version": "1.0", "permissions": []},
            "digest": "v1",
            "enabled": true
        }]);

        // Initial load fails and settles into `failed_loads` after the 4s confirmation listing.
        step(&mut s, now);
        reply_to_listing_at(&mut s, http.accept().await, 200, pkg.clone(), now).await;
        let src = http.accept().await;
        assert!(
            src.header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );
        src.reply(500, json!({})).await;
        wait(async {
            while s.panel_scripts.list_retry_at.is_none() {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        now = s.panel_scripts.list_retry_at.unwrap();
        step(&mut s, now);
        reply_to_listing_at(&mut s, http.accept().await, 200, pkg.clone(), now).await;
        assert!(s.panel_scripts.list_retry_at.is_none());
        assert!(
            s.panel_scripts
                .failed_loads
                .get("test.broken")
                .is_some_and(|failed| !failed.retry_once)
        );
        http.quiet().await;

        // `PanelScriptsChanged` revalidates: marks `retry_once` without premature refetch,
        // retries once after the listing returns the same digest, and stays quiet after the
        // subsequent 4s confirmation listing if it fails again.
        events
            .try_send(Event::Workspace(WorkspaceEvent::PanelScriptsChanged))
            .unwrap();
        step(&mut s, now);
        assert!(
            s.panel_scripts
                .failed_loads
                .get("test.broken")
                .is_some_and(|failed| failed.retry_once)
        );
        reply_to_listing_at(&mut s, http.accept().await, 200, pkg.clone(), now).await;
        assert!(!s.panel_scripts.failed_loads.contains_key("test.broken"));
        let retry_src = http.accept().await;
        assert!(
            retry_src
                .header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );
        retry_src.reply(500, json!({})).await;
        wait(async {
            while s.panel_scripts.list_retry_at.is_none() {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        now = s.panel_scripts.list_retry_at.unwrap();
        step(&mut s, now);
        reply_to_listing_at(&mut s, http.accept().await, 200, pkg.clone(), now).await;
        assert!(s.panel_scripts.list_retry_at.is_none());
        assert!(
            s.panel_scripts
                .failed_loads
                .get("test.broken")
                .is_some_and(|failed| !failed.retry_once)
        );
        for offset in 1..=5 {
            step(&mut s, now + f64::from(offset) * 10.0);
        }
        http.quiet().await;

        // Stream reconnect revalidates via the same path and retries once on unchanged digest,
        // then stays quiet again after the 4s confirmation listing if it still fails.
        now += 60.0;
        events.try_send(Event::ConnectionLost).unwrap();
        step(&mut s, now);
        events.try_send(Event::AgentHint(true)).unwrap();
        step(&mut s, now);
        reply_to_listing_at(&mut s, http.accept().await, 200, pkg.clone(), now).await;
        assert!(!s.panel_scripts.failed_loads.contains_key("test.broken"));
        let reconnect_src = http.accept().await;
        assert!(
            reconnect_src
                .header
                .starts_with("GET /api/panel-scripts/test.broken/sources?")
        );
        reconnect_src.reply(500, json!({})).await;
        wait(async {
            while s.panel_scripts.list_retry_at.is_none() {
                step(&mut s, now);
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await;
        now = s.panel_scripts.list_retry_at.unwrap();
        step(&mut s, now);
        reply_to_listing_at(&mut s, http.accept().await, 200, pkg, now).await;
        assert!(s.panel_scripts.list_retry_at.is_none());
        assert!(
            s.panel_scripts
                .failed_loads
                .get("test.broken")
                .is_some_and(|failed| !failed.retry_once)
        );
        for offset in 1..=5 {
            step(&mut s, now + f64::from(offset) * 10.0);
        }
        http.quiet().await;
    });
}
