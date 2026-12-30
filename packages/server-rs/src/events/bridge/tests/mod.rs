mod lanes_load;
mod owner_and_move;
mod reconnect;
mod regression_events;
mod routing;
mod slow_git;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    IntegrationRelay,
    delivery::is_global,
    integration_event_for_relay,
    lanes::ROUTING_BYTES,
    normalize_raw_json,
    routes::{
        CachedLocation, ENTITY_LOCATION_LIMIT, EntityLocations, Held, LOCATION_TTL, Routes, SESSION_RECIPIENT_LIMIT,
        lane,
    },
    value_bytes,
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
    assert_eq!(
        key(json!({"type":"experimental.job.updated","data":{"info":{"id":"job_1","sessionID":"ses_job"}}})),
        "session:ses_job"
    );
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
    let dir = |s: &str| Some(CachedLocation::Directory(Arc::from(s)));
    assert_eq!(routes.location(gen0, "session.execution.started", Some("ses_a"), &json!({})), None);
    assert_eq!(routes.location(gen0, "session.text.delta", Some("ses_a"), &at("/w")), dir("/w"));
    assert_eq!(routes.location(gen0, "session.usage.updated", Some("ses_a"), &json!({})), dir("/w"));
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
    routes.learn(gen0, "ses_a", CachedLocation::Directory(Arc::from("/v")));
    let learned_until = routes.locations.lock().unwrap().1.sessions["ses_a"].0;
    assert_eq!(LOCATION_TTL, Duration::from_secs(20));
    assert!(
        learned_until.saturating_duration_since(Instant::now()) > Duration::from_secs(15),
        "learned session location uses 20 s TTL"
    );
    assert_eq!(routes.location(gen0, "session.text.delta", Some("ses_a"), &json!({})), dir("/v"));
    assert_eq!(
        routes.locations.lock().unwrap().1.sessions["ses_a"].0,
        learned_until,
        "locationless delta hits must not slide the TTL past the bounded out-of-band window"
    );
    routes.locations.lock().unwrap().1.sessions.get_mut("ses_a").unwrap().0 = Instant::now() - Duration::from_millis(1);
    assert_eq!(
        routes.location(gen0, "session.usage.updated", Some("ses_a"), &json!({})),
        None,
        "expired after LOCATION_TTL"
    );
    routes.learn(gen0, "ses_a", CachedLocation::Directory(Arc::from("/v")));
    assert_eq!(routes.location(gen0, "session.deleted", Some("ses_a"), &json!({})), None);
    assert!(
        !routes.locations.lock().unwrap().1.sessions.contains_key("ses_a"),
        "session.deleted immediately evicts cached location"
    );
    let gen1 = routes.reset_locations();
    routes.learn(gen0, "ses_a", CachedLocation::Directory(Arc::from("/stale")));
    assert_eq!(
        routes.location(gen1, "session.usage.updated", Some("ses_a"), &json!({})),
        None,
        "stale subscription worker cannot repopulate locations after reconnect"
    );
}

#[test]
fn repeated_located_events_reuse_cached_directory_arc() {
    let routes = Routes::default();
    let gen0 = routes.reset_locations();
    let at = |dir: &str| json!({"location":{"directory":dir}});
    let CachedLocation::Directory(a1) =
        routes.location(gen0, "session.text.delta", Some("ses_reuse"), &at("/repo/a")).unwrap()
    else {
        panic!("expected directory for /repo/a");
    };
    let CachedLocation::Directory(a2) =
        routes.location(gen0, "session.text.delta", Some("ses_reuse"), &at("/repo/a")).unwrap()
    else {
        panic!("expected directory for /repo/a");
    };
    assert!(Arc::ptr_eq(&a1, &a2), "repeated located event on same directory must reuse Arc<str>");

    let CachedLocation::Directory(b1) =
        routes.location(gen0, "session.text.delta", Some("ses_reuse"), &at("/repo/b")).unwrap()
    else {
        panic!("expected directory for /repo/b");
    };
    assert!(!Arc::ptr_eq(&a2, &b1));
    assert_eq!(&*b1, "/repo/b");
    let CachedLocation::Directory(b2) =
        routes.location(gen0, "session.text.delta", Some("ses_reuse"), &at("/repo/b")).unwrap()
    else {
        panic!("expected directory for /repo/b");
    };
    assert!(Arc::ptr_eq(&b1, &b2));

    let CachedLocation::Directory(moved) =
        routes.location(gen0, "session.moved", Some("ses_reuse"), &at("/repo/b")).unwrap()
    else {
        panic!("expected directory on session.moved");
    };
    assert_eq!(&*moved, "/repo/b");
    assert_eq!(routes.location(gen0, "session.usage.updated", Some("ses_reuse"), &json!({})), None);

    let CachedLocation::Directory(rebuilt) =
        routes.location(gen0, "session.text.delta", Some("ses_reuse"), &at("/repo/b")).unwrap()
    else {
        panic!("expected directory after recreate");
    };
    assert_eq!(&*rebuilt, "/repo/b");
    routes.locations.lock().unwrap().1.sessions.get_mut("ses_reuse").unwrap().0 =
        Instant::now() - Duration::from_millis(1);
    assert_eq!(routes.location(gen0, "session.usage.updated", Some("ses_reuse"), &json!({})), None);
}

#[test]
fn pty_shell_and_form_locationless_events_cache_and_fallback_to_info_cwd() {
    let routes = Routes::default();
    let gen0 = routes.reset_locations();
    let dir = |s: &str| Some(CachedLocation::Directory(Arc::from(s)));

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
    let mut bounded = EntityLocations::default();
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

    let max_app = json!({
        "type": "rpc.neuralnomads.a2345678901234567890123456789012.status_changed",
        "location": {"directory": "/repo"},
        "data": {}
    });
    assert_eq!(integration_event_for_relay(max_app.clone()), IntegrationRelay::Relay(max_app));

    for dropped in [
        json!({"type": "rpc.neuralnomads.my-app.other_event", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.BadApp.status_changed", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.9app.status_changed", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads..status_changed", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.a23456789012345678901234567890123.status_changed", "location": {"directory": "/repo"}, "data": {}}),
        json!({"type": "rpc.neuralnomads.my-app.status_changed\n", "location": {"directory": "/repo"}, "data": {}}),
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

#[test]
fn normalize_raw_json_keeps_single_line_wire_and_compacts_multiline() {
    let event = json!({"type": "session.text.delta", "data": {"delta": "a\nb"}});
    let raw = r#"{"type":"session.text.delta","data":{"delta":"a\nb"}}"#;
    assert_eq!(normalize_raw_json(Some(raw.to_owned()), &event), raw);
    assert_eq!(
        normalize_raw_json(Some("{\n  \"type\": \"session.text.delta\"\n}".to_owned()), &event),
        event.to_string()
    );
    assert_eq!(normalize_raw_json(Some(format!(" {raw} ")), &event), event.to_string());
    assert_eq!(normalize_raw_json(None, &event), event.to_string());
}

#[test]
fn value_bytes_counts_shallow_deep_and_oversized_values() {
    let entry_overhead = std::mem::size_of::<Value>() + 64;
    let shallow = json!({ "a": ["hello", 1, true, null] });
    let Value::Object(ref shallow_map) = shallow else { unreachable!() };
    let (sk, sv) = shallow_map.iter().next().unwrap();
    let Value::Array(ref arr) = *sv else { unreachable!() };
    let Value::String(ref hello_str) = arr[0] else { unreachable!() };
    let expected_shallow = std::mem::size_of::<Value>()
        + entry_overhead
        + sk.capacity()
        + arr.capacity() * std::mem::size_of::<Value>()
        + hello_str.capacity();
    assert_eq!(value_bytes(&shallow), expected_shallow);

    // 80 alternating levels cross the depth=32 spill boundary twice without overflowing the stack.
    let mut deep = Value::String("leaf".to_owned());
    for i in 0..80 {
        deep = if i % 2 == 0 {
            Value::Array(vec![deep])
        } else {
            let mut map = serde_json::Map::new();
            map.insert("k".to_owned(), deep);
            Value::Object(map)
        };
    }
    let mut expected_deep = std::mem::size_of::<Value>();
    let mut cursor = &deep;
    loop {
        match cursor {
            Value::String(s) => {
                expected_deep += s.capacity();
                break;
            }
            Value::Array(items) => {
                expected_deep += items.capacity() * std::mem::size_of::<Value>();
                cursor = &items[0];
            }
            Value::Object(map) => {
                let (k, v) = map.iter().next().unwrap();
                expected_deep += entry_overhead + k.capacity();
                cursor = v;
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(value_bytes(&deep), expected_deep);

    let huge = json!({ "payload": "x".repeat(ROUTING_BYTES + 1) });
    assert!(value_bytes(&huge) > ROUTING_BYTES);
}

pub(super) fn drain_hub(app: &App, sub: &crate::events::hub::Sub) -> Vec<Value> {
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

#[tokio::test]
async fn eager_opencode_boot_starts_bridge_acquisition_without_open_workspaces() {
    let dir = crate::shared::test_dir("bridge-eager-boot");
    let make_empty = || {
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
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let native = crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into());
        Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            native,
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ))
    };

    // Lazy mode (default): stays parked at generation 0 with zero open workspaces.
    let lazy_app = make_empty();
    let lazy_stop = tokio_util::sync::CancellationToken::new();
    let lazy_task = tokio::spawn(super::bridge_with_boot(lazy_app.clone(), lazy_stop.clone(), false));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(lazy_app.inner.lock().unwrap().generation, 0);
    lazy_stop.cancel();
    lazy_task.await.unwrap();

    // Eager boot mode (`--start-opencode-on-boot`): enters acquisition immediately with zero workspaces.
    let eager_app = make_empty();
    let eager_stop = tokio_util::sync::CancellationToken::new();
    let eager_task = tokio::spawn(super::bridge_with_boot(eager_app.clone(), eager_stop.clone(), true));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while eager_app.inner.lock().unwrap().generation == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        eager_app.inner.lock().unwrap().generation >= 1,
        "eager boot must start OpenCode acquisition without workspaces"
    );
    eager_stop.cancel();
    eager_task.await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
