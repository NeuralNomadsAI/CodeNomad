#[cfg(not(target_arch = "wasm32"))]
use super::click;
use super::{english, find_node, ready_project_state, settle};
use crate::{Phase, backend::Backend, catalog::Session, workspace};
#[cfg(not(target_arch = "wasm32"))]
use crate::{State, strings};
#[cfg(not(target_arch = "wasm32"))]
use rune::{Cx, El};
use rune::{Env, Runtime};
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn interrupted_badge_recovers_from_session_list_and_honors_saved_clear() {
    use crate::files::test_http::{Http, wait};
    use serde_json::json;

    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }

    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let load_page = |s: &mut State, idle| {
        let (backend, page) = crate::platform::block_on(async {
            let http = Http::new().await;
            let backend = http.backend.clone();
            let target = project.clone();
            let read = tokio::spawn(async move { backend.sessions(&target, None).await });
            let request = http.accept().await;
            assert!(request.header.starts_with(&format!(
                "GET /workspaces/{}/instance/api/session?",
                project.id
            )));
            let row = |id, title, outcome, idle| {
                json!({
                    "id": id, "title": title, "outcome": outcome,
                    "location": {"directory": project.path},
                    "time": {"created": 1, "idle": idle, "updated": 1500}
                })
            };
            request
                .reply(
                    200,
                    json!({"data": [
                        row("ses_ok", "Session normale", "succeeded", 300),
                        row("ses_aborted", "Intégration API", "interrupted", idle),
                        row("ses_unseen", "Tidy global", "interrupted", 600),
                    ]}),
                )
                .await;
            let page = wait(read).await.expect("session list task");
            (http.backend, page.expect("native session list"))
        });
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = page.rows;
    };
    load_page(&mut s, 900);

    let mut rt = Runtime::new(s, french, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    assert!(
        rt.find("session-status-ses_ok").is_none(),
        "normal session must not show a status badge"
    );
    let badge = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-status-ses_aborted"))
        .expect("interrupted session must render status badge");
    assert!(
        badge
            .label
            .as_deref()
            .is_some_and(|l| l.contains("INTERROMPU") || l.contains("Interrompu")),
        "badge must carry French INTERROMPU label: {:?}",
        badge.label
    );
    // Clearing the badge suppresses the same idle boundary and persists it into the
    // workspace snapshot so it stays hidden after a restart/rehydration, while a newer
    // interruption re-shows it.
    click(&mut rt, "session-status-ses_aborted");
    settle(&mut rt);
    assert!(
        rt.find("session-status-ses_aborted").is_none(),
        "clicking clearable INTERROMPU badge must dismiss it for the current idle boundary"
    );
    let snapshot = rt.state.workspace.as_mut().unwrap().snapshot();
    let encoded = crate::workspace::encode(&snapshot).expect("encode snapshot");
    let decoded = crate::workspace::decode(&encoded).expect("decode snapshot");
    drop(rt);
    let mut s = ready_project_state();
    let mut restored = crate::workspace::Ui::new();
    restored.fixture_hydrate(decoded);
    s.workspace = Some(restored);
    load_page(&mut s, 900);
    let mut rt = Runtime::new(s, french, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    assert!(
        rt.find("session-status-ses_aborted").is_none(),
        "a cleared interruption stays hidden on a fresh connection with the same idle boundary"
    );
    assert!(
        rt.find("session-status-ses_unseen").is_some(),
        "an interruption without a saved clear is recovered from the native list alone"
    );
    rt.update(|s, _| load_page(s, 1200));
    settle(&mut rt);
    assert!(
        rt.find("session-status-ses_aborted").is_some(),
        "a newer interrupted idle boundary must show the INTERROMPU badge again"
    );
}

#[test]
fn inactive_session_rows_display_permission_input_descendant_and_retrying_countdown_pills() {
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = project.id.clone();
    backend.session = "ses_active".into();
    backend.client.record_session_children(
        &project.id,
        vec![codenomad_client::http::ChildSession {
            id: "ses_child_perm".into(),
            title: "Child awaiting permission".into(),
            parent_id: "ses_parent".into(),
            updated: 500,
        }],
    );
    workspace::bound(&mut s, &backend);
    s.phase = Phase::Ready;
    {
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(backend);
        l.sessions = vec![
            Session {
                id: "ses_active".into(),
                title: "Active conversation".into(),
            },
            Session {
                id: "ses_perm".into(),
                title: "Waiting on permission".into(),
            },
            Session {
                id: "ses_form".into(),
                title: "Waiting on input".into(),
            },
            Session {
                id: "ses_retry".into(),
                title: "Retrying conversation".into(),
            },
            Session {
                id: "ses_parent".into(),
                title: "Parent with waiting child".into(),
            },
        ];
    }

    // Seed inactive session statuses (permission, input, retrying countdown, descendant permission).
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
    agent.test_apply_forms(vec![crate::agent_api::Form {
        id: "form-perm-session".into(),
        owner: crate::agent_api::FormOwner::OtherSession("ses_perm".into()),
        title: "Question".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
    }]);
    s.agent = Some(agent);
    workspace::fixture_session_marker(
        &mut s,
        "ses_perm",
        None,
        workspace::SessionRowStatus::NeedsPermission,
    );
    workspace::fixture_session_marker(
        &mut s,
        "ses_form",
        None,
        workspace::SessionRowStatus::NeedsInput,
    );
    workspace::fixture_session_marker(
        &mut s,
        "ses_retry",
        None,
        workspace::SessionRowStatus::Retrying {
            seconds: 12,
            attempt: 2,
            details: codenomad_client::stream::RetryDetails {
                message: "Rate limited".into(),
                ..Default::default()
            },
        },
    );
    workspace::fixture_session_marker(
        &mut s,
        "ses_child_perm",
        Some("ses_parent"),
        workspace::SessionRowStatus::NeedsPermission,
    );

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(workspace::poll);
    settle(&mut rt);

    let tree = rt.accessibility_json();
    let node_name = |key: &str| {
        find_node(&tree, key)
            .and_then(|n| n["name"].as_str())
            .unwrap_or_default()
            .to_owned()
    };

    assert_eq!(node_name("session-status-ses_perm"), "Needs Permission");
    assert_eq!(node_name("session-status-ses_form"), "Needs Input");

    let retry_label = node_name("session-status-ses_retry");
    assert!(
        retry_label.starts_with("Retrying in ") && retry_label.ends_with('s'),
        "inactive retrying row must display live countdown label: {retry_label}"
    );

    let expand_node =
        find_node(&tree, "session-expand-ses_parent").expect("collapsed parent expander");
    let expand_name = expand_node["name"].as_str().unwrap_or_default();
    assert!(
        expand_name.contains("1 subsession needs input"),
        "collapsed parent expander must reflect descendant permission badge: {expand_name}"
    );

    // Advance past the 12s retry deadline: countdown drops to base "Retrying" label.
    rt.frame(15.0);
    rt.frame(0.016);
    let expired_tree = rt.accessibility_json();
    let expired_retry = find_node(&expired_tree, "session-status-ses_retry")
        .and_then(|n| n["name"].as_str())
        .unwrap_or_default();
    assert_eq!(
        expired_retry, "Retrying",
        "retrying pill must fall back to base Retrying label once countdown reaches 0s"
    );
}

#[test]
fn retrying_countdown_formats_minutes_and_hours_readably() {
    assert_eq!(
        super::super::format_retrying_in("en", 12),
        "Retrying in 12s"
    );
    assert_eq!(
        super::super::format_retrying_in("en", 840),
        "Retrying in 14m"
    );
    assert_eq!(
        super::super::format_retrying_in("en", 8_100),
        "Retrying in 2h 15m"
    );
    assert_eq!(
        super::super::format_retrying_in("en", 18_000),
        "Retrying in 5h"
    );
    assert_eq!(
        super::super::format_retrying_in("fr", 8_100),
        "Nouvelle tentative dans 2h 15m"
    );
}

#[test]
fn pointer_sweep_clears_idle_and_interrupted_badges_and_hides_orphaned_desktop_menu() {
    use rune::{Key, KeyEvent, Mods, TouchPhase};

    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.client.record_session_children(
        &project.id,
        vec![codenomad_client::http::ChildSession {
            id: "ses_child".into(),
            title: "Child Session".into(),
            parent_id: "ses_parent".into(),
            updated: 500,
        }],
    );
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend.clone());
        l.sessions = vec![
            Session {
                id: "ses_idle".into(),
                title: "Idle Session".into(),
            },
            Session {
                id: "ses_int".into(),
                title: "Interrupted Session".into(),
            },
            Session {
                id: "ses_work".into(),
                title: "Working Session".into(),
            },
            Session {
                id: "ses_parent".into(),
                title: "Parent Session".into(),
            },
        ];
    }
    crate::settings::fixture_config_doc(
        &mut s,
        serde_json::json!({"settings": {"keepUnseenSubagentIdleStatus": false}}),
    );
    crate::settings::fixture_state(&mut s, serde_json::json!({}));
    crate::settings::fixture_backend(&mut s, backend);
    workspace::opened(&mut s, &project);
    workspace::fixture_session_marker(&mut s, "ses_idle", None, workspace::SessionRowStatus::Idle);
    workspace::fixture_session_marker(
        &mut s,
        "ses_int",
        None,
        workspace::SessionRowStatus::Interrupted,
    );
    workspace::fixture_session_marker(
        &mut s,
        "ses_work",
        None,
        workspace::SessionRowStatus::Working,
    );
    workspace::fixture_session_marker(
        &mut s,
        "ses_child",
        Some("ses_parent"),
        workspace::SessionRowStatus::Working,
    );

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);

    // 1. Timing::OnRelease defers clearing until pointer_up, then clears swept Idle/Interrupted
    //    badges while preserving active Working.
    let (x0, y0) = rt.find("session-status-ses_idle").expect("idle pill");
    let (x1, y1) = rt.find("session-status-ses_int").expect("interrupted pill");
    let (x2, y2) = rt.find("session-status-ses_work").expect("working pill");
    rt.pointer_move(x0, y0);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x0, y0);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x1, y1);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x2, y2);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.find("session-status-ses_idle").is_some() && rt.find("session-status-ses_int").is_some(),
        "Timing::OnRelease must keep swept badges mounted until pointer_up"
    );
    assert_eq!(
        rt.state
            .session_actions
            .badge_sweep
            .preview(&"ses_idle".to_owned()),
        Some(false),
        "swept starting badge must preview cleared state before release"
    );
    assert_eq!(
        rt.state
            .session_actions
            .badge_sweep
            .preview(&"ses_int".to_owned()),
        Some(false),
        "swept Interrupted badge must preview cleared state before release"
    );
    rt.pointer_up(x2, y2);
    settle(&mut rt);

    assert!(
        rt.find("session-status-ses_idle").is_none(),
        "pointer sweep must clear starting Idle badge on release"
    );
    assert!(
        rt.find("session-status-ses_int").is_none(),
        "pointer sweep must clear swept Interrupted badge on release"
    );
    assert!(
        rt.find("session-status-ses_work").is_some(),
        "pointer sweep must preserve active Working badge"
    );

    // 2. Cancelled drag must not clear swept badges.
    rt.update(|s, _| {
        workspace::fixture_session_marker(s, "ses_idle", None, workspace::SessionRowStatus::Idle);
        workspace::fixture_session_marker(
            s,
            "ses_int",
            None,
            workspace::SessionRowStatus::Interrupted,
        );
    });
    settle(&mut rt);
    let (x0, y0) = rt.find("session-status-ses_idle").expect("idle pill");
    let (x1, y1) = rt.find("session-status-ses_int").expect("interrupted pill");
    rt.pointer_move(x0, y0);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(x0, y0);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(x1, y1);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state
            .session_actions
            .badge_sweep
            .preview(&"ses_int".to_owned()),
        Some(false),
        "active drag should enter sweep preview before cancellation"
    );
    rt.window_focus(false);
    rt.frame(1.0 / 60.0);
    rt.window_focus(true);
    rt.pointer_up(x1, y1);
    settle(&mut rt);
    assert!(
        rt.find("session-status-ses_idle").is_some() && rt.find("session-status-ses_int").is_some(),
        "cancelled drag must not clear swept badges"
    );

    // 3. Real crate::poll closes an open compact desktop menu on the same tick that
    //    workspace::poll expires a subsession's Idle badge, returns focus to session-{id},
    //    and never ghost-reopens when a badge later returns.
    rt.update(|s, _| {
        crate::shell::session_actions::toggle_expanded(s, "ses_parent".into());
        workspace::fixture_session_marker(
            s,
            "ses_child",
            Some("ses_parent"),
            workspace::SessionRowStatus::Idle,
        );
    });
    settle(&mut rt);
    rt.update(|_, tx| tx.focus("session-ses_child", true));
    settle(&mut rt);
    let right = KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    };
    rt.key(right.clone());
    settle(&mut rt);
    rt.key_up(right.clone());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-status-ses_child")),
        "first Right arrow from a clearable-badged row must focus its status clear button"
    );
    rt.key(right.clone());
    settle(&mut rt);
    rt.key_up(right);
    let trigger_key = "session-actions-ses_child:trigger";
    let menu_key = "session-actions-ses_child:menu";
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some(trigger_key)),
        "second Right arrow from a clearable-badged desktop row must focus its compact overflow trigger"
    );
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    settle(&mut rt);
    rt.key_up(enter);
    assert!(
        rt.find(menu_key).is_some(),
        "Enter on the compact overflow trigger must open the session action menu"
    );
    // Advance past the 5s subagent Idle expiry in a single tick driven by crate::poll:
    // workspace::poll expires the badge and poll_session_menu must close the menu on that tick.
    rt.frame(6.0);
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.open_session_menu.is_none()),
        "crate::poll must clear open_session_menu on the same tick workspace::poll expires the badge"
    );
    assert!(
        rt.find(trigger_key).is_none() && rt.find(menu_key).is_none(),
        "expiring the badge must unmount both compact trigger and orphaned menu overlay"
    );
    rt.frame(1.0 / 60.0);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-ses_child")),
        "closing an orphaned compact menu on a still-visible row must return focus to session-{{id}}"
    );
    // Re-appearing badge later must not ghost-reopen the dismissed menu.
    rt.update(|s, _| {
        workspace::fixture_session_marker(
            s,
            "ses_child",
            Some("ses_parent"),
            workspace::SessionRowStatus::Working,
        );
    });
    settle(&mut rt);
    assert!(
        rt.find(menu_key).is_none(),
        "a subsequent badge on the same row must not reopen the dismissed menu"
    );

    // 4a. Collapsing the parent of a row with an open menu must close the menu without ghost-reopen.
    let (cx, cy) = rt.find("session-ses_child").expect("visible child row");
    rt.pointer_move(cx, cy);
    settle(&mut rt);
    let child_trigger = "session-actions-ses_child:trigger";
    let child_menu = "session-actions-ses_child:menu";
    let (ctx, cty) = rt.find(child_trigger).expect("child overflow trigger");
    rt.pointer_down(ctx, cty);
    rt.pointer_up(ctx, cty);
    settle(&mut rt);
    assert!(rt.find(child_menu).is_some(), "child menu must open");
    rt.update(|s, _| {
        crate::shell::session_actions::toggle_expanded(s, "ses_parent".into());
    });
    rt.frame(1.0 / 60.0);
    assert!(
        rt.find(child_menu).is_none()
            && rt
                .state
                .screen
                .launcher()
                .is_some_and(|l| l.open_session_menu.is_none()),
        "collapsing the parent must clear open_session_menu for hidden child rows"
    );
    rt.update(|s, _| {
        crate::shell::session_actions::toggle_expanded(s, "ses_parent".into());
    });
    settle(&mut rt);
    assert!(
        rt.find(child_menu).is_none(),
        "re-expanding the parent must not ghost-reopen the closed child menu"
    );

    // 4b. Filtering out a row with an open menu must close the menu without ghost-reopen.
    let (wx, wy) = rt.find("session-ses_work").expect("working row");
    rt.pointer_move(wx, wy);
    settle(&mut rt);
    let work_trigger = "session-actions-ses_work:trigger";
    let work_menu = "session-actions-ses_work:menu";
    let (wtx, wty) = rt.find(work_trigger).expect("working overflow trigger");
    rt.pointer_down(wtx, wty);
    rt.pointer_up(wtx, wty);
    settle(&mut rt);
    assert!(rt.find(work_menu).is_some(), "working row menu must open");
    rt.update(|s, _| {
        let l = s.screen.launcher_mut().unwrap();
        l.show_search = true;
        l.search = rune::edit::TextEdit::new("Idle Session");
    });
    rt.frame(1.0 / 60.0);
    assert!(
        rt.find(work_menu).is_none()
            && rt
                .state
                .screen
                .launcher()
                .is_some_and(|l| l.open_session_menu.is_none()),
        "filtering out a row must clear open_session_menu"
    );
    rt.update(|s, _| {
        let l = s.screen.launcher_mut().unwrap();
        l.show_search = false;
        l.search = rune::edit::TextEdit::new("");
    });
    settle(&mut rt);
    assert!(
        rt.find(work_menu).is_none(),
        "clearing the filter must not ghost-reopen the dismissed menu"
    );

    // 5. Touch drag and touch mode must not sweep-clear badges.
    let (x0, y0) = rt.find("session-status-ses_idle").expect("idle pill");
    let (x1, y1) = rt.find("session-status-ses_int").expect("interrupted pill");
    rt.touch(1, TouchPhase::Started, x0, y0, 0.01);
    rt.frame(1.0 / 60.0);
    rt.touch(1, TouchPhase::Moved, x1, y1, 0.02);
    rt.frame(1.0 / 60.0);
    rt.touch(1, TouchPhase::Ended, x1, y1, 0.03);
    settle(&mut rt);
    assert!(
        rt.find("session-status-ses_idle").is_some() && rt.find("session-status-ses_int").is_some(),
        "touch gesture must not sweep-clear badges"
    );
    rt.update(|s, _| s.shell.touch_override = true);
    settle(&mut rt);
    let (tx0, ty0) = rt.find("session-status-ses_idle").expect("touch idle pill");
    let (tx1, ty1) = rt
        .find("session-status-ses_int")
        .expect("touch interrupted pill");
    rt.pointer_move(tx0, ty0);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(tx0, ty0);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(tx1, ty1);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(tx1, ty1);
    settle(&mut rt);
    assert!(
        rt.find("session-status-ses_idle").is_some() && rt.find("session-status-ses_int").is_some(),
        "touch mode must not attach pointer sweep clearing to status badges"
    );
}
