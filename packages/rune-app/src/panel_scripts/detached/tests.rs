use std::{cell::RefCell, rc::Rc, sync::Arc};

use codenomad_client::panel_scripts::Package;
use rune::Tx;

use super::{
    detach_active,
    floating::{FloatingState, poll_floating, render_floating, setup_floating},
    lock_bridge, poll_detached, request_reattach_for_test, simulate_os_close_for_test,
};
use crate::{State, backend::Backend};

fn sample_package(id: &str) -> Package {
    Package {
        id: id.to_owned(),
        name: "USD RTX".to_owned(),
        version: "0.1.0".to_owned(),
        api_version: 1,
        digest: "d1".to_owned(),
        author: "NeuralNomadsAI".to_owned(),
        license: "MIT".to_owned(),
        repository: "https://github.com/NeuralNomadsAI/opencode-integrations".to_owned(),
        description: "USD RTX viewport".to_owned(),
        permissions: vec!["session.context".into(), "integration.viewport".into()],
        enabled: true,
        integration_id: None,
        plugin_id: None,
    }
}

#[test]
fn detach_active_frees_right_panel_and_reattach_restores_extension() {
    let mut s = crate::init();
    let backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let mut backend = backend;
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));

    let pkg = sample_package("neuralnomads.usd");
    let modules = vec![(
        "init.js".to_owned(),
        "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };"
            .to_owned(),
    )];
    s.panel_scripts.packages.push(pkg.clone());
    s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
    s.panel_scripts.active = Some(pkg.id.clone());

    let mut tx = Tx::default();
    detach_active(&mut s, &mut tx);
    assert_eq!(s.panel_scripts.active, None);
    assert!(s.panel_scripts.is_detached("neuralnomads.usd"));

    // Request reattach from the floating window and poll
    request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
    let changed = poll_detached(&mut s, Some("ses-1".into()), "fr", true, &mut tx);
    assert!(changed);
    assert!(!s.panel_scripts.is_detached("neuralnomads.usd"));
    assert_eq!(s.panel_scripts.active.as_deref(), Some("neuralnomads.usd"));
}

#[test]
fn floating_prefill_cannot_cross_a_session_switch_while_queued() {
    let mut s = crate::init();
    let mut tx = Tx::default();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));
    super::super::poll(&mut s, 0.0, &mut tx);
    let mut pkg = sample_package("demo.calls");
    pkg.permissions.push("composer.prefill".into());
    let script = r#"
            require("@codenomad").composer.prefill({text:"first"});
            module.exports = { render() { return null; } };
        "#;
    s.panel_scripts
        .start_for_test(&pkg, vec![("init.js".into(), script.into())], &s.wake);
    s.panel_scripts.active = Some(pkg.id.clone());
    detach_active(&mut s, &mut tx);

    let mut floating = FloatingState::default();
    floating.bridge = s.panel_scripts.detached[&pkg.id].bridge.clone();
    floating.session_cell.replace(Some(backend.session.clone()));
    floating.pending = s.panel_scripts.detach_payload(&pkg.id);
    setup_floating(&mut floating, Arc::new(|| {}));
    poll_floating(&mut floating, 0.1, &mut tx);
    let queued = lock_bridge(&floating.bridge).prefills.len();
    assert_eq!(queued, 1);

    backend.session = "ses-2".into();
    s.panel_scripts.bind(Some(&backend));
    s.draft = rune::TextEdit::new("other draft");
    super::super::poll(&mut s, 0.2, &mut tx);
    assert_eq!(s.draft.text, "other draft");
}

#[test]
fn revoking_or_replacing_extension_closes_detached_window() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));

    let pkg = sample_package("neuralnomads.usd");
    let modules = vec![(
        "init.js".to_owned(),
        "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };"
            .to_owned(),
    )];
    s.panel_scripts.packages.push(pkg.clone());
    s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
    s.panel_scripts.active = Some(pkg.id.clone());

    let mut tx = Tx::default();
    detach_active(&mut s, &mut tx);
    assert!(s.panel_scripts.is_detached("neuralnomads.usd"));

    // Simulates disabling/removing the extension: running panel disappears.
    s.panel_scripts.panels.remove("neuralnomads.usd");
    let changed = poll_detached(&mut s, Some("ses-1".into()), "fr", true, &mut tx);
    assert!(changed);
    assert!(!s.panel_scripts.is_detached("neuralnomads.usd"));
}

#[test]
fn attaching_another_workspace_closes_detached_windows_on_drop() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));

    let pkg = sample_package("neuralnomads.usd");
    let modules = vec![(
        "init.js".to_owned(),
        "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };"
            .to_owned(),
    )];
    s.panel_scripts.packages.push(pkg.clone());
    s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
    s.panel_scripts.active = Some(pkg.id.clone());

    let mut tx = Tx::default();
    detach_active(&mut s, &mut tx);
    let bridge = s
        .panel_scripts
        .detached
        .get("neuralnomads.usd")
        .unwrap()
        .bridge
        .clone();
    assert!(!bridge.lock().unwrap().closed);

    // Switching workspaces replaces Host and drops DetachedWindow; its OS window must close.
    let mut other = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    other.workspace = "ws-2".into();
    s.panel_scripts.attach(Some(&other));
    assert!(
        bridge.lock().unwrap().closed,
        "dropping Host / DetachedWindow must close its floating window"
    );

    // Poisoning the bridge mutex must not panic during Drop::drop.
    let mut s2 = crate::init();
    s2.panel_scripts.attach(Some(&backend));
    s2.panel_scripts.packages.push(pkg.clone());
    s2.panel_scripts.start_for_test(
        &pkg,
        vec![(
            "init.js".to_owned(),
            "const ui = require('@rune/ui'); module.exports = { render() { return ui.text('USD'); } };"
                .to_owned(),
        )],
        &s2.wake,
    );
    s2.panel_scripts.active = Some(pkg.id.clone());
    detach_active(&mut s2, &mut tx);
    let poisoned_bridge = s2
        .panel_scripts
        .detached
        .get("neuralnomads.usd")
        .unwrap()
        .bridge
        .clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = poisoned_bridge.lock().unwrap();
        panic!("poison bridge mutex");
    }));
    assert!(poisoned_bridge.is_poisoned());
    s2.panel_scripts.attach(Some(&other));
    assert!(lock_bridge(&poisoned_bridge).closed);
}

#[test]
fn detached_panel_suspends_docked_copy_until_reattach_and_replays_missed_signals() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));

    let mut pkg = sample_package("neuralnomads.usd");
    pkg.permissions = vec![
        "session.context".into(),
        "panel.notes".into(),
        "repository.worktrees.read".into(),
    ];
    let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let ticks = 0;
            let notes = 0;
            let worktrees = 0;
            let notesSession = "";
            let worktreesSession = "";
            setInterval(() => { ticks += 1; }, 10);
            cn.notes.changed.Connect(() => {
                notes += 1;
                notesSession = cn.context().sessionId ?? "";
            });
            cn.worktrees.changed.Connect(() => {
                worktrees += 1;
                worktreesSession = cn.context().sessionId ?? "";
            });
            module.exports = {
                status() {
                    return `ticks:${ticks} notes:${notes}@${notesSession} worktrees:${worktrees}@${worktreesSession}`;
                },
                render() {
                    return ui.text(`ticks:${ticks}`);
                }
            };
        "#;
    let modules = vec![("init.js".to_owned(), script.to_owned())];
    s.panel_scripts.packages.push(pkg.clone());
    s.panel_scripts.start_for_test(&pkg, modules, &s.wake);
    s.panel_scripts.active = Some(pkg.id.clone());

    let read_status = |s: &State| -> String {
        s.panel_scripts
            .panels
            .get("neuralnomads.usd")
            .unwrap()
            .panel
            .script()
            .query("status", [])
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    };

    let mut tx = Tx::default();
    super::super::poll(&mut s, 0.0, &mut tx);
    super::super::poll(&mut s, 0.05, &mut tx);
    let before_detach = read_status(&s);
    assert!(
        before_detach.starts_with("ticks:1 "),
        "docked timer should run before detach, got {before_detach}"
    );

    // Seed docked viewport state so we can verify detach clears it.
    s.panel_scripts
        .panels
        .get("neuralnomads.usd")
        .unwrap()
        .lent
        .shared
        .viewport_states
        .lock()
        .unwrap()
        .insert("usd".into(), serde_json::json!({"status": "connected"}));

    detach_active(&mut s, &mut tx);
    assert!(
        s.panel_scripts
            .panels
            .get("neuralnomads.usd")
            .unwrap()
            .lent
            .shared
            .viewport_states
            .lock()
            .unwrap()
            .is_empty(),
        "detaching must reset docked viewport state and streams"
    );

    // While detached, switch conversation to ses-2 and fire signals; docked copy must stay suspended.
    s.panel_scripts.backend.as_mut().unwrap().session = "ses-2".into();
    super::super::poll(&mut s, 0.15, &mut tx);
    super::super::poll(&mut s, 0.25, &mut tx);
    s.panel_scripts.notes_changed("neuralnomads.usd");
    s.panel_scripts.worktrees_changed("ws-1");
    super::super::poll(&mut s, 0.35, &mut tx);
    assert_eq!(
        read_status(&s),
        "ticks:1 notes:0@ worktrees:0@",
        "docked copy must stay suspended while detached"
    );
    {
        let b = lock_bridge(
            &s.panel_scripts
                .detached
                .get("neuralnomads.usd")
                .unwrap()
                .bridge,
        );
        assert!(b.notes_changed && b.worktrees_changed);
        assert_eq!(b.session.as_deref(), Some("ses-2"));
    }

    // Single production poll() after reattach must update sessionId BEFORE replaying signals
    // AND resume docked timers in the same tick.
    request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
    super::super::poll(&mut s, 0.45, &mut tx);
    let after_reattach = read_status(&s);
    assert!(
        after_reattach.contains("notes:1@ses-2") && after_reattach.contains("worktrees:1@ses-2"),
        "reattaching must update context before replaying missed signals, got {after_reattach}"
    );
    assert!(
        !after_reattach.starts_with("ticks:1 "),
        "docked timer must resume in the same poll tick on reattach, got {after_reattach}"
    );
}

#[test]
fn os_close_of_detached_window_resumes_docked_copy() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));

    let mut pkg = sample_package("neuralnomads.usd");
    pkg.permissions = vec!["session.context".into(), "panel.notes".into()];
    let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let ticks = 0;
            let notes = 0;
            setInterval(() => { ticks += 1; }, 10);
            cn.notes.changed.Connect(() => { notes += 1; });
            module.exports = {
                status() { return `ticks:${ticks} notes:${notes}`; },
                render() { return ui.text(`ticks:${ticks}`); }
            };
        "#;
    s.panel_scripts.packages.push(pkg.clone());
    s.panel_scripts.start_for_test(
        &pkg,
        vec![("init.js".to_owned(), script.to_owned())],
        &s.wake,
    );
    s.panel_scripts.active = Some(pkg.id.clone());

    let mut tx = Tx::default();
    super::super::poll(&mut s, 0.0, &mut tx);
    super::super::poll(&mut s, 0.05, &mut tx);
    detach_active(&mut s, &mut tx);
    s.panel_scripts.notes_changed("neuralnomads.usd");
    super::super::poll(&mut s, 0.15, &mut tx);

    // Simulate user closing the floating OS window via title bar X without clicking Reattach.
    simulate_os_close_for_test(
        s.panel_scripts
            .detached
            .get_mut("neuralnomads.usd")
            .unwrap(),
    );
    super::super::poll(&mut s, 0.25, &mut tx);
    assert!(!s.panel_scripts.is_detached("neuralnomads.usd"));
    assert_eq!(
        s.panel_scripts.active, None,
        "OS close resumes docked copy without forcing the right panel onto the script tab"
    );
    let status = s
        .panel_scripts
        .panels
        .get("neuralnomads.usd")
        .unwrap()
        .panel
        .script()
        .query("status", [])
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        status.contains("notes:1") && !status.starts_with("ticks:1 "),
        "OS close must resume docked copy and replay missed signals, got {status}"
    );
}

#[test]
fn viewport_stream_recovers_after_detach_and_reattach() {
    use crate::files::test_http::{Http, wait};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream_port = listener.local_addr().unwrap().port();
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let active_conns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let conns_clone = connections.clone();
        let active_clone = active_conns.clone();
        let tcp_server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let count = conns_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                let active = active_clone.clone();
                active.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    let _ = lines.next_line().await;
                    let body = format!(r#"{{"status":"ok","conn":{count}}}"#);
                    let mut pkt = Vec::with_capacity(5 + body.len());
                    pkt.push(2u8); // TAG_STATE_JSON
                    pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
                    pkt.extend_from_slice(body.as_bytes());
                    let _ = writer.write_all(&pkt).await;
                    let _ = writer.flush().await;
                    // Hold connection until client closes it.
                    while let Ok(Some(_)) = lines.next_line().await {}
                    active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                });
            }
        });

        let mut s = crate::init();
        let mut backend = http.backend.clone();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        // Panel only queries viewport.state once at init and listens to pushed viewport.changed events.
        let pkg = sample_package("neuralnomads.usd");
        let script = r#"
                const ui = require('@rune/ui');
                const cn = require('@codenomad');
                let lastConn = 0;
                let changedCount = 0;
                cn.viewport.changed.Connect((e) => {
                    changedCount += 1;
                    if (e && e.state && e.state.conn) {
                        lastConn = e.state.conn;
                    }
                });
                cn.viewport.state({ integration: "usd" });
                module.exports = {
                    status() { return `conn:${lastConn} events:${changedCount}`; },
                    render() { return ui.text(`conn:${lastConn}`); }
                };
            "#;
        let mut tx = Tx::default();
        // Establish the active session before loading the panel, matching production poll().
        super::super::poll(&mut s, 0.0, &mut tx);
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(
            &pkg,
            vec![("init.js".to_owned(), script.to_owned())],
            &s.wake,
        );
        s.panel_scripts.active = Some(pkg.id.clone());

        let state_reply = serde_json::json!({
            "status": "ok",
            "direct_stream": { "port": stream_port, "token": "tok-1" }
        });
        super::super::poll(&mut s, 0.01, &mut tx);
        let req1 = http.accept().await;
        assert!(
            req1.header
                .starts_with("POST /api/panel-scripts/neuralnomads.usd/call ")
        );
        req1.reply(200, state_reply.clone()).await;

        // Wait until initial docked TCP direct stream connects and pushes conn:1.
        wait(async {
            loop {
                super::super::poll(&mut s, 0.05, &mut tx);
                let status = s
                    .panel_scripts
                    .panels
                    .get("neuralnomads.usd")
                    .unwrap()
                    .panel
                    .script()
                    .query("status", [])
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned();
                if status.starts_with("conn:1 ") {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;

        // Detaching closes the docked TCP direct stream.
        detach_active(&mut s, &mut tx);
        wait(async {
            while active_conns.load(std::sync::atomic::Ordering::SeqCst) != 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;

        // Reattaching via production poll() automatically refreshes viewport.state and reconnects TCP.
        request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
        super::super::poll(&mut s, 0.15, &mut tx);
        let req2 = http.accept().await;
        assert!(
            req2.header
                .starts_with("POST /api/panel-scripts/neuralnomads.usd/call ")
        );
        req2.reply(200, state_reply).await;

        wait(async {
            loop {
                super::super::poll(&mut s, 0.2, &mut tx);
                let status = s
                    .panel_scripts
                    .panels
                    .get("neuralnomads.usd")
                    .unwrap()
                    .panel
                    .script()
                    .query("status", [])
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned();
                if status.starts_with("conn:2 ") {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;
        assert!(
            s.panel_scripts
                .panels
                .get("neuralnomads.usd")
                .unwrap()
                .lent
                .shared
                .direct_streams
                .lock()
                .unwrap()
                .contains_key("usd"),
            "docked panel must hold a live direct viewport stream after redock"
        );

        tcp_server.abort();
    });
}

#[test]
fn in_flight_docked_requests_are_settled_as_cancelled_while_detached() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let mut backend = http.backend.clone();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        s.panel_scripts.attach(Some(&backend));

        let mut pkg = sample_package("neuralnomads.usd");
        pkg.permissions = vec![
            "session.context".into(),
            "composer.prefill".into(),
            "repository.workItems.read".into(),
            "repository.worktrees.write".into(),
        ];
        let script = r#"
                const ui = require('@rune/ui');
                const cn = require('@codenomad');
                let prefill = "pending";
                let workItem = "pending";
                let worktree = "pending";
                module.exports = {
                    startAll() {
                        cn.composer.prefill({ text: "should-not-insert" }).then((r) => { prefill = String(r); });
                        cn.workItems.open({ kind: "issue", number: 1, repository: "org/repo" }).then((r) => { workItem = String(r); });
                        cn.worktrees.open({ kind: "issue", number: 1, repository: "org/repo" }).then((r) => { worktree = String(r); });
                    },
                    status() { return `${prefill}|${workItem}|${worktree}`; },
                    render() { return ui.text("req"); }
                };
            "#;
        s.panel_scripts.packages.push(pkg.clone());
        s.panel_scripts.start_for_test(
            &pkg,
            vec![("init.js".to_owned(), script.to_owned())],
            &s.wake,
        );
        s.panel_scripts.active = Some(pkg.id.clone());

        let mut tx = Tx::default();
        super::super::poll(&mut s, 0.0, &mut tx);
        s.panel_scripts
            .panels
            .get("neuralnomads.usd")
            .unwrap()
            .panel
            .script()
            .call("startAll", [])
            .unwrap();

        // Capture both in-flight HTTP calls before detaching; prefill is already queued synchronously.
        let r1 = http.accept().await;
        let r2 = http.accept().await;

        // Detaching cancels the already-queued Prefill request immediately.
        detach_active(&mut s, &mut tx);

        // Now complete both in-flight docked RPCs while the panel is detached.
        for req in [r1, r2] {
            if req.body["method"] == "workItems.open" {
                req.reply(
                    200,
                    serde_json::json!({"status": "ok", "url": "https://github.com/org/repo/issues/1"}),
                )
                .await;
            } else {
                req.reply(
                    200,
                    serde_json::json!({
                        "status": "confirm",
                        "target": {"kind": "issue", "number": 1, "repository": "org/repo"},
                        "plan": {"branch": "issue-1", "checkout": "/repo-wt"}
                    }),
                )
                .await;
            }
        }

        // Wait for the late in-flight RPCs to enqueue and be cancelled by suspended poll_panels.
        wait(async {
            for i in 0..40 {
                super::super::poll(&mut s, 0.1 + f64::from(i) * 0.01, &mut tx);
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await;

        assert_eq!(s.draft.text, "", "cancelled prefill must not mutate draft");
        assert!(
            s.panel_scripts.worktree_confirmation.is_none(),
            "cancelled worktree request must not open docked confirmation dialog"
        );

        // Reattach so the docked script runs its microtasks and observes the settled statuses.
        request_reattach_for_test(s.panel_scripts.detached.get("neuralnomads.usd").unwrap());
        super::super::poll(&mut s, 1.0, &mut tx);
        let status = s
            .panel_scripts
            .panels
            .get("neuralnomads.usd")
            .unwrap()
            .panel
            .script()
            .query("status", [])
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            status, "cancelled|unavailable|changed",
            "suspended docked requests must resolve to documented status strings, not null"
        );
    });
}

#[test]
fn cache_park_closes_detached_windows_and_resumes_docked_on_return() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));

    let pkg = sample_package("neuralnomads.usd");
    let script = r#"
            const ui = require('@rune/ui');
            let ticks = 0;
            setInterval(() => { ticks += 1; }, 10);
            module.exports = {
                ticks() { return ticks; },
                render() { return ui.text(`ticks:${ticks}`); }
            };
        "#;
    s.panel_scripts.packages.push(pkg.clone());
    s.panel_scripts.start_for_test(
        &pkg,
        vec![("init.js".to_owned(), script.to_owned())],
        &s.wake,
    );
    s.panel_scripts.active = Some(pkg.id.clone());

    let mut tx = Tx::default();
    super::super::poll(&mut s, 0.0, &mut tx);
    super::super::poll(&mut s, 0.05, &mut tx);
    detach_active(&mut s, &mut tx);
    let bridge = s
        .panel_scripts
        .detached
        .get("neuralnomads.usd")
        .unwrap()
        .bridge
        .clone();
    assert!(!lock_bridge(&bridge).closed);

    // Temporary observation parks (`Cache::park`) must preserve active detached windows.
    let temp_parked = crate::workspace::Cache::park_for_test(&mut s);
    assert!(
        !lock_bridge(&bridge).closed,
        "Cache::park must preserve detached panel windows during background tab observation"
    );
    assert!(temp_parked.has_detached_panel_scripts_for_test());
    temp_parked.apply(&mut s);
    assert!(s.panel_scripts.is_detached("neuralnomads.usd"));

    // Actual tab switches (`Cache::take`) must close detached windows so they never orphan across tabs.
    let parked = crate::workspace::Cache::take(&mut s);
    assert!(
        lock_bridge(&bridge).closed,
        "Cache::take must close detached panel windows"
    );
    assert!(!parked.has_detached_panel_scripts_for_test());

    // Returning to the parked tab resumes the docked panel cleanly.
    parked.apply(&mut s);
    super::super::poll(&mut s, 0.25, &mut tx);
    let ticks = s
        .panel_scripts
        .panels
        .get("neuralnomads.usd")
        .unwrap()
        .panel
        .script()
        .query("ticks", [])
        .unwrap();
    assert_ne!(ticks, codenomad_panel_script::Data::Number(1.0));
}

#[test]
fn detached_floating_window_follows_user_dark_preference_and_system_dark_auto() {
    let mut s = crate::init();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    backend.workspace = "ws-1".into();
    backend.session = "ses-1".into();
    s.panel_scripts.attach(Some(&backend));
    crate::settings::fixture_appearance(&mut s, "light", "classic", "auto");
    crate::settings::fixture_state(
        &mut s,
        serde_json::json!({
            "appearancePreferences": {
                "mode": "dark",
                "light": { "scheme": { "id": "light" } },
                "dark": { "scheme": { "id": "classic" } }
            }
        }),
    );

    let pkg = sample_package("neuralnomads.usd");
    let script = r#"
            const ui = require('@rune/ui');
            const cn = require('@codenomad');
            let lastRenderDark = null;
            module.exports = {
                status() {
                    return `render:${lastRenderDark}|ctx:${cn.context().appearance}`;
                },
                render(view) {
                    lastRenderDark = view.dark;
                    return ui.text(`render:${view.dark}`);
                }
            };
        "#;
    let modules = vec![("init.js".to_owned(), script.to_owned())];
    s.panel_scripts.packages.push(pkg.clone());
    s.panel_scripts
        .start_for_test(&pkg, modules.clone(), &s.wake);
    s.panel_scripts.active = Some(pkg.id.clone());

    let mut tx = Tx::default();
    detach_active(&mut s, &mut tx);
    let bridge = s
        .panel_scripts
        .detached
        .get("neuralnomads.usd")
        .unwrap()
        .bridge
        .clone();
    assert!(
        lock_bridge(&bridge).dark,
        "detach_active must seed bridge dark state from resolved preferences"
    );

    // Polling the main window outside view() must preserve dark user preference on bridge.
    super::super::poll(&mut s, 0.0, &mut tx);
    assert!(
        lock_bridge(&bridge).dark,
        "main-window poll must not overwrite bridge.dark with false outside view()"
    );

    let mut floating = FloatingState::default();
    floating.title = pkg.name.clone();
    floating.pending = Some((backend, pkg, modules));
    floating.session_cell = Rc::new(RefCell::new(Some("ses-1".into())));
    floating.bridge = bridge.clone();
    floating.shared = Some(s.settings.shared.clone());
    setup_floating(&mut floating, Arc::new(|| {}));

    // Explicit dark user preference wins on a light OS (`Env::new(false, 1.0)`).
    let mut rt = rune::Runtime::new(
        floating,
        render_floating,
        (480.0, 360.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(lock_bridge(&bridge).dark);
    poll_floating(&mut rt.state, 0.0, &mut tx);
    let status = rt
        .state
        .panel
        .as_ref()
        .unwrap()
        .script()
        .query("status", [])
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(status, "render:true|ctx:dark");

    // Main-window poll still keeps dark=true after floating render.
    super::super::poll(&mut s, 0.05, &mut tx);
    assert!(lock_bridge(&bridge).dark);

    // Switching user preference to `system` (auto) follows light OS first, then dark OS.
    crate::settings::fixture_state(
        &mut s,
        serde_json::json!({
            "appearancePreferences": {
                "mode": "system",
                "light": { "scheme": { "id": "light" } },
                "dark": { "scheme": { "id": "classic" } }
            }
        }),
    );
    rt.invalidate();
    rt.frame(0.1);
    assert!(!lock_bridge(&bridge).dark);
    poll_floating(&mut rt.state, 0.1, &mut tx);
    let status = rt
        .state
        .panel
        .as_ref()
        .unwrap()
        .script()
        .query("status", [])
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(status, "render:false|ctx:light");

    rt.set_system_dark(true);
    rt.frame(0.2);
    assert!(lock_bridge(&bridge).dark);
    // Main-window poll outside view() must preserve OS dark mode noted during render_with.
    super::super::poll(&mut s, 0.2, &mut tx);
    assert!(lock_bridge(&bridge).dark);
    poll_floating(&mut rt.state, 0.2, &mut tx);
    let status = rt
        .state
        .panel
        .as_ref()
        .unwrap()
        .script()
        .query("status", [])
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(status, "render:true|ctx:dark");

    // Fallback without shared preferences still follows OS dark mode.
    let mut fallback = FloatingState::default();
    fallback.title = "Fallback".into();
    let fallback_bridge = fallback.bridge.clone();
    let mut fallback_rt = rune::Runtime::new(
        fallback,
        render_floating,
        (480.0, 360.0),
        rune::Env::new(true, 1.0),
    );
    fallback_rt.frame(0.0);
    assert!(lock_bridge(&fallback_bridge).dark);
}
