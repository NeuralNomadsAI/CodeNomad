use super::super::*;
use super::request;
use crate::files::test_http::{Http, wait};
use serde_json::json;
use std::sync::Arc;

#[test]
fn review_window_child_readback_settles_root_write() {
    child_readback_settles_family_write("ses_root");
}

#[test]
fn review_window_child_readback_settles_sibling_write() {
    child_readback_settles_family_write("ses_sibling");
}

fn child_readback_settles_family_write(origin: &str) {
    platform::block_on(async {
        let mut http = Http::new().await;
        http.backend.session = "ses_child".into();
        let probe = http.backend.clone();
        let task = tokio::spawn(async move { probe.attest_server().await });
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "serverId":"fixture", "apiContract":1,
                    "capabilities":["conversation-permissions"]
                }),
            )
            .await;
        task.await.unwrap().unwrap();

        let mut original = http.backend.clone();
        original.session = origin.into();
        let mut s = crate::init();
        let (commands, _submitted) = bounded(1);
        s.commands = Some(commands);
        s.phase = crate::Phase::Ready;
        s.draft = rune::TextEdit::new("Follow-up");
        s.status_permissions = Box::new(Permissions {
            backend: Some(original.clone()),
            confirmed: Some(Snapshot {
                mode: Mode::Autonomous,
                root: (origin != "ses_root").then(|| "ses_root".into()),
            }),
            checking: Some((Mode::Supervised, WriteIssue::Unconfirmed)),
            failed: true,
            ..Permissions::default()
        });
        assert!(!crate::composer::can_send(&s));

        s.status_permissions.attach(Some(&http.backend));
        s.status_permissions.bind(&http.backend);
        s.status_permissions.online(true);
        s.status_permissions.show(true);
        s.status_permissions.poll(&s.reads, &s.wake);
        request(&http, "GET")
            .await
            .reply(
                200,
                json!({
                    "mode":"supervised", "rootSessionID":"ses_root"
                }),
            )
            .await;
        wait(async {
            while s.status_permissions.read.is_some() {
                s.status_permissions.poll(&s.reads, &s.wake);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(
            s.status_permissions.confirmed.as_ref().unwrap().mode,
            Mode::Supervised
        );
        assert!(crate::composer::can_send(&s));

        s.status_permissions.show(false);
        s.status_permissions.attach(Some(&original));
        s.status_permissions.bind(&original);
        s.status_permissions.online(true);
        s.status_permissions.poll(&s.reads, &s.wake);
        assert!(
            crate::composer::can_send(&s),
            "{origin} restored a barrier settled by its family"
        );
        http.quiet().await;
    });
}

#[test]
fn debug_shell_status_s1_uncertain_permission_survives_hidden_session_roundtrip() {
    uncertain_permission_roundtrip(None);
}

#[test]
fn debug_shell_status_r2_root_readback_settles_child_write_once() {
    uncertain_permission_roundtrip(Some("ses_root"));
}

#[test]
fn convergence_hidden_sibling_waits_for_family_readback_but_independent_session_can_send() {
    uncertain_permission_roundtrip(Some("ses_sibling"));
}

#[test]
fn final_window_hidden_first_visit_waits_for_sibling_family_readback() {
    uncertain_permission_roundtrip(Some("ses_unseen"));
}

fn uncertain_permission_roundtrip(via: Option<&str>) {
    platform::block_on(async {
        let mut http = Http::new().await;
        http.backend.session = "ses_child".into();
        let probe = http.backend.clone();
        let task = tokio::spawn(async move { probe.attest_server().await });
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "serverId":"fixture", "apiContract":1,
                    "capabilities":["conversation-permissions"]
                }),
            )
            .await;
        task.await.unwrap().unwrap();

        let mut s = crate::init();
        let mut launcher = crate::launcher::Launcher::fixture();
        launcher.project = Some(crate::catalog::Project {
            id: http.backend.workspace.clone(),
            path: "/repo".into(),
            temporary: false,
        });
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };
        let (wake, events) = bounded::<()>(4);
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        let (commands, _submitted) = bounded(1);
        s.commands = Some(commands);
        s.phase = crate::Phase::Ready;
        s.draft = rune::TextEdit::new("Follow-up");
        let mut tx = rune::Tx::default();
        let _ = s.shell.measure(1400.0, 880.0, false, false, &mut tx);
        assert!(crate::shell::right_panel_visible(&s) && demand(&s));
        if via == Some("ses_sibling") {
            for id in ["ses_other", "ses_sibling"] {
                let mut known = http.backend.clone();
                known.session = id.into();
                s.status_permissions.bind(&known);
                s.status_permissions.online(true);
                poll(&mut s, &mut tx);
                let mut mode = json!({"mode":"autonomous"});
                if id == "ses_sibling" {
                    mode["rootSessionID"] = "ses_root".into();
                }
                http.accept().await.reply(200, mode).await;
                wait(events.recv()).await.unwrap();
                poll(&mut s, &mut tx);
                assert!(s.status_permissions.available());
            }
        }
        s.status_permissions.bind(&http.backend);
        s.status_permissions.online(true);
        poll(&mut s, &mut tx);
        request(&http, "GET")
            .await
            .reply(
                200,
                json!({
                    "mode":"autonomous", "rootSessionID":"ses_root"
                }),
            )
            .await;
        wait(events.recv()).await.unwrap();
        poll(&mut s, &mut tx);
        assert!(crate::composer::can_send(&s));
        Permissions::change(&mut s, Mode::Supervised);
        assert!(s.status_permissions.writing());
        crate::shell::toggle_panel(&mut s, 1, &mut tx);
        assert!(!demand(&s));
        poll(&mut s, &mut tx);
        drop(request(&http, "PUT").await);
        wait(events.recv()).await.unwrap();
        poll(&mut s, &mut tx);
        request(&http, "GET").await.reply(503, json!({})).await;
        wait(events.recv()).await.unwrap();
        poll(&mut s, &mut tx);
        assert!(!crate::composer::can_send(&s));
        assert!(crate::launcher::can_change_session(&s));

        if let Some(id) = via {
            let mut member = http.backend.clone();
            let mut mode = json!({"mode":"supervised"});
            if id == "ses_sibling" {
                member.session = "ses_other".into();
                s.status_permissions.attach(Some(&member));
                s.status_permissions.bind(&member);
                s.status_permissions.online(true);
                poll(&mut s, &mut tx);
                assert!(crate::composer::can_send(&s), "unrelated family blocked");
                http.quiet().await;
            }
            if id != "ses_root" {
                mode["rootSessionID"] = "ses_root".into();
            }
            member.session = id.into();
            s.status_permissions.attach(Some(&member));
            s.status_permissions.bind(&member);
            s.status_permissions.online(true);
            poll(&mut s, &mut tx);
            assert!(!s.status_permissions.visible);
            assert!(
                !crate::composer::can_send(&s),
                "{id} accepted a prompt before family readback"
            );
            if id == "ses_unseen" {
                let probe = http.accept().await;
                assert!(
                    probe.header.starts_with(
                        "GET /api/workspaces/owned/sessions/ses_unseen/permission-mode "
                    )
                );
                probe.reply(503, json!({})).await;
                wait(events.recv()).await.unwrap();
                poll(&mut s, &mut tx);
                assert!(
                    !crate::composer::can_send(&s),
                    "failed read released an unknown family"
                );
                s.status_permissions.invalidate(None);
                poll(&mut s, &mut tx);
            }
            let get = http.accept().await;
            assert!(get.header.starts_with(&format!(
                "GET /api/workspaces/owned/sessions/{id}/permission-mode "
            )));
            get.reply(200, mode).await;
            wait(events.recv()).await.unwrap();
            poll(&mut s, &mut tx);
            assert!(crate::composer::can_send(&s));

            s.status_permissions.attach(Some(&http.backend));
            s.status_permissions.bind(&http.backend);
            s.status_permissions.online(true);
            poll(&mut s, &mut tx);
            assert!(
                crate::composer::can_send(&s),
                "child restored a settled barrier"
            );
            http.quiet().await;
            return;
        }

        let mut other = http.backend.clone();
        other.session = "ses_other".into();
        s.status_permissions.attach(Some(&other));
        s.status_permissions.bind(&other);
        s.status_permissions.online(true);
        poll(&mut s, &mut tx);
        let probe = http.accept().await;
        assert!(
            probe
                .header
                .starts_with("GET /api/workspaces/owned/sessions/ses_other/permission-mode HTTP/")
        );
        assert!(!crate::composer::can_send(&s));
        probe.reply(200, json!({"mode":"autonomous"})).await;
        wait(events.recv()).await.unwrap();
        poll(&mut s, &mut tx);
        assert!(
            crate::composer::can_send(&s),
            "independent session still blocked"
        );

        s.status_permissions.attach(Some(&http.backend));
        s.status_permissions.bind(&http.backend);
        s.status_permissions.online(true);
        poll(&mut s, &mut tx);
        assert!(!demand(&s));
        assert!(
            !crate::composer::can_send(&s),
            "A accepts prompts before readback (GET in flight: {})",
            s.status_permissions.read.is_some()
        );
        let last = s
            .status_permissions
            .confirmed
            .as_ref()
            .expect("A lost its last confirmed mode during readback");
        assert_eq!(last.mode, Mode::Autonomous);
        assert_eq!(last.root.as_deref(), Some("ses_root"));
        assert!(s.status_permissions.unconfirmed());
        assert!(!s.status_permissions.available());
        request(&http, "GET")
            .await
            .reply(
                200,
                json!({
                    "mode":"supervised", "rootSessionID":"ses_root"
                }),
            )
            .await;
        wait(events.recv()).await.unwrap();
        poll(&mut s, &mut tx);
        assert!(crate::composer::can_send(&s));
        assert_eq!(
            s.status_permissions.confirmed.as_ref().unwrap().mode,
            Mode::Supervised
        );
    });
}

#[test]
fn a_child_uses_the_confirmed_family_mode_and_reconciles_a_lost_write_without_replaying() {
    platform::block_on(async {
        let mut http = Http::new().await;
        http.backend.session = "ses_child".into();
        let (wake, events) = bounded::<()>(1);
        let mut s = crate::init();
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        let backend = http.backend.clone();
        let attestation = tokio::spawn(async move { backend.attest_server().await });
        let meta = http.accept().await;
        assert!(meta.header.starts_with("GET /api/meta HTTP/"));
        meta.reply(200, json!({"serverId":"private", "apiContract":1, "capabilities":["conversation-permissions"]})).await;
        attestation.await.unwrap().unwrap();
        s.status_permissions.bind(&http.backend);
        let (relay, incoming) = bounded(4);
        s.incoming = Some(incoming);
        relay
            .try_send(crate::transport::Event::Reconnecting)
            .unwrap();
        relay
            .try_send(crate::transport::Event::Sync(crate::history::Page {
                rows: vec![],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            }))
            .unwrap();
        assert!(crate::poll_chat(&mut s, 4));
        assert!(
            s.status_permissions.online,
            "direct startup can resume permission reads"
        );
        assert!(!s.status_permissions.poll(&s.reads, &s.wake));
        s.status_permissions.show(true);
        assert!(s.status_permissions.poll(&s.reads, &s.wake));
        let obsolete = request(&http, "GET").await;
        for _ in 0..3 {
            s.status_permissions.invalidate(Some("ses_root"));
        }
        obsolete
            .reply(200, json!({"mode":"supervised","rootSessionID":"ses_root"}))
            .await;
        wait(events.recv()).await.unwrap();
        s.status_permissions.poll(&s.reads, &s.wake);
        assert!(s.status_permissions.confirmed.is_none());
        request(&http, "GET")
            .await
            .reply(200, json!({"mode":"autonomous","rootSessionID":"ses_root"}))
            .await;
        wait(events.recv()).await.unwrap();
        s.status_permissions.poll(&s.reads, &s.wake);
        assert!(s.status_permissions.available());
        s.status_permissions.invalidate(Some("ses_unrelated"));
        assert!(!s.status_permissions.dirty);

        // The application rejects a gesture after the panel is hidden. This fixture
        // drives just the admitted operation and reducer below that gate.
        let (commands, _submitted) = bounded(1);
        s.commands = Some(commands);
        s.draft = rune::edit::TextEdit::new("Wait until permissions settle");
        assert!(crate::composer::can_send(&s));
        assert!(crate::launcher::can_change_session(&s));
        s.status_permissions.write(Mode::Supervised, &s.wake);
        let put = request(&http, "PUT").await;
        assert_eq!(put.body, json!({"mode":"supervised"}));
        assert!(!crate::composer::can_send(&s));
        assert!(crate::launcher::can_change_session(&s));
        assert!(!s.status_permissions.available());
        assert_eq!(
            s.status_permissions.confirmed.as_ref().unwrap().mode,
            Mode::Autonomous
        );
        drop(put);
        wait(events.recv()).await.unwrap();
        s.status_permissions.poll(&s.reads, &s.wake);
        assert!(!crate::composer::can_send(&s));
        assert!(
            s.status_permissions.issue.is_none(),
            "a lost reply is unresolved until the read"
        );
        request(&http, "GET").await.reply(503, json!({})).await;
        wait(events.recv()).await.unwrap();
        s.status_permissions.poll(&s.reads, &s.wake);
        assert!(s.status_permissions.failed);
        assert!(!s.status_permissions.available());
        s.status_permissions.show(false);
        assert!(!crate::composer::can_send(&s));
        assert!(s.status_permissions.confirmation(&s.input_scope).is_some());
        s.status_permissions.invalidate(Some("ses_root"));
        s.status_permissions.poll(&s.reads, &s.wake);
        request(&http, "GET")
            .await
            .reply(200, json!({"mode":"supervised","rootSessionID":"ses_root"}))
            .await;
        wait(events.recv()).await.unwrap();
        s.status_permissions.poll(&s.reads, &s.wake);
        assert_eq!(
            s.status_permissions.confirmed.as_ref().unwrap().mode,
            Mode::Supervised
        );
        assert!(s.status_permissions.issue.is_none());
        assert!(crate::composer::can_send(&s));
        assert!(s.status_permissions.confirmation(&s.input_scope).is_none());
        s.status_permissions.show(true);
        s.status_permissions.dirty = false;
        assert!(s.status_permissions.available());
        // Removing this fork's block can legitimately leave inherited rules in place.
        s.status_permissions.write(Mode::Autonomous, &s.wake);
        request(&http, "PUT")
            .await
            .reply(200, json!({"mode":"supervised","rootSessionID":"ses_root"}))
            .await;
        wait(events.recv()).await.unwrap();
        s.status_permissions.poll(&s.reads, &s.wake);
        request(&http, "GET").await.reply(503, json!({})).await;
        wait(events.recv()).await.unwrap();
        s.status_permissions.poll(&s.reads, &s.wake);
        assert_eq!(
            s.status_permissions.confirmed.as_ref().unwrap().mode,
            Mode::Supervised
        );
        assert!(s.status_permissions.failed);
        assert!(
            s.status_permissions.issue.is_none(),
            "the reported remaining mode is authoritative"
        );
        s.status_permissions.show(false);
        assert!(!s.status_permissions.poll(&s.reads, &s.wake));
        http.quiet().await;
    });
}
