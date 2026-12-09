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
            message: "Rate limited".into(),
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
    let mut s = ready_project_state();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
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
        ];
    }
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

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Sweep pointer from Idle pill across Interrupted and Working pills.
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
    rt.pointer_up(x2, y2);
    settle(&mut rt);

    assert!(
        rt.find("session-status-ses_idle").is_none(),
        "pointer sweep must clear starting Idle badge"
    );
    assert!(
        rt.find("session-status-ses_int").is_none(),
        "pointer sweep must clear swept Interrupted badge"
    );
    assert!(
        rt.find("session-status-ses_work").is_some(),
        "pointer sweep must preserve active Working badge"
    );

    // Desktop row with badge uses compact overflow trigger; if the badge clears while that menu
    // is open, the orphaned menu overlay and state must close rather than stay mounted or reopen.
    rt.update(|s, _| {
        workspace::fixture_session_marker(s, "ses_idle", None, workspace::SessionRowStatus::Idle);
    });
    settle(&mut rt);
    let (rx, ry) = rt.find("session-ses_idle").expect("idle session row");
    rt.pointer_move(rx, ry);
    settle(&mut rt);
    let trigger_key = "session-actions-ses_idle:trigger";
    let menu_key = "session-actions-ses_idle:menu";
    assert!(
        rt.find(trigger_key).is_some(),
        "desktop row with status badge should render compact overflow trigger"
    );
    let (tx, ty) = rt.find(trigger_key).expect("overflow trigger");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    settle(&mut rt);
    assert!(
        rt.find(menu_key).is_some(),
        "clicking overflow trigger should open session action menu"
    );
    rt.update(|s, _| {
        assert!(workspace::clear_session_badge(s, "ses_idle"));
    });
    settle(&mut rt);
    assert!(
        rt.find(trigger_key).is_none(),
        "clearing the badge returns the desktop row to inline actions"
    );
    assert!(
        rt.find(menu_key).is_none(),
        "clearing the badge must not leave an orphaned session menu overlay mounted"
    );
    rt.update(|s, tx| {
        crate::launcher::poll(s, tx);
    });
    settle(&mut rt);
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.open_session_menu.is_none()),
        "poll must clear open_session_menu when the compact trigger disappears"
    );
    // Re-appearing badge later must not ghost-reopen the dismissed menu.
    rt.update(|s, _| {
        workspace::fixture_session_marker(
            s,
            "ses_idle",
            None,
            workspace::SessionRowStatus::Working,
        );
    });
    settle(&mut rt);
    assert!(
        rt.find(menu_key).is_none(),
        "a subsequent badge on the same row must not reopen the dismissed menu"
    );
}
