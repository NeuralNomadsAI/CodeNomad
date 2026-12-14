use super::*;
use crate::files::test_http::{Http, Request, wait};
use serde_json::json;
use std::sync::Arc;

#[test]
fn permission_announcements_track_each_error_independently() {
    let mut owner = Permissions {
        visible: true,
        issue: Some(WriteIssue::Unverified),
        ..Default::default()
    };
    assert!(owner.new_errors().eq(["permissions.blockUnverified"]));
    owner.failed = true;
    assert!(owner.new_errors().eq(["permissions.unconfirmed"]));
    assert_eq!(owner.new_errors().next(), None);
    owner.issue = Some(WriteIssue::Unconfirmed);
    assert!(owner.new_errors().eq(["permissions.changeFailed"]));
}

#[test]
fn status_exposes_the_folded_mode_and_keyboard_controls_in_both_themes() {
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            col().full_width().full_height().child(view(s).unwrap())
        })
    }
    fn node<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| node(child, key))
    }
    for dark in [false, true] {
        let mut s = crate::init();
        s.status_permissions = Box::new(Permissions {
            backend: Some(platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap()),
            visible: true,
            online: true,
            expanded: false,
            confirmed: Some(Snapshot {
                mode: Mode::Supervised,
                root: None,
            }),
            ..Permissions::default()
        });
        crate::strings::with_locale("en", || {
            let mut runtime = Runtime::new(s, render, (320.0, 300.0), Env::new(dark, 1.0));
            runtime.frame(0.0);
            let tree = runtime.accessibility_json();
            let trigger = node(&tree, "trigger").unwrap();
            assert!(trigger.to_string().contains("Permissions · Supervised"));
            assert!(node(&tree, "segment1").is_none());
            runtime.update(|_, tx| tx.focus("trigger", true));
            runtime.frame(0.02);
            let focused = runtime.accessibility_json();
            assert!(
                node(&focused, "trigger").unwrap()["states"]
                    .to_string()
                    .contains("focused"),
                "{focused}"
            );
            let enter = KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            };
            runtime.key(enter.clone());
            runtime.key_up(enter);
            runtime.frame(0.04);
            let tree = runtime.accessibility_json();
            assert!(runtime.state.status_permissions.expanded, "{tree}");
            let supervised = node(&tree, "segment1").unwrap_or_else(|| panic!("{tree}"));
            assert_eq!(supervised["role"], "radio-button");
            assert!(
                supervised["states"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|state| state == "selected" || state == "checked"),
                "{supervised}"
            );
            assert!(
                node(&tree, "permission-mode-info")
                    .unwrap()
                    .to_string()
                    .contains("About permission modes")
            );
            runtime.update(|_, tx| tx.focus("segment0", true));
            runtime.frame(0.06);
            let (_result, reply) = bounded(1);
            runtime.update(|s, _| s.status_permissions.write = Some((Mode::Autonomous, reply)));
            runtime.frame(0.08);
            let pending = runtime.accessibility_json();
            assert!(
                node(&pending, "segment0").unwrap()["states"]
                    .to_string()
                    .contains("focused"),
                "{pending}"
            );

            // ST8: Zap/Shield icons mount on the two equal-width square segments, and the active
            // segment paints the shared blue icon-toggle tint distinct from the inactive surface.
            let mut s_visual = crate::init();
            s_visual.status_permissions = Box::new(Permissions {
                backend: Some(
                    platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap(),
                ),
                visible: true,
                online: true,
                expanded: true,
                confirmed: Some(Snapshot {
                    mode: Mode::Supervised,
                    root: None,
                }),
                ..Permissions::default()
            });
            let mut visual_rt = Runtime::new(s_visual, render, (320.0, 300.0), Env::new(dark, 1.0));
            visual_rt.frame(0.0);
            let elements = visual_rt.elements();
            let seg0 = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("segment0"))
                .expect("segment0 mounted");
            let seg1 = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("segment1"))
                .expect("segment1 mounted");
            assert_eq!(seg0.radius, 0.0, "permission segments stay square");
            assert_eq!(seg1.radius, 0.0, "permission segments stay square");
            assert!(
                (seg0.rect[2] - seg1.rect[2]).abs() <= 2.0,
                "permission segments split width equally: {:?} vs {:?}",
                seg0.rect,
                seg1.rect
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("permission-mode-icon-0")),
                "Autonomous segment must mount Zap icon"
            );
            assert!(
                elements
                    .iter()
                    .any(|el| el.key.as_deref() == Some("permission-mode-icon-1")),
                "Supervised segment must mount Shield icon"
            );
            assert_ne!(
                seg0.fill, seg1.fill,
                "active permission segment must differ visually from inactive segment (dark={dark})"
            );
            assert!(
                seg1.fill.b > seg1.fill.r && seg1.fill.b > seg1.fill.g,
                "active permission segment must carry blue accent tint (dark={dark}): {:?}",
                seg1.fill
            );
        });
    }
}

async fn request(http: &Http, method: &str) -> Request {
    let request = http.accept().await;
    assert!(request.header.starts_with(&format!(
        "{method} /api/workspaces/owned/sessions/ses_child/permission-mode HTTP/"
    )));
    request
}

#[test]
fn arrows_only_move_permission_focus_and_enter_or_space_writes() {
    use rune::{Env, Key, KeyEvent, Mods, Runtime};
    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::strings::with_locale("en", || view(s).unwrap())
        })
    }
    platform::block_on(async {
        for activation in [Key::Enter, Key::Text(" ".into())] {
            let mut http = Http::new().await;
            http.backend.session = "ses_child".into();
            let mut s = crate::init();
            s.show_chat();
            s.status_permissions = Box::new(Permissions {
                backend: Some(http.backend.clone()),
                visible: true,
                online: true,
                expanded: true,
                confirmed: Some(Snapshot {
                    mode: Mode::Supervised,
                    root: None,
                }),
                ..Permissions::default()
            });
            let mut rt = Runtime::new(s, render, (440.0, 300.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.update(|s, tx| crate::shell::toggle_panel(s, 1, tx));
            rt.frame(0.01);
            assert!(rt.state.shell.visible(1));
            rt.update(|_, tx| tx.focus("segment1", true));
            rt.frame(0.02);
            let press = |rt: &mut Runtime<State>, at, key| {
                let event = KeyEvent {
                    key,
                    mods: Mods::default(),
                };
                rt.key(event.clone());
                rt.key_up(event);
                rt.frame(at);
            };
            press(&mut rt, 0.03, Key::Left);
            assert!(
                rt.elements()
                    .iter()
                    .any(|element| element.focused && element.key.as_deref() == Some("segment0"))
            );
            press(&mut rt, 0.04, Key::Right);
            press(&mut rt, 0.05, Key::Left);
            assert!(!rt.state.status_permissions.writing());
            http.quiet().await;
            press(&mut rt, 0.06, activation);
            let put = request(&http, "PUT").await;
            assert_eq!(put.body, json!({"mode":"autonomous"}));
            put.reply(200, json!({"mode":"autonomous"})).await;
            http.quiet().await;
        }
    });
}

#[test]
fn reconnection_remains_unconfirmed_until_the_delayed_get_succeeds() {
    platform::block_on(async {
        let mut http = Http::new().await;
        http.backend.session = "ses_child".into();
        let (wake, events) = bounded::<()>(1);
        let mut s = crate::init();
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        s.status_permissions = Box::new(Permissions {
            backend: Some(http.backend.clone()),
            visible: true,
            online: true,
            expanded: true,
            confirmed: Some(Snapshot {
                mode: Mode::Supervised,
                root: None,
            }),
            ..Permissions::default()
        });
        let poll = |s: &mut State| s.status_permissions.poll(&s.reads, &s.wake);
        s.status_permissions.online(false);
        assert!(s.status_permissions.unconfirmed());
        s.status_permissions.online(true);
        poll(&mut s);
        let delayed = request(&http, "GET").await;
        assert!(s.status_permissions.unconfirmed());
        assert!(!s.status_permissions.available());
        assert!(!poll(&mut s));
        delayed.reply(200, json!({"mode":"supervised"})).await;
        wait(events.recv()).await.unwrap();
        poll(&mut s);
        assert!(!s.status_permissions.unconfirmed());
        assert!(s.status_permissions.available());
    });
}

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
        assert!(confirmation(&s).is_some());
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
        assert!(confirmation(&s).is_none());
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

#[test]
fn permission_view_uses_info_tip_status_badge_and_semantic_error_tone_in_both_themes() {
    use rune::{Env, Runtime};

    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            col()
                .full_width()
                .full_height()
                .child(view(s).unwrap())
                .children(confirmation(s))
                .child(rune_theme_codenomad::feedback::inline_error("ref-error").key("ref-error"))
                .child(rune_theme_codenomad::chip::status_badge("ref-badge").key("ref-badge"))
        })
    }

    for dark in [false, true] {
        let mut s = crate::init();
        s.status_permissions = Box::new(Permissions {
            backend: Some(platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap()),
            visible: true,
            online: true,
            expanded: true,
            failed: true,
            issue: Some(WriteIssue::Unconfirmed),
            confirmed: Some(Snapshot {
                mode: Mode::Supervised,
                root: None,
            }),
            ..Permissions::default()
        });
        let (_close, reply) = bounded(1);
        s.status_permissions.write = Some((Mode::Autonomous, reply));

        crate::strings::with_locale("en", || {
            let mut rt = Runtime::new(s, render, (320.0, 420.0), Env::new(dark, 1.0));
            rt.frame(0.0);
            let nodes = rt.elements();
            let find = |key: &str| {
                nodes
                    .iter()
                    .find(|node| node.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing key `{key}` in dark={dark}"))
            };

            let info = find("permission-mode-info");
            assert_eq!(info.label.as_deref(), Some("About permission modes"));
            assert_eq!(info.help, None, "the info tip shows on click only");
            assert!(
                info.description
                    .as_deref()
                    .is_some_and(|help| help.contains("Autonomous") && help.contains("Supervised")),
                "info tip must carry mode descriptions: {:?}",
                info.description
            );
            assert_eq!(info.radius, 0.0, "info button must stay square");
            let badge = find("permission-mode-status");
            let ref_badge = find("ref-badge");
            assert_eq!(badge.role, "status");
            assert_eq!(badge.fill, ref_badge.fill);
            assert!(badge.radius > 0.0, "status badge must use chip radius");
            assert_eq!(badge.radius, ref_badge.radius);

            let error = find("permission-mode-error");
            let ref_error = find("ref-error");
            assert_eq!(error.role, "alert");
            assert_eq!(error.text_color, ref_error.text_color);

            let retry_btn = find("permission-mode-retry");
            assert_eq!(retry_btn.radius, 0.0, "retry button must stay square");

            let confirm_badge = find("permission-confirmation-status");
            assert_eq!(confirm_badge.role, "status");
            assert_eq!(confirm_badge.radius, ref_badge.radius);
        });
    }
}

#[test]
fn clicking_permission_segment_switches_between_autonomous_and_supervised() {
    use rune::{Env, Runtime};

    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::strings::with_locale("en", || col().full_width().children(view(s)))
        })
    }

    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_child".into();
        let mut s = crate::init();
        s.show_chat();
        s.status_permissions = Box::new(Permissions {
            backend: Some(backend),
            visible: true,
            online: true,
            expanded: true,
            confirmed: Some(Snapshot {
                mode: Mode::Autonomous,
                root: None,
            }),
            ..Permissions::default()
        });

        let mut rt = Runtime::new(s, render, (320.0, 220.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| crate::shell::toggle_panel(s, 1, tx));
        rt.frame(0.01);
        assert!(rt.state.shell.visible(1));
        let supervised = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("segment1"))
            .expect("Supervised segment");
        let [x, y, w, h] = supervised.target;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(0.02);
        assert_eq!(
            rt.state
                .status_permissions
                .write
                .as_ref()
                .map(|(mode, _)| *mode),
            Some(Mode::Supervised)
        );
        let put = request(&http, "PUT").await;
        assert_eq!(put.body, json!({"mode":"supervised"}));
        put.reply(200, json!({"mode":"supervised"})).await;

        rt.update(|s, _| {
            s.status_permissions.write = None;
            s.status_permissions.confirmed = Some(Snapshot {
                mode: Mode::Supervised,
                root: None,
            });
        });
        rt.frame(0.03);
        let autonomous = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("segment0"))
            .expect("Autonomous segment");
        let [x, y, w, h] = autonomous.target;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(0.04);
        assert_eq!(
            rt.state
                .status_permissions
                .write
                .as_ref()
                .map(|(mode, _)| *mode),
            Some(Mode::Autonomous)
        );
        let put = request(&http, "PUT").await;
        assert_eq!(put.body, json!({"mode":"autonomous"}));
        put.reply(200, json!({"mode":"autonomous"})).await;
    });
}

#[test]
fn demand_honors_effective_status_fallback_and_hides_customized_section() {
    use crate::shell::right_panel_customize::{
        self, CORE_STATUS_SECTION_IDS, RightPanelCustomization, SECTION_PERMISSIONS,
    };
    use rune::{Env, Runtime};

    struct ResetCustomize;
    impl Drop for ResetCustomize {
        fn drop(&mut self) {
            right_panel_customize::reset();
        }
    }

    platform::block_on(async {
        let _reset = ResetCustomize;
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_child".into();
        let attest_backend = backend.clone();
        let attestation = tokio::spawn(async move { attest_backend.attest_server().await });
        let meta = http.accept().await;
        assert!(meta.header.starts_with("GET /api/meta HTTP/"));
        meta.reply(
            200,
            json!({"serverId":"private", "apiContract":1, "capabilities":["conversation-permissions"]}),
        )
        .await;
        attestation.await.unwrap().unwrap();

        let (wake, events) = bounded::<()>(4);
        let mut s = crate::init();
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        s.show_chat();
        s.workspace = Some(crate::workspace::Ui::new());
        let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            crate::workspace::set_right_panel_tab(s, crate::workspace::RightPanelTab::Files);
            s.status_permissions.bind(&backend);
            s.status_permissions.online(true);
        });

        // With Files visible and selected, Status -> Permissions is not demanded.
        assert!(!demand(&rt.state));
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(!rt.state.status_permissions.visible);
        http.quiet().await;

        // Hiding the Files tab makes effective_active_tab fall back to Status: demand must become
        // true so initial GET, Reload, and mode switches work.
        let mut cfg = RightPanelCustomization::default();
        assert!(cfg.set_tab_hidden("files", true));
        right_panel_customize::set_for_test(cfg.clone());
        assert!(demand(&rt.state));
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        assert!(rt.state.status_permissions.visible);
        let get = request(&http, "GET").await;
        get.reply(200, json!({"mode":"autonomous"})).await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.available());

        Permissions::change(&mut rt.state, Mode::Supervised);
        let put = request(&http, "PUT").await;
        assert_eq!(put.body, json!({"mode":"supervised"}));
        put.reply(200, json!({"mode":"supervised"})).await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.write.is_none());
        let follow_up = request(&http, "GET").await;
        follow_up.reply(200, json!({"mode":"supervised"})).await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.available());

        // Hiding the Permissions section itself suppresses polling even while Status is active.
        assert!(cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, SECTION_PERMISSIONS, true));
        right_panel_customize::set_for_test(cfg);
        assert!(!demand(&rt.state));
        rt.update(|s, tx| {
            s.status_permissions.invalidate(None);
            let _ = poll(s, tx);
        });
        assert!(!rt.state.status_permissions.visible);
        http.quiet().await;
    });
}

#[test]
fn real_teardown_callers_preserve_or_clear_settling_as_contracted() {
    use codenomad_client::transport::{Event, WorkspaceEvent};
    use rune::{Env, Runtime};

    let make_state = |workspace_id: &str| {
        let mut backend = platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap();
        backend.workspace = workspace_id.into();
        backend.session = "ses_dead".into();
        let project = crate::catalog::Project {
            id: workspace_id.into(),
            path: format!("/Users/alice/work/{workspace_id}"),
            temporary: false,
        };
        let mut s = crate::init();
        s.screen = crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-perm".into());
            l.projects = vec![project.clone()];
            l.project = Some(project.clone());
        }
        crate::workspace::opened(&mut s, &project);
        crate::workspace::bound(&mut s, &backend);
        s.show_chat();
        s.status_permissions = Box::new(Permissions {
            backend: Some(backend.clone()),
            online: true,
            visible: true,
            expanded: false,
            failed: true,
            checking: Some((Mode::Supervised, WriteIssue::Unconfirmed)),
            ..Permissions::default()
        });
        (s, backend, project)
    };

    // 1. `close_session` -> `clear_conversation_only` keeps `attach(None)` so settling state stays
    //    intact for reconnect/reopen reconciliation.
    let (s, _, _) = make_state("ws-close");
    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(crate::launcher::close_session(s, tx));
    });
    assert!(rt.state.status_permissions.settling());
    assert!(!rt.state.status_permissions.online);

    // 2. `handle_workspace_missing` (via `Event::WorkspaceMissing`) keeps `online(false)` so
    //    browser restore can still reconcile unless restore fails terminally.
    let (mut s, _, _) = make_state("ws-missing");
    let (relay, incoming) = bounded(4);
    s.incoming = Some(incoming);
    relay.try_send(Event::WorkspaceMissing).unwrap();
    assert!(crate::poll_chat(&mut s, 4));
    assert!(s.status_permissions.settling());
    assert!(!s.status_permissions.online);

    // 3. `WorkspaceEvent::Stopped` (via `chat::events::workspace`) clears settling while preserving
    //    the user's `expanded` preference.
    let (mut s, _, _) = make_state("ws-stopped");
    let (relay, incoming) = bounded(4);
    s.incoming = Some(incoming);
    relay
        .try_send(Event::Workspace(WorkspaceEvent::Stopped {
            workspace_id: "ws-stopped".into(),
            deleted: false,
            temporary_retained: false,
        }))
        .unwrap();
    assert!(crate::poll_chat(&mut s, 4));
    assert!(!s.status_permissions.settling());
    assert!(!s.status_permissions.has_backend());
    assert!(!s.status_permissions.expanded);

    // 4. `disconnected::show` ignores unrelated workspaces, clears settling for the stopped
    //    workspace, and lets `disconnected::close_instance` close the dead tab immediately.
    let (s, _, project) = make_state("ws-dead");
    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        crate::workspace::new_tab(s, tx);
        let tab_key = crate::workspace::open_tab_for_folder(s, &project.path).unwrap();
        crate::workspace::select(s, &tab_key, tx);
    });
    // Put active tab back into settling state after switching.
    rt.state.status_permissions.online = true;
    rt.state.status_permissions.failed = true;
    rt.state.status_permissions.checking = Some((Mode::Supervised, WriteIssue::Unconfirmed));
    rt.state.status_permissions.expanded = false;
    assert!(rt.state.status_permissions.settling());
    rt.update(|s, tx| {
        crate::launcher::disconnected::show(s, "ws-other".into(), None, None, None, tx);
    });
    assert!(
        rt.state.status_permissions.settling(),
        "unrelated disconnected workspace must not clear active settling state"
    );
    rt.update(|s, tx| {
        let tab_key = crate::workspace::open_tab_for_folder(s, &project.path);
        crate::launcher::disconnected::show(
            s,
            "ws-dead".into(),
            tab_key,
            Some(project.path.clone()),
            None,
            tx,
        );
    });
    assert!(!rt.state.status_permissions.settling());
    assert!(!rt.state.status_permissions.has_backend());
    assert!(!rt.state.status_permissions.expanded);
    rt.update(|s, tx| {
        crate::launcher::disconnected::close_instance(s, tx);
    });
    assert!(
        crate::workspace::open_tab_for_folder(&rt.state, &project.path).is_none(),
        "dead workspace tab must close instead of stalling on status_permissions.settling()"
    );
}

#[test]
fn reload_button_stays_disabled_while_write_is_in_flight() {
    use rune::{Env, Runtime};

    fn render(s: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            crate::strings::with_locale("en", || col().full_width().children(confirmation(s)))
        })
    }

    let mut s = crate::init();
    let (_tx, reply) = bounded(1);
    s.status_permissions = Box::new(Permissions {
        backend: Some(platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap()),
        online: true,
        revalidating: true,
        dirty: false,
        write: Some((Mode::Supervised, reply)),
        ..Permissions::default()
    });
    let mut rt = Runtime::new(s, render, (320.0, 120.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let reload = rt
        .elements()
        .into_iter()
        .find(|el| el.text.as_deref() == Some("Reload permissions"))
        .expect("Reload permissions button");
    assert!(
        !reload.focusable,
        "Reload permissions must be disabled while a PUT write is still in flight"
    );
    let tree = rt.accessibility_json();
    assert!(
        tree.to_string().contains("\"disabled\""),
        "Reload permissions accessibility node must report disabled: {tree}"
    );
    let [x, y, w, h] = reload.target;
    rt.pointer_down(x + w * 0.5, y + h * 0.5);
    rt.pointer_up(x + w * 0.5, y + h * 0.5);
    rt.frame(0.02);
    assert!(
        !rt.state.status_permissions.dirty,
        "clicking disabled Reload permissions must not mark dirty while write is in flight"
    );
}
