mod routing;

use std::{sync::Arc, time::Duration};

use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    IntegrationRelay,
    delivery::is_global,
    integration_event_for_relay,
    routes::{CachedLocation, ENTITY_LOCATION_LIMIT, EntityLocations, Held, Routes, SESSION_RECIPIENT_LIMIT, lane},
};
use crate::{App, Shared};

#[test]
fn session_recipients_follow_the_reference_bound() {
    let mut held = Held::default();
    let w = Uuid::new_v4();
    for i in 0..=SESSION_RECIPIENT_LIMIT {
        held.remember(&format!("ses_{i}"), w);
    }
    assert!(!held.has("ses_0", w), "oldest session evicted");
    assert!(held.has(&format!("ses_{SESSION_RECIPIENT_LIMIT}"), w));
    assert_eq!(held.sessions.len(), SESSION_RECIPIENT_LIMIT);
    held.forget(&format!("ses_{SESSION_RECIPIENT_LIMIT}"), w);
    assert!(!held.has(&format!("ses_{SESSION_RECIPIENT_LIMIT}"), w));
    assert_eq!(held.order.len(), held.sessions.len());
}

#[test]
fn lanes_follow_the_reference_event_keys() {
    let key = |event: Value| lane(&event);
    assert_eq!(key(json!({"type":"session.text.delta","data":{"sessionID":"ses_a"}})), "session:ses_a");
    assert_eq!(key(json!({"type":"form.created","data":{"form":{"sessionID":"ses_a"}}})), "session:ses_a");
    assert_eq!(key(json!({"type":"pty.updated","data":{"info":{"id":"pty_1"}}})), "pty:pty_1");
    assert_eq!(key(json!({"type":"shell.created","data":{"id":"sh_1"}})), "shell:sh_1");
    let located = |dir: &str| json!({"type":"file.edited","location":{"directory":dir},"data":{"sessionID":"global"}});
    assert_eq!(key(located("/a")), key(located("/a")));
    assert_ne!(key(located("/a")), key(located("/b")));
}

#[test]
fn located_events_feed_the_session_location_cache_until_a_move() {
    let routes = Routes::default();
    let gen0 = routes.reset_locations();
    let at = |dir: &str| json!({"location":{"directory":dir}});
    let dir = |s: &str| Some(CachedLocation::Directory(s.to_owned()));
    assert_eq!(routes.location(gen0, "session.execution.started", Some("ses_a"), &json!({})), None);
    assert_eq!(routes.location(gen0, "session.text.delta", Some("ses_a"), &at("/w")), dir("/w"));
    assert_eq!(routes.location(gen0, "session.usage.updated", Some("ses_a"), &json!({})), dir("/w"));
    let created = json!({"data":{"location":{"directory":"/new"}}});
    assert_eq!(routes.location(gen0, "session.created", Some("ses_new"), &created), dir("/new"));
    let scoped = json!({"location":{"directory":"/remote","workspaceID":"x"}});
    assert_eq!(
        routes.location(gen0, "session.text.delta", Some("ses_b"), &scoped),
        Some(CachedLocation::ForeignWorkspace)
    );
    assert_eq!(
        routes.location(gen0, "session.usage.updated", Some("ses_b"), &json!({})),
        Some(CachedLocation::ForeignWorkspace),
        "a scoped location is remembered as foreign rather than routed locally"
    );
    assert_eq!(routes.location(gen0, "session.moved", Some("ses_a"), &at("/w")), dir("/w"));
    assert_eq!(
        routes.location(gen0, "session.usage.updated", Some("ses_a"), &json!({})),
        None,
        "a move forgets the location"
    );
    let moved = json!({"location":{"directory":"/w"},"data":{"location":{"directory":"/v"}}});
    assert_eq!(routes.location(gen0, "session.moved", Some("ses_a"), &moved), dir("/w"));
    assert_eq!(routes.location(gen0, "session.usage.updated", Some("ses_a"), &json!({})), dir("/v"));
    routes.forget_lane("session:ses_a", gen0);
    assert_eq!(routes.location(gen0, "session.usage.updated", Some("ses_a"), &json!({})), None);
    routes.learn(gen0, "ses_a", CachedLocation::Directory("/v".to_owned()));
    assert_eq!(routes.location(gen0, "session.usage.updated", Some("ses_a"), &json!({})), dir("/v"));
    let gen1 = routes.reset_locations();
    routes.learn(gen0, "ses_a", CachedLocation::Directory("/stale".to_owned()));
    assert_eq!(
        routes.location(gen1, "session.usage.updated", Some("ses_a"), &json!({})),
        None,
        "stale subscription worker cannot repopulate locations after reconnect"
    );
}

#[test]
fn pty_shell_and_form_locationless_events_cache_and_fallback_to_info_cwd() {
    let routes = Routes::default();
    let gen0 = routes.reset_locations();
    let dir = |s: &str| Some(CachedLocation::Directory(s.to_owned()));

    // PTY created without envelope location falls back to data.info.cwd and caches for exited/deleted.
    assert_eq!(
        routes.location(
            gen0,
            "pty.created",
            None,
            &json!({"type":"pty.created","data":{"info":{"id":"pty-1","cwd":"/repo-b"}}})
        ),
        dir("/repo-b")
    );
    assert_eq!(
        routes.location(gen0, "pty.exited", None, &json!({"type":"pty.exited","data":{"id":"pty-1","exitCode":0}})),
        dir("/repo-b")
    );
    assert_eq!(
        routes.location(gen0, "pty.deleted", None, &json!({"type":"pty.deleted","data":{"id":"pty-1"}})),
        dir("/repo-b")
    );
    assert_eq!(
        routes.location(gen0, "pty.exited", None, &json!({"type":"pty.exited","data":{"id":"pty-1"}})),
        None,
        "pty.deleted evicts cached location"
    );

    // Shell created without envelope location falls back to data.info.cwd and caches for exited/deleted.
    assert_eq!(
        routes.location(
            gen0,
            "shell.created",
            None,
            &json!({"type":"shell.created","data":{"info":{"id":"sh-1","cwd":"/repo-b"}}})
        ),
        dir("/repo-b")
    );
    assert_eq!(
        routes.location(gen0, "shell.exited", None, &json!({"type":"shell.exited","data":{"id":"sh-1","exit":0}})),
        dir("/repo-b")
    );
    assert_eq!(
        routes.location(gen0, "shell.deleted", None, &json!({"type":"shell.deleted","data":{"id":"sh-1"}})),
        dir("/repo-b")
    );
    assert_eq!(
        routes.location(gen0, "shell.exited", None, &json!({"type":"shell.exited","data":{"id":"sh-1"}})),
        None,
        "shell.deleted evicts cached location"
    );

    // Foreign workspaceID on located pty.created stays foreign even if follow-up pty.updated has local info.cwd.
    assert_eq!(
        routes.location(
            gen0,
            "pty.created",
            None,
            &json!({
                "type":"pty.created",
                "location":{"directory":"/repo","workspaceID":"ws_foreign"},
                "data":{"info":{"id":"pty-f","cwd":"/repo"}}
            })
        ),
        Some(CachedLocation::ForeignWorkspace)
    );
    assert_eq!(
        routes.location(
            gen0,
            "pty.updated",
            None,
            &json!({"type":"pty.updated","data":{"info":{"id":"pty-f","cwd":"/repo/sub"}}})
        ),
        Some(CachedLocation::ForeignWorkspace)
    );
    assert_eq!(
        routes.location(gen0, "pty.deleted", None, &json!({"type":"pty.deleted","data":{"id":"pty-f"}})),
        Some(CachedLocation::ForeignWorkspace)
    );

    // Form location caches across locationless replied/cancelled and evicts on terminal event.
    assert_eq!(
        routes.location(
            gen0,
            "form.created",
            None,
            &json!({"type":"form.created","location":{"directory":"/repo"},"data":{"form":{"id":"frm-1","sessionID":"global"}}})
        ),
        dir("/repo")
    );
    assert_eq!(
        routes.location(gen0, "form.replied", None, &json!({"type":"form.replied","data":{"id":"frm-1"}})),
        dir("/repo")
    );
    assert_eq!(
        routes.location(gen0, "form.cancelled", None, &json!({"type":"form.cancelled","data":{"id":"frm-1"}})),
        None,
        "form.replied evicts cached form location"
    );
    assert_eq!(lane(&json!({"type":"form.replied","data":{"id":"frm-1"}})), "form:frm-1");

    // Reconnect resets all entity caches; cap at 1024 without TTL and refresh order on re-insert.
    let mut bounded = EntityLocations::<ENTITY_LOCATION_LIMIT>::default();
    for i in 0..ENTITY_LOCATION_LIMIT {
        bounded.insert(&format!("sh-{i}"), CachedLocation::Directory("/repo".into()));
    }
    // Re-inserting sh-0 refreshes its position so sh-1 is evicted first when the cap overflows.
    bounded.insert("sh-0", CachedLocation::Directory("/repo/refreshed".into()));
    bounded.insert(&format!("sh-{ENTITY_LOCATION_LIMIT}"), CachedLocation::Directory("/repo".into()));
    assert_eq!(bounded.entries.len(), ENTITY_LOCATION_LIMIT);
    assert_eq!(bounded.get("sh-0"), dir("/repo/refreshed"));
    assert_eq!(bounded.get("sh-1"), None);
    assert_eq!(bounded.get(&format!("sh-{ENTITY_LOCATION_LIMIT}")), dir("/repo"));

    assert_eq!(
        routes.location(
            gen0,
            "shell.created",
            None,
            &json!({"type":"shell.created","data":{"info":{"id":"sh-keep","cwd":"/repo"}}})
        ),
        dir("/repo")
    );
    let gen1 = routes.reset_locations();
    assert_eq!(
        routes.location(gen1, "shell.exited", None, &json!({"type":"shell.exited","data":{"id":"sh-keep"}})),
        None,
        "reset_locations clears pty/shell/form caches"
    );
}

#[test]
fn locationless_form_replies_do_not_restore_a_stale_session_directory() {
    let routes = Routes::default();
    let generation = routes.reset_locations();
    let session = Some("ses_move");
    let old = CachedLocation::Directory("/old".into());
    let new = CachedLocation::Directory("/new".into());
    let reply = |id: &str| json!({"data":{"id":id,"sessionID":"ses_move"}});

    routes.learn_form(generation, "form.created", "frm_old", "ses_move", old.clone());
    routes.learn(generation, "ses_move", new.clone());
    assert_eq!(routes.location(generation, "form.replied", session, &reply("frm_old")), Some(old.clone()));
    assert_eq!(routes.location(generation, "session.text.delta", session, &json!({})), Some(new.clone()));

    routes.learn_form(generation, "form.created", "frm_move", "ses_move", old.clone());
    routes.learn_form(generation, "form.created", "frm_other", "ses_other", old.clone());
    routes.location(generation, "session.moved", session, &json!({"data":{"location":{"directory":"/new"}}}));
    assert_eq!(routes.location(generation, "form.replied", session, &reply("frm_move")), Some(new.clone()));
    assert_eq!(
        routes.location(
            generation,
            "form.cancelled",
            session,
            &json!({"location":{"directory":"/old"},"data":{"id":"frm_late","sessionID":"ses_move"}}),
        ),
        Some(old.clone())
    );
    assert_eq!(routes.location(generation, "session.text.delta", session, &json!({})), Some(new));
    assert_eq!(
        routes.location(generation, "form.replied", Some("ses_other"), &json!({"data":{"id":"frm_other"}})),
        Some(old)
    );
}

#[test]
fn locationless_deletion_uses_then_retires_known_placement() {
    let routes = Routes::default();
    let generation = routes.reset_locations();
    let location = CachedLocation::Directory("/owned".into());
    routes.learn(generation, "ses_deleted", location.clone());
    assert_eq!(routes.location(generation, "session.deleted", Some("ses_deleted"), &json!({})), Some(location));
    assert_eq!(routes.location(generation, "session.text.delta", Some("ses_deleted"), &json!({})), None);
}

#[test]
fn integration_event_filter_sanitizes_rpc_and_preserves_integration_updated() {
    assert!(is_global("integration.updated"));
    let updated = json!({"type": "integration.updated", "data": {"id": "app-1"}});
    assert_eq!(integration_event_for_relay(updated.clone()), IntegrationRelay::Relay(updated));

    let allowed = json!({
        "type": "rpc.neuralnomads.my-app1.status_changed",
        "location": {"directory": "/repo", "extra": "secret"},
        "data": {"token": "do-not-leak", "nested": [1, 2]}
    });
    assert_eq!(
        integration_event_for_relay(allowed),
        IntegrationRelay::Relay(json!({
            "type": "rpc.neuralnomads.my-app1.status_changed",
            "location": {"directory": "/repo"},
            "data": {}
        }))
    );

    let hosts_with_ws = json!({
        "type": "rpc.neuralnomads.a.hosts_changed",
        "location": {"directory": "/repo", "workspaceID": "ws_remote", "extra": true},
        "data": {"hosts": ["internal"]}
    });
    assert_eq!(
        integration_event_for_relay(hosts_with_ws),
        IntegrationRelay::Relay(json!({
            "type": "rpc.neuralnomads.a.hosts_changed",
            "location": {"directory": "/repo", "workspaceID": "ws_remote"},
            "data": {}
        }))
    );

    for dropped in [
        json!({"type": "rpc.neuralnomads.my-app.other_event", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.BadApp.status_changed", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.9app.status_changed", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "location": null, "data": {}}),
    ] {
        assert_eq!(integration_event_for_relay(dropped.clone()), IntegrationRelay::Drop, "expected drop for {dropped}");
    }

    for malformed in [
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "location": {"workspaceID": "w"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "location": {"directory": "   "}, "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "location": {"directory": 123}, "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "location": {"directory": "/repo", "workspaceID": null}, "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "location": {"directory": "/repo", "workspaceID": ""}, "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed", "location": ["/repo"], "data": {}}),
    ] {
        assert_eq!(
            integration_event_for_relay(malformed.clone()),
            IntegrationRelay::Malformed,
            "expected malformed for {malformed}"
        );
    }
}

fn drain_hub(app: &App, sub: &crate::events::hub::Sub) -> Vec<Value> {
    let mut out = Vec::new();
    while let crate::events::hub::Next::Frame(text) = app.events.pop(sub) {
        out.push(serde_json::from_str(&text).unwrap());
    }
    out
}

pub(super) fn build_bridge_test_app(
    dir: &std::path::Path,
    ws_root: &std::path::Path,
    native_addr: std::net::SocketAddr,
) -> (Shared, crate::Workspace) {
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let native = crate::opencode::Native::test_connection(native_addr);
    let app = Arc::new(App::new(
        auth,
        0,
        dir.to_path_buf(),
        dir.to_path_buf(),
        false,
        settings,
        Value::Null,
        native,
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws = crate::Workspace {
        id: Uuid::new_v4(),
        request_id: None,
        path: ws_root.to_path_buf(),
        name: None,
        status: "running",
        proxy_path: "/workspaces/test/instance".into(),
        binary_id: std::path::PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": ws_root}),
        temporary: None,
    };
    {
        let mut inner = app.inner.lock().unwrap();
        inner.status = "connected";
        inner.generation = 1;
        inner.workspaces.push(ws.clone());
    }
    (app, ws)
}
