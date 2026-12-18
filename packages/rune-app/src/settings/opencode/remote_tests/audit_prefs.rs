use super::*;
use std::sync::Arc;
use tokio::net::TcpListener;

fn runtime_with_status(prefs: Preferences, data: Value) -> rune::Runtime<Harness> {
    let mut status = Status::default();
    status.authority = prefs.backend.as_ref().map(|b| b.client_id.clone());
    status.set_parsed_status(Some(service::parse_status(data).unwrap()), false);
    let mut rt = rune::Runtime::new(
        Harness {
            status,
            logging: logging::Logging::default(),
            shared: Rc::new(RefCell::new(prefs)),
            servers_support: ServersSupport::Unsupported,
            wake: Arc::new(|| {}),
        },
        render_harness,
        (920.0, 1200.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt
}

#[test]
fn audit_prefs_foreign_install_shows_the_blocking_path() {
    let rt = runtime_with_status(
        Preferences::default(),
        json!({
            "state":"update_required", "currentVersion":"1.15.1", "minimumVersion":"2.4.2",
            "installationSource":"path", "canUpgrade":false,
            "foreignInstallation":{
                "path":"/opt/bin/opencode", "version":"1.15.1", "source":"unknown",
                "blocked":{"reason":"occupied", "path":"/fixture/bin/opencode"}
            }
        }),
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("/fixture/bin/opencode"));
}

#[test]
fn audit_prefs_configured_binary_is_visible_without_recent_history() {
    let mut prefs = Preferences::default();
    prefs.fixture_opencode("en");
    prefs.fixture_server(json!({"opencodeBinary":"/fixture/custom/opencode2"}));
    let rt = runtime_with_status(
        prefs,
        json!({"state":"ready", "binaryPath":"/fixture/custom/opencode2"}),
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("/fixture/custom/opencode2"));
}

#[test]
fn audit_prefs_current_binary_version_supersedes_saved_history() {
    let mut prefs = Preferences::default();
    prefs.fixture_opencode("en");
    prefs.fixture_server(json!({"opencodeBinary":"/alt/opencode2"}));
    prefs.fixture_state(json!({
        "opencodeBinaries":[
            {"path":"/alt/opencode2","version":"2.4.3"},
            {"path":"/other/opencode2","version":"2.4.4"}
        ]
    }));
    let rt = runtime_with_status(
        prefs,
        json!({"state":"ready", "binaryPath":"/alt/opencode2", "currentVersion":"2.5.1"}),
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("v2.5.1") && !tree.contains("2.4.3"));
    assert!(tree.contains("v2.4.4"));
}

#[test]
fn audit_prefs_transport_loss_discards_queued_service_restart() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let backend = Backend::unauthenticated(&base).unwrap();
        let mut rt = runtime_with_status(
            seed_prefs(backend, false, json!([])),
            json!({"state":"ready", "serviceState":"restart_available", "canRestart":true}),
        );
        click(&mut rt, "opencode-restart");
        assert_eq!(rt.state.status.queued_action, Some(ServiceAction::Restart));
        rt.update(|h, _| {
            let mut prefs = h.shared.borrow_mut();
            prefs.mark_transport_lost();
            assert!(prefs.can_retry());
            h.status.step(&mut prefs, &h.wake);
        });
        assert!(rt.state.status.service_flight.is_none());
        assert!(rt.state.status.queued_action.is_none());
    });
}

#[test]
fn audit_prefs_binary_change_fences_restart_until_new_status() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let backend = Backend::unauthenticated(&base).unwrap();
        let mut rt = runtime_with_status(
            seed_prefs(backend, false, json!([])),
            json!({
                "state":"ready", "serviceState":"restart_available", "canRestart":true,
                "currentVersion":"2.5.1", "daemonVersion":"2.4.2", "installationSource":"path"
            }),
        );
        let step = |h: &mut Harness, _: &mut rune::Tx| {
            h.status.step(&mut h.shared.borrow_mut(), &h.wake);
        };
        rt.update(step);
        rt.frame(0.02);
        assert!(rt.find("opencode-restart").is_some());
        rt.state
            .shared
            .borrow_mut()
            .fixture_server(json!({"opencodeBinary":"/alt/opencode2"}));
        rt.update(step);
        rt.frame(0.02);
        if rt.find("opencode-restart").is_some() {
            click(&mut rt, "opencode-restart");
            rt.update(step);
        }
        assert!(
            rt.state.status.service_flight.is_none(),
            "restart used the previous binary's status"
        );
    });
}
