use super::{
    editor::CriterionKind,
    summary::{
        DisplayStatus, describe_criteria, display_status, format_history_entry, status_text,
    },
    *,
};
use crate::missions::{Panel, panel as panel_view};
use codenomad_client::missions::{
    CalendarLaunchHistoryEntry, LaunchCriterion, LaunchPolicy, RepositoryEvent, RepositoryProvider,
    RunState, Status, Summary,
};
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[cfg(not(target_arch = "wasm32"))]
mod creation;
mod refresh;
mod specialized_inputs;

fn test_panel(base: &str) -> Panel {
    let mut backend = Backend::unauthenticated(base).unwrap();
    backend.workspace = "ws_1".into();
    Panel::new(
        backend,
        Some("proj_1".into()),
        Reads::default(),
        Arc::new(|| {}),
    )
}

fn summary(id: &str, status: Status, run_state: Option<RunState>) -> Summary {
    Summary {
        id: id.into(),
        parent_id: None,
        root_id: None,
        title: Some("Nightly audit".into()),
        objective: "Check repository health".into(),
        status,
        run_state,
        coordinator_session_id: "ses_coord_1".into(),
        actor_count: 1,
        updated_at: 1000.0,
        revision: 1,
        finish_sequence: None,
        task_count: Some(0),
    }
}

fn explicit_profiles_json() -> Value {
    let exec = json!({
        "agent": "build",
        "model": {"providerID": "anthropic", "id": "claude-sonnet"}
    });
    json!({
        "coordinator": exec,
        "roles": {"specialist": exec}
    })
}

fn calendar_json(
    id: &str,
    title: &str,
    paused: bool,
    mission_id: Option<&str>,
    launch: Option<Value>,
    last: Option<Value>,
) -> Value {
    let mut obj = json!({
        "id": id,
        "title": title,
        "paused": paused,
        "mission": {
            "title": title,
            "objective": "Review open changes",
            "template": "custom",
            "taskMode": "native",
            "profiles": explicit_profiles_json()
        },
        "rules": [{
            "automationID": "aut_1",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1700000000000u64,
            "runCount": 0
        }]
    });
    if let Some(mid) = mission_id {
        obj["missionID"] = json!(mid);
    }
    if let Some(launch) = launch {
        obj["launch"] = launch;
    }
    if let Some(last) = last {
        obj["last"] = last;
    }
    obj
}

fn decode_calendar(value: Value) -> CalendarView {
    serde_json::from_value(value).unwrap()
}

fn find_node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

#[test]
fn describe_criteria_covers_all_post_1791_variants_and_connectors() {
    let policy = LaunchPolicy {
        when: vec![
            LaunchCriterion::Cron {
                expression: "0 9 * * *".into(),
                zone: "UTC".into(),
            },
            LaunchCriterion::FilesChanged {
                paths: vec!["Cargo.toml".into(), "src/lib.rs".into()],
            },
            LaunchCriterion::BranchCommits {
                directory: "D:/repo".into(),
                git_ref: "refs/heads/main".into(),
            },
            LaunchCriterion::Now,
            LaunchCriterion::ScheduleSuccess {
                mission_id: "msn_prev".into(),
            },
            LaunchCriterion::MissionCompleted {
                mission_id: "msn_one".into(),
            },
            LaunchCriterion::ConversationMessage {
                conversation_id: "ses_chat".into(),
            },
            LaunchCriterion::GithubNotification {
                repository: Some("owner/repo".into()),
            },
            LaunchCriterion::GithubSecurityAlert {
                repository: "owner/repo".into(),
            },
            LaunchCriterion::GithubPullRequest {
                repository: "owner/repo".into(),
                author: Some("alice".into()),
            },
            LaunchCriterion::GithubIssue {
                repository: "owner/repo".into(),
                author: Some("@bob".into()),
            },
            LaunchCriterion::RepositoryActivity {
                provider: RepositoryProvider::Gitlab,
                host: "gitlab.com".into(),
                repository: "group/proj".into(),
                event: RepositoryEvent::PullRequestCreated,
                author: Some("carol".into()),
            },
            LaunchCriterion::RemoteBranchCommits {
                provider: RepositoryProvider::Gitea,
                host: "git.example.com".into(),
                repository: "org/app".into(),
                git_ref: "refs/heads/release".into(),
            },
        ],
    };
    let lines = describe_criteria(&policy, "en");
    assert_eq!(lines.len(), 13);
    assert!(lines[0].contains("0 9 * * *") && lines[0].contains("UTC"));
    assert!(lines[1].starts_with("if · ") && lines[1].contains("Cargo.toml, src/lib.rs"));
    assert!(lines[2].starts_with("or · ") && lines[2].contains("main"));
    assert!(lines[3].starts_with("or · ") && lines[3].contains("Once, now"));
    assert!(lines[4].starts_with("if · ") && lines[4].contains("msn_prev"));
    assert!(lines[11].contains("New merge request") && lines[11].contains("@carol"));
    assert!(lines[12].contains("git.example.com/org/app") && lines[12].contains("release"));
}

#[test]
fn display_status_distinguishes_pre_first_launch_hand_played_edit_after_launch_and_paused() {
    let cal = decode_calendar(calendar_json(
        "cal_1",
        "Nightly",
        false,
        Some("msn_1"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    ));
    // Prepared Mission awaiting first launch.
    let prepared = vec![summary("msn_1", Status::Active, Some(RunState::Prepared))];
    assert_eq!(
        display_status(&cal, &prepared),
        DisplayStatus::AwaitingFirstLaunch
    );
    assert_eq!(
        status_text(DisplayStatus::AwaitingFirstLaunch, "en"),
        "Prepared · Waiting for scheduled run"
    );

    // Prepared Mission played by hand (`Running`) is in progress, not awaiting first launch.
    let hand_played = vec![summary("msn_1", Status::Active, Some(RunState::Running))];
    assert_eq!(
        display_status(&cal, &hand_played),
        DisplayStatus::InProgress
    );

    // Post-launch edit replaced Automations (`last: None`) while `missionID` points to Completed.
    let completed = vec![summary("msn_1", Status::Completed, None)];
    assert_eq!(display_status(&cal, &completed), DisplayStatus::Waiting);

    // Paused calendar reports Paused regardless of Mission run state.
    let paused = decode_calendar(calendar_json(
        "cal_1",
        "Nightly",
        true,
        Some("msn_1"),
        None,
        None,
    ));
    assert_eq!(display_status(&paused, &prepared), DisplayStatus::Paused);
}

#[test]
fn editor_validates_launch_when_and_opaque_replacement() {
    let cal = decode_calendar(calendar_json(
        "cal_edit",
        "Daily review",
        false,
        Some("msn_prep"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    ));
    let mut ed = CalendarEditor::from_view(&cal);
    assert!(!ed.schedule.retained_opaque);
    assert_eq!(ed.schedule.criteria.len(), 1);

    // Duplicate cron fails closed locally.
    ed.schedule.add_criterion();
    assert_eq!(ed.schedule.criteria.len(), 2);
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.duplicate"
    );

    // Switch second criterion to FilesChanged -> becomes `if` condition, valid!
    ed.schedule.criteria[1].switch_kind(CriterionKind::FilesChanged, "UTC");
    ed.schedule.criteria[1].primary = TextEdit::new("Cargo.toml\nsrc/lib.rs");
    let req = ed.build_request().unwrap();
    assert_eq!(req.configuration.launch.as_ref().unwrap().when.len(), 2);

    // Reordering event before cron makes cron a fallback (`else`), which calendar rejects locally.
    ed.schedule.move_criterion(1, -1);
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.unsupported"
    );

    // Opaque stored launch stays read-only until explicitly replaced; metadata-only saves omit launch.
    let opaque_cal = decode_calendar(calendar_json(
        "cal_old",
        "Legacy stored",
        false,
        None,
        Some(json!({"timing": {"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}})),
        None,
    ));
    let mut opaque_ed = CalendarEditor::from_view(&opaque_cal);
    assert!(opaque_ed.schedule.retained_opaque);
    let metadata_only = opaque_ed.build_request().unwrap();
    assert!(metadata_only.configuration.launch.is_none());
    opaque_ed.schedule.replace_retained();
    assert!(!opaque_ed.schedule.retained_opaque);
    assert!(
        opaque_ed
            .build_request()
            .unwrap()
            .configuration
            .launch
            .is_some()
    );

    // Clearing explicit profiles on a calendar that had them fails locally with profilesRequired.
    opaque_ed.profiles = None;
    assert_eq!(
        opaque_ed.build_request().unwrap_err(),
        "missions.recurrence.profilesRequired"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn calendar_launch_count_renders_the_decoded_total_not_history_or_ticks() {
    use crate::files::test_http::{Http, wait};

    crate::platform::block_on(async {
        for (total, retained) in [(31, 20), (37, 20), (0, 1)] {
            let http = Http::new().await;
            let mut panel = test_panel(&http.backend.base);
            panel
                .summaries
                .push(summary("msn_count", Status::Completed, None));
            let (wake, ready) = bounded(1);
            panel.wake = Arc::new(move || {
                let _ = wake.try_send(());
            });
            let history: Vec<_> = (0..retained)
                .map(|i| json!({"at": 1000 + i, "outcome": if total == 0 { "failed" } else { "completed" }}))
                .collect();
            let mut cal = calendar_json(
                "cal_count",
                "Daily",
                false,
                Some("msn_count"),
                None,
                Some(json!({
                    "outcome": "idle", "missionID": "msn_count", "at": 2000,
                    "launches": total, "history": history
                })),
            );
            cal["rules"][0]["runCount"] = json!(40);
            panel.refresh_calendars();
            let req = http.accept().await;
            assert!(
                req.header
                    .starts_with("GET /api/workspaces/ws_1/missions/calendars ")
            );
            req.reply(200, json!({"calendars": [cal]})).await;
            wait(ready.recv()).await.unwrap();
            panel
                .calendars
                .poll(true, &panel.backend, &panel.reads, &panel.wake);
            let calendar = &panel.calendars.entries[0];
            assert_eq!(calendar.last.as_ref().unwrap().launches, Some(total));
            assert_eq!(calendar.history().len(), retained);
            panel.toggle_mission_expanded("msn_count");
            let mut rt = Runtime::new(
                (panel, TextEdit::new("")),
                |s, _| {
                    crate::strings::with_locale("en", || {
                        panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
                    })
                },
                (420.0, 900.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let facts = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("mission-calendar-launch"))
                .unwrap();
            let prefix = format!("{}/", facts.path);
            let text: Vec<_> = elements
                .iter()
                .filter(|el| el.path.starts_with(&prefix))
                .filter_map(|el| el.text.as_deref())
                .collect();
            let expected = total.to_string();
            assert!(
                text.windows(2)
                    .any(|pair| pair == ["Launched passages", expected.as_str()]),
                "{text:?}"
            );
        }
    });
}

#[test]
fn ui_renders_calendars_pre_first_launch_history_and_inline_editor() {
    let mut panel = test_panel("http://127.0.0.1:1/");
    let mut prep_summary = summary("msn_prep", Status::Active, Some(RunState::Prepared));
    prep_summary.title = Some("Morning check".into());
    let mut hist_summary = summary("msn_run_20", Status::Active, Some(RunState::Running));
    hist_summary.title = Some("Nightly sweep".into());
    panel.summaries.push(prep_summary);
    panel.summaries.push(hist_summary);
    let history: Vec<Value> = (1..=20)
        .map(|i| {
            json!({
                "at": 1700000000000u64 + i * 60_000,
                "outcome": if i % 2 == 0 { "completed" } else { "failed" }
            })
        })
        .collect();
    let cal_prep = decode_calendar(calendar_json(
        "cal_prep",
        "Morning check",
        false,
        Some("msn_prep"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 8 * * *", "zone": "UTC"}]})),
        None,
    ));
    let cal_hist = decode_calendar(calendar_json(
        "cal_hist",
        "Nightly sweep",
        false,
        Some("msn_run_20"),
        Some(json!({"when": [
            {"kind": "cron", "expression": "0 2 * * *", "zone": "UTC"},
            {"kind": "files-changed", "paths": ["Cargo.toml"]}
        ]})),
        Some(json!({
            "outcome": "launched",
            "missionID": "msn_run_20",
            "status": "active",
            "coordinatorSessionID": "ses_coord_hist",
            "launches": 20,
            "history": history,
            "at": 1700002000000u64
        })),
    ));
    panel
        .calendars
        .fixture_set_entries(vec![cal_prep, cal_hist]);
    assert!(panel.owns_conversation_target("ses_coord_hist"));
    assert!(!panel.owns_conversation_target("ses_unrelated"));

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (420.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    assert!(
        find_node(&tree, "mission-calendars-section").is_none(),
        "MI12: calendars live inside the unified mission list, never in a bottom section"
    );
    let prep_row = find_node(&tree, "mission-row-msn_prep").expect("prep mission row");
    assert_eq!(prep_row["name"], "Morning check");
    assert!(
        prep_row["description"]
            .as_str()
            .is_some_and(|d| d.starts_with("Waiting for scheduled run")),
        "unexpected prep row description: {prep_row}"
    );

    // Select the second programmed mission with 20 history entries, then expand via chevron.
    let (x, y) = rt.find("mission-row-msn_run_20").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.0.selected.as_deref(), Some("msn_run_20"));
    assert!(
        !rt.state.0.is_mission_expanded("msn_run_20"),
        "clicking mission row must select without expanding"
    );
    let (ex, ey) = rt.find("mission-row-expand-msn_run_20").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(rt.state.0.is_mission_expanded("msn_run_20"));

    let tree = rt.accessibility_json();
    let detail_json = find_node(&tree, "mission-calendar-detail")
        .expect("detail region")
        .to_string();
    // Detail omits redundant repeated title/scenario/goal lines and renders the 4 Solid facts.
    assert!(
        !detail_json.contains("Nightly sweep"),
        "expanded recurring detail must not repeat the mission title: {detail_json}"
    );
    assert!(
        !detail_json.contains("Flexible mission"),
        "expanded recurring detail must not repeat the scenario label: {detail_json}"
    );
    assert!(detail_json.contains("Launch when"));
    assert!(detail_json.contains("if · Explicit files change · Cargo.toml"));
    assert!(detail_json.contains("Desired state"));
    assert!(detail_json.contains("Running"));
    assert!(detail_json.contains("Launched passages"));
    assert!(detail_json.contains("20"));
    assert!(
        find_node(&tree, "mission-detail-playbook").is_none(),
        "recurring mission detail omits trailing playbook chip"
    );
    // Detail sits directly on panel background (no inset card fill or border).
    let elements = rt.elements();
    let detail_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-detail"))
        .expect("detail element mounted");
    assert_eq!(
        detail_el.fill.a, 0.0,
        "recurring mission detail must not paint an inset card fill: {:?}",
        detail_el.fill
    );
    assert_eq!(
        detail_el.border_color, None,
        "recurring mission detail must not draw a framed card border"
    );
    let first_history = find_node(&tree, "mission-calendar-history-0")
        .expect("newest history entry")
        .to_string();
    let last_history = find_node(&tree, "mission-calendar-history-19")
        .expect("oldest history entry")
        .to_string();
    assert!(find_node(&tree, "mission-calendar-history-20").is_none());

    // Newest entry (index 0 in display) is entry #20 ("completed"), oldest (#19) is entry #1 ("failed").
    let newest = format_history_entry(
        &CalendarLaunchHistoryEntry {
            at: 1700000000000u64 + 20 * 60_000,
            outcome: "completed".into(),
        },
        "en",
        "UTC",
    );
    let oldest = format_history_entry(
        &CalendarLaunchHistoryEntry {
            at: 1700000000000u64 + 60_000,
            outcome: "failed".into(),
        },
        "en",
        "UTC",
    );
    assert!(newest.ends_with("· Completed"));
    assert!(
        !newest.contains(":00 "),
        "short date/time must omit seconds: {newest}"
    );
    assert!(
        first_history.contains(&newest),
        "history-0 should render newest entry {newest}, got {first_history}"
    );
    assert!(
        last_history.contains(&oldest),
        "history-19 should render oldest entry {oldest}, got {last_history}"
    );

    // Filter field stays inline to the right of the toolbar icons even in a narrow panel.
    let mut narrow = Runtime::new(
        (
            {
                let mut p = test_panel("http://127.0.0.1:1/");
                p.summaries.push(summary(
                    "msn_narrow",
                    Status::Active,
                    Some(RunState::Running),
                ));
                p
            },
            TextEdit::new(""),
        ),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (260.0, 500.0),
        Env::new(true, 1.0),
    );
    narrow.frame(0.0);
    let narrow_els = narrow.elements();
    let more_btn = narrow_els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-toolbar-more"))
        .expect("toolbar more button");
    let search_box = narrow_els
        .iter()
        .find(|el| el.key.as_deref() == Some("missions-search"))
        .expect("missions search input");
    assert!(
        (search_box.rect[1] - more_btn.rect[1]).abs() <= 6.0
            && search_box.rect[0] >= more_btn.rect[0] + more_btn.rect[2],
        "missions-search must sit to the right of toolbar icons on one row even at 260px: more={:?} search={:?}",
        more_btn.rect,
        search_box.rect
    );

    // Open legacy inline editor via Barre 2 `…` -> Edit (older servers omit `edit` on the header)
    // and verify controls + criterion remove button.
    let legacy_header: codenomad_client::missions::MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "msn_run_20", "projectID": "proj_1", "projectCanonical": "/fixture",
            "title": "Nightly sweep", "excerpt": "Nightly sweep", "template": "custom",
            "status": "active", "runState": "running",
            "coordinatorSessionId": "ses_coord_hist", "revision": 1, "createdAt": 1, "updatedAt": 2,
            "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""}
    }))
    .unwrap();
    rt.update(|s, _| {
        s.0.detail.snapshot = Some(crate::missions::detail::Snapshot {
            header: legacy_header,
            tasks: std::rc::Rc::new(crate::missions::task_rows::TaskRows::new(Vec::new())),
            reports: Default::default(),
            end: 0,
            attention_end: 0,
        });
    });
    rt.frame(0.02);
    let (mx, my) = rt.find("mission-toolbar-more").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (ex, ey) = rt.find("mission-menu-edit").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(rt.state.0.calendars.editor.is_some());
    assert!(rt.find("mission-calendar-editor").is_some());
    assert!(rt.find("mission-calendar-edit-title").is_some());
    assert!(rt.find("mission-calendar-edit-notes").is_some());
    assert!(rt.find("mission-calendar-edit-goal").is_none());
    assert!(rt.find("mission-calendar-save").is_some());
    let notes_h_before = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-edit-notes"))
        .expect("notes field")
        .rect[3];
    let (nx, ny) = rt.find("mission-calendar-edit-notes").unwrap();
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    rt.frame(0.02);
    rt.key(rune::Key::Text("Line 1".into()).into());
    rt.key(rune::Key::Enter.into());
    rt.key(rune::Key::Text("Line 2".into()).into());
    rt.frame(1.0);
    assert_eq!(
        rt.state.0.calendars.editor.as_ref().unwrap().notes.text,
        "Line 1\nLine 2",
        "calendar Notes field must accept multiline text"
    );
    let notes_h_after = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-edit-notes"))
        .expect("notes field after newline")
        .rect[3];
    assert!(
        notes_h_after > notes_h_before,
        "calendar Notes field must grow across lines: before={notes_h_before}, after={notes_h_after}"
    );
    let remove_btn = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-criterion-remove-0"))
        .expect("criterion remove icon button");
    assert!(
        remove_btn.rect[2] <= 36.0 && remove_btn.rect[3] <= 36.0,
        "criterion remove action must be a compact icon button: {:?}",
        remove_btn.rect
    );
}

#[test]
fn hide_cancels_calendar_read_and_ignores_stale_completion() {
    let mut panel = test_panel("http://127.0.0.1:1/");
    let (cancel, cancelled) = CancelToken::new();
    panel.calendars.active_read = Some((7, cancel));
    panel.calendars.owed_refresh = true;
    panel.calendars.cancel();
    assert!(cancelled.is_cancelled());
    assert!(!panel.calendars.owed_refresh);

    // A stale completion for serial 7 is discarded.
    let (cancel2, _) = CancelToken::new();
    panel.calendars.active_read = Some((8, cancel2));
    panel
        .calendars
        .out
        .try_send(Completion {
            kind: OpKind::Read,
            serial: 7,
            outcome: Ok(CalendarOutcome::Ok(vec![decode_calendar(calendar_json(
                "cal_stale",
                "Stale",
                false,
                None,
                None,
                None,
            ))])),
        })
        .unwrap();
    let (changed, _, _) = panel
        .calendars
        .poll(true, &panel.backend, &panel.reads, &panel.wake);
    assert!(!changed);
    assert!(panel.calendars.entries.is_empty());
    assert!(panel.calendars.busy_read());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn http_crud_pause_resume_delete_and_auth_expired_round_trip() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/");

        #[derive(Default)]
        struct ServerState {
            paused: bool,
            deleted: bool,
            title: String,
            auth_expired: bool,
            put_count: usize,
        }
        let shared = Arc::new(Mutex::new(ServerState {
            paused: false,
            deleted: false,
            title: "Daily audit".into(),
            auth_expired: false,
            put_count: 0,
        }));
        let server_state = shared.clone();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let state = server_state.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                    let first = head.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_owned();
                    let target = parts.next().unwrap_or("").to_owned();
                    let content_len: usize = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let body = &buf[header_end..buf.len().min(header_end + content_len)];

                    let (status, payload) = {
                        let mut guard = state.lock().unwrap();
                        if guard.auth_expired {
                            (401, "unauthorized".to_owned())
                        } else if method == "GET" && target == "/api/workspaces/ws_1/missions/calendars" {
                            let list = if guard.deleted {
                                vec![]
                            } else {
                                vec![calendar_json(
                                    "cal_audit",
                                    &guard.title,
                                    guard.paused,
                                    Some("msn_prep"),
                                    Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
                                    None,
                                )]
                            };
                            (200, json!({"calendars": list}).to_string())
                        } else if method == "POST" && target == "/api/workspaces/ws_1/missions/calendars/cal_audit/pause" {
                            guard.paused = true;
                            let list = vec![calendar_json(
                                "cal_audit",
                                &guard.title,
                                true,
                                Some("msn_prep"),
                                Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
                                None,
                            )];
                            (200, json!({"calendars": list}).to_string())
                        } else if method == "POST" && target == "/api/workspaces/ws_1/missions/calendars/cal_audit/resume" {
                            guard.paused = false;
                            let list = vec![calendar_json(
                                "cal_audit",
                                &guard.title,
                                false,
                                Some("msn_prep"),
                                Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
                                None,
                            )];
                            (200, json!({"calendars": list}).to_string())
                        } else if method == "PUT" && target == "/api/workspaces/ws_1/missions/calendars/cal_audit" {
                            let parsed: Value = serde_json::from_slice(body).unwrap();
                            guard.title = parsed["configuration"]["title"]
                                .as_str()
                                .unwrap_or("Updated")
                                .to_owned();
                            guard.put_count += 1;
                            let list = vec![calendar_json(
                                "cal_audit",
                                &guard.title,
                                guard.paused,
                                Some("msn_prep"),
                                Some(parsed["configuration"]["launch"].clone()),
                                None,
                            )];
                            (200, json!({"calendars": list}).to_string())
                        } else if method == "DELETE" && target == "/api/workspaces/ws_1/missions/calendars/cal_audit" {
                            guard.deleted = true;
                            (200, json!({"calendars": []}).to_string())
                        } else {
                            (503, json!({"code": "calendar-unavailable"}).to_string())
                        }
                    };
                    let response = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_counter = wakes.clone();
        let mut backend = Backend::unauthenticated(&base).unwrap();
        backend.workspace = "ws_1".into();
        let mut panel = Panel::new(
            backend,
            Some("proj_1".into()),
            Reads::default(),
            Arc::new(move || {
                wake_counter.fetch_add(1, Ordering::SeqCst);
            }),
        );

        async fn wait_poll(panel: &mut Panel, done: impl Fn(&Panel) -> bool) {
            for _ in 0..200 {
                let _ = panel
                    .calendars
                    .poll(true, &panel.backend, &panel.reads, &panel.wake);
                if done(panel) {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("timed out waiting for calendar operation");
        }

        // 1. Initial GET
        panel.refresh_calendars();
        wait_poll(&mut panel, |p| p.calendars.loaded && !p.calendars.busy_read()).await;
        assert_eq!(panel.calendars.entries.len(), 1);
        assert_eq!(panel.calendars.entries[0].title, "Daily audit");
        assert!(!panel.calendars.entries[0].paused);

        // 2. Pause -> Resume
        panel.toggle_calendar_pause("cal_audit");
        wait_poll(&mut panel, |p| !p.calendars.busy_mutation()).await;
        assert!(panel.calendars.entries[0].paused);

        panel.toggle_calendar_pause("cal_audit");
        wait_poll(&mut panel, |p| !p.calendars.busy_mutation()).await;
        assert!(!panel.calendars.entries[0].paused);

        // 3. Edit title & cron via inline editor -> PUT
        panel.calendars.open_editor("cal_audit");
        {
            let ed = panel.calendars.editor.as_mut().unwrap();
            ed.title = TextEdit::new("Weekly audit");
            ed.schedule.criteria[0].primary = TextEdit::new("0 10 * * 1");
        }
        panel.save_calendar_editor();
        wait_poll(&mut panel, |p| !p.calendars.busy_mutation()).await;
        assert_eq!(shared.lock().unwrap().put_count, 1);
        assert_eq!(panel.calendars.entries[0].title, "Weekly audit");
        assert!(panel.calendars.editor.is_none());

        // 4. Delete confirmation cancel keeps entry; accept removes it
        panel.calendars.request_delete("cal_audit");
        assert_eq!(
            panel.calendars.pending_delete(),
            Some(("cal_audit", "Weekly audit"))
        );
        panel.confirm_calendar_delete(false);
        assert!(panel.calendars.pending_delete().is_none());
        assert_eq!(panel.calendars.entries.len(), 1);

        panel.calendars.request_delete("cal_audit");
        panel.confirm_calendar_delete(true);
        wait_poll(&mut panel, |p| !p.calendars.busy_mutation()).await;
        assert!(panel.calendars.entries.is_empty());

        // 5. 401 surfaces auth_expired through Panel::take_reader_auth_expired()
        shared.lock().unwrap().auth_expired = true;
        panel.refresh_calendars();
        wait_poll(&mut panel, |p| !p.calendars.busy_read()).await;
        assert!(panel.take_reader_auth_expired().is_some());

        server.abort();
    });
}

#[test]
fn unread_last_outcome_renders_waiting_status_without_error() {
    let calendar = decode_calendar(calendar_json(
        "cal_unread",
        "Event watcher",
        false,
        Some("msn_done"),
        None,
        Some(json!({
            "outcome": "unread",
            "missionID": "msn_done",
            "status": "completed",
            "launches": 1,
            "history": [],
            "at": 1700000000000u64
        })),
    ));
    let done = summary("msn_done", Status::Completed, None);
    let status = display_status(&calendar, &[done]);
    assert_eq!(status, DisplayStatus::Waiting);
    assert_eq!(status_text(status, "en"), "Waiting for scheduled run");
}

#[test]
fn new_calendar_build_request_preserves_parent_id_and_uses_native_task_mode() {
    use crate::missions::one_time::Mode;
    use codenomad_client::{
        missions::{TaskMode, Template},
        settings::missions::{MissionExecution, MissionModelRef, MissionProfiles},
    };

    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_sub_mission("msn_parent_42");
    panel.schedule_new_mission();

    let Some(Mode::Create(draft)) = &mut panel.one_time.mode else {
        panic!("expected create draft");
    };
    draft.title = TextEdit::new("Nightly child");
    draft.objective = TextEdit::new("Run scheduled child check");
    draft.template = Template::Custom;
    let exec = MissionExecution {
        agent: Some("build".into()),
        model: Some(MissionModelRef {
            provider_id: "anthropic".into(),
            id: "claude-sonnet".into(),
            variant: None,
        }),
    };
    draft.profiles = Some(MissionProfiles {
        coordinator: Some(exec.clone()),
        roles: std::collections::BTreeMap::from([("specialist".into(), exec)]),
        ..MissionProfiles::default()
    });
    let calendar = draft.calendar.as_ref().expect("new calendar");
    let req = calendar
        .build_request(draft)
        .expect("valid calendar save request");
    assert_eq!(
        req.configuration.parent_id.as_deref(),
        Some("msn_parent_42")
    );
    assert_eq!(req.configuration.task_mode, Some(TaskMode::Native));
    let wire = serde_json::to_value(&req).unwrap();
    assert_eq!(wire["configuration"]["parentID"], "msn_parent_42");
    assert_eq!(wire["configuration"]["taskMode"], "native");
}

#[test]
fn create_form_shortcuts_and_controls_render_and_sync_cron() {
    use super::cron_shortcut::CronShortcut;
    use crate::missions::one_time::Mode;

    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |state, _| {
            crate::strings::with_locale("en", || {
                panel_view(&state.0, |s: &mut (Panel, TextEdit)| {
                    (Some(&mut s.0), &mut s.1)
                })
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Secondary form actions have visible bordered/filled styling (not transparent ghost).
    for key in [
        "mission-brief-choose",
        "mission-create-schedule",
        "mission-brief-save-as",
        "mission-one-time-cancel",
    ] {
        let el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing form button {key}"));
        assert!(
            el.fill.a > 0.0,
            "expected visible resting fill on form button {key}"
        );
    }

    // "Start automatically" checkbox renders its label inline inside the checkbox row.
    let start_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-one-time-start"))
        .expect("start checkbox");
    assert!(
        start_el.rect[2] > 100.0,
        "expected labeled setting_row checkbox rather than isolated square cell, width={}",
        start_el.rect[2]
    );

    // Opening Schedule defaults to Every day (0 9 * * *) and syncs shortcuts both ways.
    rt.update(|state, _| state.0.schedule_new_mission());
    rt.frame(0.02);
    assert!(
        rt.find("mission-calendar-criterion-shortcut-0-trigger")
            .is_some()
    );
    assert!(rt.find("mission-calendar-criterion-time-0").is_some());
    assert!(rt.find("mission-calendar-criterion-primary-0").is_some());

    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        assert_eq!(row.cron_shortcut(), CronShortcut::Daily);
        row.select_cron_shortcut(CronShortcut::Hours);
        assert_eq!(row.primary.text, "0 */4 * * *");
        row.set_shortcut_hours(6);
        assert_eq!(row.primary.text, "0 */6 * * *");
        row.select_cron_shortcut(CronShortcut::Weekly);
        assert_eq!(row.primary.text, "0 9 * * 1,2,3,4,5");
        row.toggle_shortcut_weekday(5);
        assert_eq!(row.primary.text, "0 9 * * 1,2,3,4,5,6");
        row.select_cron_shortcut(CronShortcut::Monthly);
        assert_eq!(row.primary.text, "0 9 1 * *");
        row.shortcut_month_day = TextEdit::new("15");
        row.apply_shortcut_month_day();
        assert_eq!(row.primary.text, "0 9 15 * *");
        row.shortcut_time = TextEdit::new("14:30");
        row.apply_shortcut_time();
        assert_eq!(row.primary.text, "30 14 15 * *");
        row.primary = TextEdit::new("0 8 * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Daily);
        assert_eq!(row.shortcut_time.text, "08:00");
        row.primary = TextEdit::new("*/15 * * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Minutes);
        row.set_shortcut_minutes(5);
        assert_eq!(row.primary.text, "*/5 * * * *");
        row.primary = TextEdit::new("*/7 * * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Custom);
    });
}

#[test]
fn once_shortcut_round_trips_an_at_launch_criterion() {
    use super::cron_shortcut::CronShortcut;
    let once = json!({"kind": "at", "at": "2026-12-24T09:30", "zone": "Europe/Paris"});
    let cal = decode_calendar(calendar_json(
        "cal_once",
        "Once",
        false,
        Some("msn_once"),
        Some(json!({"when": [once]})),
        None,
    ));
    let mut ed = CalendarEditor::from_view(&cal);
    let row = &ed.schedule.criteria[0];
    assert_eq!(row.cron_shortcut(), CronShortcut::Once);
    assert_eq!(
        (
            row.shortcut_date.text.as_str(),
            row.shortcut_time.text.as_str()
        ),
        ("2026-12-24", "09:30")
    );
    // Unchanged, the stored launch is not resent.
    assert!(ed.build_request().unwrap().configuration.launch.is_none());

    ed.schedule.criteria[0].shortcut_time = TextEdit::new("10:15");
    let req = ed.build_request().unwrap();
    assert_eq!(
        req.configuration.launch.unwrap().when,
        vec![LaunchCriterion::At {
            at: "2026-12-24T10:15".into(),
            zone: "Europe/Paris".into()
        }]
    );

    ed.schedule.criteria[0].shortcut_date = TextEdit::new("2026-02-30");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.date"
    );
}

#[test]
fn choosing_advanced_cron_keeps_expression_and_switches_editor_mode() {
    use super::cron_shortcut::CronShortcut;
    use super::editor::CriterionDraft;
    use crate::missions::one_time::Mode;

    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    panel.schedule_new_mission();

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |state, _| {
            crate::strings::with_locale("en", || {
                panel_view(&state.0, |s: &mut (Panel, TextEdit)| {
                    (Some(&mut s.0), &mut s.1)
                })
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Default schedule starts in Daily mode with its time field visible.
    assert!(rt.find("mission-calendar-criterion-time-0").is_some());

    // Choosing Advanced (cron) keeps "0 9 * * *" and switches mode to Custom without Daily fields.
    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        assert_eq!(row.cron_shortcut(), CronShortcut::Daily);
        row.select_cron_shortcut(CronShortcut::Custom);
        assert_eq!(row.cron_shortcut(), CronShortcut::Custom);
        assert_eq!(row.primary.text, "0 9 * * *");
    });
    rt.frame(0.02);
    assert!(
        rt.find("mission-calendar-criterion-time-0").is_none(),
        "Advanced (cron) mode should hide the Daily time field"
    );
    assert!(rt.find("mission-calendar-criterion-primary-0").is_some());

    // Editing a matching cron while explicitly in Advanced keeps Advanced mode; loading an
    // expression still recognises its initial shortcut mode.
    rt.update(|state, _| {
        let Some(Mode::Create(draft)) = &mut state.0.one_time.mode else {
            panic!("expected create draft");
        };
        let row = &mut draft.calendar.as_mut().unwrap().schedule.criteria[0];
        row.primary = TextEdit::new("0 8 * * *");
        row.sync_shortcuts_from_cron();
        assert_eq!(row.cron_shortcut(), CronShortcut::Custom);
        assert_eq!(row.shortcut_time.text, "08:00");

        let loaded_daily = CriterionDraft::from_criterion(
            &LaunchCriterion::Cron {
                expression: "0 8 * * *".into(),
                zone: "UTC".into(),
            },
            "UTC",
        )
        .unwrap();
        assert_eq!(loaded_daily.cron_shortcut(), CronShortcut::Daily);
        assert_eq!(loaded_daily.shortcut_time.text, "08:00");

        let loaded_minutes = CriterionDraft::from_criterion(
            &LaunchCriterion::Cron {
                expression: "*/15 * * * *".into(),
                zone: "UTC".into(),
            },
            "UTC",
        )
        .unwrap();
        assert_eq!(loaded_minutes.cron_shortcut(), CronShortcut::Minutes);
        assert_eq!(loaded_minutes.shortcut_minutes, 15);

        let loaded_custom = CriterionDraft::from_criterion(
            &LaunchCriterion::Cron {
                expression: "*/7 * * * *".into(),
                zone: "UTC".into(),
            },
            "UTC",
        )
        .unwrap();
        assert_eq!(loaded_custom.cron_shortcut(), CronShortcut::Custom);
    });
}

#[test]
fn title_only_edit_of_unprojectable_and_projectable_calendars_sends_no_launch() {
    use super::cron_shortcut::CronShortcut;

    // 1. Server omits `launch` when a stored schedule cannot be projected (e.g. `every: "2 hours"`
    // without event conditions): Rune retains it read-only and sends no `launch` on title-only save.
    let mut unprojectable = calendar_json(
        "cal_every_2h",
        "Every two hours",
        false,
        Some("msn_every"),
        None,
        None,
    );
    unprojectable["rules"] = json!([{
        "automationID": "aut_every_2h",
        "trigger": { "type": "every", "every": "2 hours" },
        "tz": "UTC",
        "runCount": 0
    }]);
    let view = decode_calendar(unprojectable);
    assert!(view.launch.is_none());
    assert!(super::editor::is_retained_policy(&view));

    let mut editor = CalendarEditor::from_view(&view);
    assert!(
        editor.schedule.retained_opaque,
        "missing launch projection must stay retained rather than fabricating a default cron"
    );
    assert!(editor.schedule.criteria.is_empty());

    editor.title = TextEdit::new("Renamed interval");
    let req = editor.build_request().unwrap();
    assert_eq!(req.configuration.title.as_deref(), Some("Renamed interval"));
    assert!(req.configuration.objective.is_none());
    assert!(req.configuration.notes.is_none());
    assert!(req.configuration.template.is_none());
    assert!(req.configuration.launch.is_none());
    assert!(req.configuration.profiles.is_none());
    let wire = serde_json::to_value(&req).unwrap();
    assert!(
        wire["configuration"].get("launch").is_none(),
        "title-only save must omit launch from the serialized request"
    );
    assert!(
        wire["configuration"].get("objective").is_none(),
        "title-only save must omit untouched objective"
    );
    assert!(
        wire["configuration"].get("template").is_none(),
        "title-only save must omit untouched template"
    );
    assert!(
        wire["configuration"].get("profiles").is_none(),
        "untouched profiles must be omitted from the serialized request"
    );

    // Explicitly replacing the stored policy sends `launch` even when profiles were untouched.
    editor.schedule.replace_retained();
    assert!(!editor.schedule.retained_opaque);
    let replaced = editor.build_request().unwrap();
    assert!(replaced.configuration.launch.is_some());

    // 2. Projectable cron calendar: switching to Advanced (cron) without changing the expression,
    // or making a whitespace-only cron edit, still omits `launch` so concurrent schedule edits
    // made elsewhere are never overwritten.
    let cron_view = decode_calendar(calendar_json(
        "cal_daily",
        "Daily check",
        false,
        Some("msn_daily"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    ));
    let mut cron_editor = CalendarEditor::from_view(&cron_view);
    assert!(!cron_editor.schedule.retained_opaque);
    cron_editor.schedule.criteria[0].select_cron_shortcut(CronShortcut::Custom);
    cron_editor.schedule.criteria[0].primary = TextEdit::new("0  9 * * *");
    cron_editor.title = TextEdit::new("Daily check (renamed)");
    let cron_req = cron_editor.build_request().unwrap();
    assert!(
        cron_req.configuration.launch.is_none(),
        "choosing Advanced or changing only cron whitespace must not send launch"
    );

    // 3. A v3 programmed Mission with only a coordinator model override (or no profiles) saves
    // cleanly when profiles are untouched, on both title-only and schedule-only edits.
    let mut partial_profiles = calendar_json(
        "cal_partial_prof",
        "Coordinator override only",
        false,
        Some("msn_part"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    partial_profiles["mission"]["profiles"] = json!({
        "coordinator": {
            "model": { "providerID": "openai", "id": "gpt-5" }
        }
    });
    let partial_view = decode_calendar(partial_profiles);
    let mut partial_ed = CalendarEditor::from_view(&partial_view);
    partial_ed.title = TextEdit::new("Renamed override mission");
    let partial_title_req = partial_ed.build_request().unwrap();
    assert!(partial_title_req.configuration.launch.is_none());
    assert!(partial_title_req.configuration.profiles.is_none());

    partial_ed.schedule.criteria[0].primary = TextEdit::new("0 10 * * *");
    let partial_sched_req = partial_ed.build_request().unwrap();
    assert!(partial_sched_req.configuration.launch.is_some());
    assert!(partial_sched_req.configuration.profiles.is_none());

    let mut no_profiles = calendar_json(
        "cal_no_prof",
        "No profiles",
        false,
        Some("msn_noprof"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    no_profiles["mission"]
        .as_object_mut()
        .unwrap()
        .remove("profiles");
    let no_prof_view = decode_calendar(no_profiles);
    let mut no_prof_ed = CalendarEditor::from_view(&no_prof_view);
    no_prof_ed.title = TextEdit::new("Renamed no-profile mission");
    let no_prof_req = no_prof_ed.build_request().unwrap();
    assert!(no_prof_req.configuration.launch.is_none());
    assert!(no_prof_req.configuration.profiles.is_none());

    // Changing only the template (e.g. via a saved configuration without profiles) is allowed
    // when profiles are unchanged and omitted.
    no_prof_ed.template = codenomad_client::missions::Template::Debug;
    let template_only_req = no_prof_ed.build_request().unwrap();
    assert_eq!(
        template_only_req.configuration.template,
        Some(codenomad_client::missions::Template::Debug)
    );
    assert!(template_only_req.configuration.profiles.is_none());
    assert!(template_only_req.configuration.launch.is_none());
}

#[test]
fn shortcut_picker_selects_by_index_across_non_default_locale() {
    use super::cron_shortcut::CronShortcut;
    use crate::missions::one_time::Mode;

    let mut panel = test_panel("http://127.0.0.1:1/");
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    panel.schedule_new_mission();

    // Render in French while the global/callback locale outside `with_locale` stays English.
    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |state, _| {
            crate::strings::with_locale("fr", || {
                panel_view(&state.0, |s: &mut (Panel, TextEdit)| {
                    (Some(&mut s.0), &mut s.1)
                })
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Open the shortcut picker and click option 1 ("Toutes les N heures" -> CronShortcut::Hours).
    let (tx, ty) = rt
        .find("mission-calendar-criterion-shortcut-0-trigger")
        .expect("shortcut trigger");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);

    let (ox, oy) = rt.find("option1").expect("hours shortcut option");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);

    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    let row = &draft.calendar.as_ref().unwrap().schedule.criteria[0];
    assert_eq!(row.cron_shortcut(), CronShortcut::Hours);
    assert_eq!(row.primary.text, "0 */4 * * *");
}

#[test]
fn unvalidatable_projected_criteria_stay_retained_for_metadata_saves() {
    // Mixed-case forge host `GitHub.com` is rejected by Rune's client validation (`Url::parse`
    // lowercases hosts), so loading treats the policy as retained and title-only saves succeed.
    let view = decode_calendar(calendar_json(
        "cal_mixed_host",
        "Mixed host watcher",
        false,
        Some("msn_mh"),
        Some(json!({
            "when": [{
                "kind": "repository-activity",
                "provider": "github",
                "host": "GitHub.com",
                "repository": "org/repo",
                "event": "pull-request-created"
            }]
        })),
        None,
    ));
    assert!(super::editor::is_retained_policy(&view));

    let mut editor = CalendarEditor::from_view(&view);
    assert!(editor.schedule.retained_opaque);
    assert!(editor.schedule.criteria.is_empty());

    editor.title = TextEdit::new("Renamed mixed host watcher");
    let req = editor.build_request().unwrap();
    assert_eq!(
        req.configuration.title.as_deref(),
        Some("Renamed mixed host watcher")
    );
    assert!(req.configuration.launch.is_none());
}

#[test]
fn schedule_only_edit_omits_unchanged_metadata_fields() {
    let mut cal_json = calendar_json(
        "cal_meta_diff",
        "Morning review",
        false,
        Some("msn_md"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    cal_json["mission"]["notes"] = json!("Keep notes");
    let view = decode_calendar(cal_json);
    let mut editor = CalendarEditor::from_view(&view);

    // No edits at all -> empty patch.
    let noop = editor.build_request().unwrap();
    assert!(noop.configuration.is_empty_patch());

    // Schedule-only edit sends only `launch`, omitting title, objective, notes, template, and profiles.
    editor.schedule.criteria[0].primary = TextEdit::new("0 10 * * *");
    let sched_only = editor.build_request().unwrap();
    assert!(!sched_only.configuration.is_empty_patch());
    assert!(sched_only.configuration.launch.is_some());
    assert!(sched_only.configuration.title.is_none());
    assert!(sched_only.configuration.objective.is_none());
    assert!(sched_only.configuration.notes.is_none());
    assert!(sched_only.configuration.template.is_none());
    assert!(sched_only.configuration.profiles.is_none());
    let wire = serde_json::to_value(&sched_only).unwrap();
    let cfg = wire["configuration"].as_object().unwrap();
    assert_eq!(cfg.len(), 1);
    assert!(cfg.contains_key("launch"));

    // Clearing previously non-empty notes sends `notes: ""` without touching other unchanged fields.
    editor.schedule.criteria[0].primary = TextEdit::new("0 9 * * *");
    editor.notes = TextEdit::new("");
    let clear_notes = editor.build_request().unwrap();
    assert_eq!(clear_notes.configuration.notes.as_deref(), Some(""));
    assert!(clear_notes.configuration.title.is_none());
    assert!(clear_notes.configuration.objective.is_none());
    assert!(clear_notes.configuration.template.is_none());
    assert!(clear_notes.configuration.launch.is_none());

    // Updating profiles on a Debug calendar without changing its playbook omits `template`,
    // validates roles against Debug in Rune, and passes client save validation.
    use codenomad_client::missions::{ExecutionProfile, ModelRef, Profiles, Template};
    let make_exec = |model: &str| ExecutionProfile {
        agent: Some("build".into()),
        model: Some(ModelRef {
            provider_id: "anthropic".into(),
            id: model.into(),
            variant: None,
        }),
    };
    let debug_profiles = |model: &str| {
        let p = make_exec(model);
        Profiles {
            coordinator: Some(p.clone()),
            roles: Some(
                Template::Debug
                    .allowed_roles()
                    .iter()
                    .map(|r| ((*r).to_owned(), p.clone()))
                    .collect(),
            ),
        }
    };
    let mut debug_json = calendar_json(
        "cal_debug_prof",
        "Debug mission",
        false,
        Some("msn_dbg"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    );
    debug_json["mission"]["template"] = json!("debug");
    debug_json["mission"]["profiles"] = serde_json::to_value(debug_profiles("sonnet")).unwrap();
    let debug_view = decode_calendar(debug_json);
    let mut debug_ed = CalendarEditor::from_view(&debug_view);
    debug_ed.profiles = Some(debug_profiles("opus"));
    let debug_req = debug_ed.build_request().unwrap();
    assert!(debug_req.configuration.template.is_none());
    assert!(debug_req.configuration.profiles.is_some());

    // Supplying Custom-only roles for a Debug calendar is still rejected locally by Rune.
    debug_ed.profiles = Some(Profiles {
        coordinator: Some(make_exec("opus")),
        roles: Some(std::collections::BTreeMap::from([(
            "specialist".into(),
            make_exec("opus"),
        )])),
    });
    assert_eq!(
        debug_ed.build_request().unwrap_err(),
        "missions.recurrence.profilesRequired"
    );
}

#[test]
fn editor_validation_targets_zone_and_source_and_files_changed_is_multiline() {
    let cal = decode_calendar(calendar_json(
        "cal_val",
        "Daily check",
        false,
        Some("msn_val"),
        Some(json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]})),
        None,
    ));
    let mut ed = CalendarEditor::from_view(&cal);

    // Invalid Cron timezone reports error.zone, not error.cron.
    ed.schedule.criteria[0].secondary = TextEdit::new("Europe / Paris");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.zone"
    );

    // Invalid GitHub repo with a valid author reports error.source, not error.author.
    ed.schedule.criteria[0].switch_kind(CriterionKind::GithubPullRequest, "UTC");
    ed.schedule.criteria[0].primary = TextEdit::new("not-a-repo");
    ed.schedule.criteria[0].secondary = TextEdit::new("alice");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.source"
    );
    ed.schedule.criteria[0].primary = TextEdit::new("org/repo");
    ed.schedule.criteria[0].secondary = TextEdit::new("bad author!");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.author"
    );

    // Invalid forge host on RepositoryActivity with valid author reports error.source.
    ed.schedule.criteria[0].switch_kind(CriterionKind::RepositoryActivity, "UTC");
    ed.schedule.criteria[0].host = TextEdit::new("bad host");
    ed.schedule.criteria[0].primary = TextEdit::new("org/repo");
    ed.schedule.criteria[0].author = TextEdit::new("alice");
    assert_eq!(
        ed.build_request().unwrap_err(),
        "missions.scheduling.error.source"
    );

    // Render calendar editor with FilesChanged + RepositoryActivity: verify multiline FilesChanged,
    // Host label, framed header close button, footer order, empty-objective Save disable, and Escape.
    let mut panel = test_panel("http://127.0.0.1:1/");
    let cal_ui = decode_calendar(calendar_json(
        "cal_ui",
        "Watch files",
        false,
        Some("msn_ui"),
        Some(json!({
            "when": [
                {"kind": "files-changed", "paths": ["Cargo.toml"]},
                {
                    "kind": "repository-activity",
                    "provider": "gitlab",
                    "host": "gitlab.com",
                    "repository": "group/proj",
                    "event": "pull-request-created"
                }
            ]
        })),
        None,
    ));
    panel.summaries = vec![summary("msn_ui", Status::Active, Some(RunState::Prepared))];
    panel.calendars.entries = vec![cal_ui];
    panel.select("msn_ui");
    panel.open_calendar_editor("cal_ui");

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (420.0, 1200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("mission-calendar-close").is_some());
    let els = rt.elements();
    let cancel_rect = els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-cancel"))
        .expect("cancel button")
        .rect;
    let save_rect = els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-calendar-save"))
        .expect("save button")
        .rect;
    assert!(
        cancel_rect[0] < save_rect[0],
        "Cancel must appear before Save: cancel={cancel_rect:?} save={save_rect:?}"
    );
    let tree = rt.accessibility_json();
    let host_node = find_node(&tree, "mission-calendar-criterion-host-1").expect("host field");
    let input = find_node(host_node, "input").expect("editable host");
    assert_eq!(input["name"], "Host");

    // FilesChanged field accepts multiline input via Enter.
    rt.update(|s, _| {
        s.0.calendars.editor.as_mut().unwrap().schedule.criteria[0].primary = TextEdit::new("");
    });
    rt.frame(0.02);
    let (fx, fy) = rt.find("mission-calendar-criterion-primary-0").unwrap();
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(0.02);
    rt.key(rune::Key::Text("Cargo.toml".into()).into());
    rt.key(rune::Key::Enter.into());
    rt.key(rune::Key::Text("src/lib.rs".into()).into());
    rt.frame(0.02);
    assert_eq!(
        rt.state
            .0
            .calendars
            .editor
            .as_ref()
            .unwrap()
            .schedule
            .criteria[0]
            .primary
            .text,
        "Cargo.toml\nsrc/lib.rs"
    );

    // Clearing objective disables Save.
    rt.update(|s, _| {
        s.0.calendars.editor.as_mut().unwrap().objective = TextEdit::new("   ");
    });
    rt.frame(0.02);
    let empty_tree = rt.accessibility_json();
    let save_node = find_node(&empty_tree, "mission-calendar-save").expect("save button");
    assert!(
        save_node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|st| st == "disabled")),
        "Save must be disabled when objective is empty: {save_node}"
    );

    // Pressing Escape inside the calendar editor closes it cleanly.
    let (tx, ty) = rt.find("mission-calendar-edit-title").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(
        rt.state.0.calendars.editor.is_none(),
        "Escape must close inline calendar editor"
    );
}
