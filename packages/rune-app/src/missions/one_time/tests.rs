mod creation;
mod delete;
mod edit;
mod editor_views;
mod profiles_inherit;

use crate::{files::test_http::Http, missions::directory::Panel, platform::reads::Reads};
use codenomad_client::missions::{MapHeader, MissionMap, RunState, Status, Summary, Template};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn make_panel(http: &Http) -> Panel {
    let mut backend = http.backend.clone();
    backend.workspace = "fixture".into();
    let woken = Arc::new(AtomicBool::new(false));
    Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        Arc::new(move || woken.store(true, Ordering::Relaxed)),
    )
}

fn summary(id: &str, title: &str, revision: u64) -> Summary {
    Summary {
        id: id.into(),
        parent_id: None,
        title: Some(title.into()),
        objective: "Ship parity".into(),
        status: Status::Active,
        run_state: Some(RunState::Running),
        coordinator_session_id: "ses_coord".into(),
        updated_at: 1000.0,
        revision,
        finish_sequence: None,
        task_count: Some(1),
        waiting_input: false,
    }
}

fn detail_snapshot(
    id: &str,
    project_id: &str,
    title: &str,
    revision: u64,
    notes: Option<&str>,
) -> crate::missions::detail::Snapshot {
    let mut bodies = json!({ "objective": { "characters": 23 } });
    if let Some(notes) = notes {
        bodies["notes"] = json!({ "characters": notes.encode_utf16().count() });
    }
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "id": id,
            "projectID": project_id,
            "projectCanonical": "/fixture",
            "title": title,
            "excerpt": title,
            "template": "custom",
            "status": "active",
            "runState": "running",
            "edit": {"title":title,"parentID":"msn_parent","status":"running","inProgress":true,
                "launch":{"when":[{"kind":"cron","expression":"0 9 * * *","zone":"UTC"}]}},
            "coordinatorSessionId": "ses_coord",
            "revision": revision,
            "bodies": bodies
        }
    }))
    .unwrap();
    crate::missions::detail::Snapshot::new(MissionMap {
        header,
        tasks: vec![],
        reports: vec![],
        through: 2.0,
    })
}

async fn poll_until(panel: &mut Panel, predicate: impl Fn(&Panel) -> bool) {
    for _ in 0..80 {
        panel.poll();
        if predicate(panel) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("condition not reached within timeout");
}

/// Answers the preferences read every deletion send starts with.
async fn answer_prefs(http: &Http, panel: &mut Panel, delete_sessions: bool) {
    let req = http.accept().await;
    assert!(
        req.header.starts_with("GET /api/storage/config/ui "),
        "unexpected prefs req: {}",
        req.header
    );
    req.reply(
        200,
        json!({ "settings": { "missionDeleteSessions": delete_sessions } }),
    )
    .await;
    poll_until(panel, |p| !p.one_time.prefs_loading).await;
}

fn edit_panel(http: &Http) -> Panel {
    let mut panel = make_panel(http);
    panel.one_time.prefs_loaded = true;
    panel.one_time.open_edit(
        &panel.backend,
        &panel.reads,
        &panel.wake,
        "project",
        "msn_1",
        "Alpha",
        4,
        Template::Custom,
        false,
        false,
        false,
    );
    panel
}

#[test]
fn unattended_create_and_edit_drafts_only_send_changes() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel
            .one_time
            .open_create(&panel.backend, &panel.reads, &panel.wake);
        let crate::missions::one_time::Mode::Create(draft) = panel.one_time.mode.as_mut().unwrap()
        else {
            panic!("expected create mode");
        };
        draft.objective = rune::edit::TextEdit::new("Run nightly audit");
        assert!(!draft.unattended);
        let first = draft.build_request().unwrap();
        assert_eq!(first.unattended, None);
        draft.unattended = true;
        let second = draft.build_request().unwrap();
        assert_eq!(second.unattended, Some(true));
        assert_ne!(first.request_id, second.request_id);

        let mut edit_p = edit_panel(&http);
        let snap = detail_snapshot("msn_1", "project", "Alpha", 4, None);
        let crate::missions::one_time::Mode::Edit(edit) = edit_p.one_time.mode.as_mut().unwrap()
        else {
            panic!("expected edit mode");
        };
        edit.populate(&snap.header.root, &edit_p.one_time.prefs);
        edit.form.objective = rune::edit::TextEdit::new("Ship parity");
        edit.bodies_ready = true;
        edit.loading_bodies = false;
        assert!(!edit.initial_unattended);
        assert_eq!(edit.build_request().unwrap().unattended, None);
        edit.form.unattended = true;
        assert_eq!(edit.build_request().unwrap().unattended, Some(true));
    });
}
