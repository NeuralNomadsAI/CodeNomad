mod coordinator_activity;
mod foreign_events;
mod pause_activity;
mod selection_refresh;

use super::{row_activity::task_marks_wanted, *};
use crate::missions::{
    child_activity,
    detail::Snapshot,
    test_map::{answer, step},
};
use codenomad_client::missions::{MissionMap, Status, TaskMark, TaskStatus};
use rune_theme_codenomad::shell::notices::sidebar::SessionBadgeKind;
use serde_json::{Value, json};

pub(super) fn mark(
    id: &str,
    key: &str,
    status: TaskStatus,
    updated_at: f64,
    actor: Option<&str>,
) -> TaskMark {
    TaskMark {
        id: id.into(),
        key: key.into(),
        status,
        updated_at,
        actor_session_id: actor.map(str::to_owned),
    }
}

/// The detail one map read of these facts leaves.
pub(super) fn snapshot(header: Value, tasks: Vec<Value>, reports: Vec<Value>) -> Snapshot {
    Snapshot::new(MissionMap {
        header: serde_json::from_value(header).unwrap(),
        tasks: tasks
            .into_iter()
            .map(|task| serde_json::from_value(task).unwrap())
            .collect(),
        reports: reports
            .into_iter()
            .map(|report| serde_json::from_value(report).unwrap())
            .collect(),
        through: 0.0,
    })
}

pub(super) fn panel() -> Panel {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = "fixture".into();
    Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        std::sync::Arc::new(|| {}),
    )
}

pub(super) fn summary(id: &str, title: &str) -> Summary {
    Summary {
        id: id.into(),
        parent_id: None,
        title: Some(title.into()),
        objective: "Fixture".into(),
        status: Status::Active,
        run_state: None,
        coordinator_session_id: "ses_fixture".into(),
        updated_at: 0.0,
        revision: 0,
        finish_sequence: None,
        task_count: None,
        waiting_input: false,
    }
}

pub(super) fn page(project: &str, rows: Vec<Summary>) -> DirectoryPage {
    DirectoryPage {
        project_id: project.into(),
        rows,
    }
}

pub(super) use crate::test_ui::find_node as find_key;

#[test]
fn a_linked_child_chevron_clears_after_its_last_exact_request_settles() {
    use codenomad_client::missions::{MissionQuestion, RequestIdentity};
    let mut panel = panel();
    let mut mission = summary("mission", "Waiting");
    mission.task_count = Some(1);
    panel.summaries.push(mission);
    let question = |id: &str| MissionQuestion {
        request: RequestIdentity {
            session_id: "worker".into(),
            id: id.into(),
            form: true,
        },
        coordinator_child: "worker".into(),
    };
    let first = question("first");
    let last = question("last");
    let marks = child_activity::Marks {
        tasks: vec![mark("task", "worker-task", TaskStatus::Ready, 1.0, None)],
        ..Default::default()
    };
    panel.row_activities.insert(
        "mission".into(),
        (
            0,
            panel.row_activity_epoch,
            RowObservation {
                marks: Some(Arc::new(marks)),
                native: child_activity::native::Evidence {
                    questions: vec![first.clone(), last.clone()],
                    states: HashMap::from([("worker-task".into(), ActorState::Form)]),
                    links: HashMap::from([("worker-task".into(), "worker".into())]),
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
    );
    assert_eq!(
        panel.child_activity(&panel.summaries[0]),
        Some(SessionBadgeKind::Permission)
    );
    panel.settle_question(&first.request);
    assert_eq!(
        panel.child_activity(&panel.summaries[0]),
        Some(SessionBadgeKind::Permission)
    );
    panel.settle_question(&last.request);
    assert_eq!(panel.child_activity(&panel.summaries[0]), None);
}

#[test]
fn completed_mission_chevron_follows_its_children_independent_of_selection_and_fold() {
    use ActorState::{Form, Permission, Running, Unknown};
    use SessionBadgeKind::{Idle, Working};

    let mut state = panel();
    let completed = |updated_at, revision| Summary {
        status: Status::Completed,
        task_count: Some(2),
        updated_at,
        revision,
        ..summary("m", "Backlog #27")
    };
    assert!(state.accept(page("project", vec![completed(10.0, 0)])));
    let mut row = completed(20.0, 1);
    state.summaries[0] = completed(20.0, 1);
    assert!(task_marks_wanted(&row, state.task_seen.through));
    assert_eq!(state.child_activity(&row), None);

    let marks = |status| {
        Arc::new(child_activity::Marks {
            revision: row.revision,
            through: row.updated_at,
            tasks: vec![
                mark("worker", "worker", status, 18.0, Some("ses_worker")),
                mark("result", "result", TaskStatus::Completed, 19.0, None),
            ],
        })
    };
    use TaskStatus::{Blocked, Completed, NeedsInput, Ready};
    for (status, worker, expected) in [
        (Ready, Permission, Some(SessionBadgeKind::Permission)),
        (Blocked, Form, Some(SessionBadgeKind::Permission)),
        (Ready, Running, Some(Working)),
        (Blocked, Running, Some(Working)),
        (NeedsInput, Unknown, Some(Idle)),
        (Completed, Permission, Some(SessionBadgeKind::Permission)),
        (Completed, Running, Some(Working)),
    ] {
        state.row_activities.insert(
            row.id.clone(),
            (
                row.revision,
                state.row_activity_epoch,
                RowObservation {
                    marks: Some(marks(status)),
                    actors: Some(HashMap::from([
                        ("ses_worker".into(), worker),
                        ("ses_fixture".into(), Permission),
                    ])),
                    activity_attempted: true,
                    ..RowObservation::default()
                },
            ),
        );
        for selected in [None, Some(row.id.clone())] {
            state.selected = selected;
            for expanded in [false, true] {
                state.expanded_missions.clear();
                if expanded {
                    state.expanded_missions.insert(row.id.clone());
                }
                assert_eq!(
                    state.child_activity(&row),
                    expected,
                    "{status:?}/{worker:?}, selected={:?}, expanded={expanded}",
                    state.selected,
                );
            }
        }
    }

    let through = state.unseen_children_through(&row).unwrap();
    state.selected = None;
    state.expanded_missions.clear();
    state.visible = true;
    state.mark_children_read("m", through);
    state.sync_row_activities();
    assert_eq!(state.unseen_children_through(&row), None);
    assert_eq!(state.child_activity(&row), Some(Working));

    let (_, _, observation) = state.row_activities.get_mut("m").unwrap();
    let actors = observation.actors.as_mut().unwrap();
    actors.insert("ses_worker".into(), Form);
    assert_eq!(
        state.child_activity(&row),
        Some(SessionBadgeKind::Permission)
    );
    state
        .row_activities
        .get_mut("m")
        .unwrap()
        .2
        .actors
        .as_mut()
        .unwrap()
        .insert("ses_worker".into(), Unknown);
    state.sync_row_activities();
    assert_eq!(state.child_activity(&row), None);
    row.revision += 1;
    assert_eq!(state.child_activity(&row), None);
}

#[test]
fn a_completed_unselected_row_reads_its_steps_once_without_loading_its_detail() {
    use crate::files::test_http::{Http, wait};

    for watermark_evicted in [false, true] {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut state = panel();
            state.backend = http.backend.clone();
            let mut row = summary("m", "Backlog #27");
            row.status = Status::Completed;
            row.task_count = Some(2);
            row.revision = 3;
            row.updated_at = 21.0;
            state.summaries = vec![row];
            state.task_seen.seed(10.0);
            if watermark_evicted {
                state.mark_children_read("m", 20);
            }
            state.visible = true;
            state.sync_row_activities();
            if watermark_evicted {
                for index in 0..128 {
                    state.record_task_seen(Acknowledgement::Through {
                        mission: format!("mission-{index}"),
                        at: 20,
                    });
                }
                assert_eq!(state.task_seen.through("m"), Some(10));
            }
            let request = http.accept().await;
            assert!(
                request
                    .header
                    .starts_with("GET /api/workspaces/owned/missions/v3/m/map ")
            );
            let plan = json!([
                step("done", "completed", json!({"updatedAt": 20})),
                step("failed", "failed", json!({"updatedAt": 19})),
            ]);
            let map = answer("project", "m", 3, json!({"status": "completed"}), plan);
            request
                .reply(200, serde_json::from_str(&map).unwrap())
                .await;
            wait(async {
                while state.row_chevron_flights.contains_key("m") {
                    let completion = state.row_activity_in.recv().await.unwrap();
                    assert!(state.row_activity_out.try_send(completion).is_ok());
                    state.poll();
                }
            })
            .await;
            assert_eq!(state.selected, None);
            assert!(!state.is_mission_expanded("m"));
            assert!(state.detail.snapshot.is_none());
            assert_eq!(
                state.child_activity(&state.summaries[0]),
                Some(SessionBadgeKind::Idle)
            );
            http.quiet().await;
        });
    }
}

#[test]
fn a_failed_reread_keeps_a_known_unread_task() {
    let mut state = panel();
    let row = Summary {
        status: Status::Completed,
        updated_at: 21.0,
        ..summary("known", "Mission")
    };
    let id = row.id.clone();
    let revision = row.revision;
    state.summaries = vec![row];
    state.task_seen.seed(10.0);
    state.visible = true;
    let epoch = state.row_activity_epoch;
    state.row_activities.insert(
        id.clone(),
        (
            revision,
            epoch,
            RowObservation {
                marks: Some(Arc::new(child_activity::Marks {
                    through: 21.0,
                    tasks: vec![mark("task", "task", TaskStatus::Completed, 21.0, None)],
                    ..Default::default()
                })),
                ..Default::default()
            },
        ),
    );
    assert_eq!(
        state.child_activity(&state.summaries[0]),
        Some(SessionBadgeKind::Idle)
    );

    let (cancel, _) = CancelToken::new();
    state
        .row_chevron_flights
        .insert(id.clone(), (epoch, cancel));
    assert!(
        state
            .row_activity_out
            .try_send((id, revision, epoch, Err("refused".into())))
            .is_ok()
    );
    state.poll();
    assert_eq!(
        state.child_activity(&state.summaries[0]),
        Some(SessionBadgeKind::Idle)
    );
    assert!(state.row_chevron_flights.is_empty());

    // Both read scopes can still prove an unread task at the same revision.
    state.selected = Some("known".into());
    state.detail.snapshot = Some(snapshot(
        json!({"root": {
            "id": "known", "projectID": "project", "projectCanonical": "/fixture",
            "excerpt": "Fixture", "template": "custom", "status": "completed",
            "coordinatorSessionId": "ses_fixture", "revision": 0
        }}),
        vec![json!({
            "id": "another", "key": "another", "title": "Another", "role": "developer",
            "status": "completed", "blockedBy": [], "order": 0, "updatedAt": 21,
            "dependents": 0, "reportCount": 0, "outstandingExecution": false
        })],
        vec![],
    ));
    state.record_task_seen(Acknowledgement::Task {
        mission: "known".into(),
        task: "task".into(),
        at: 21,
    });
    assert_eq!(
        state.child_activity(&state.summaries[0]),
        Some(SessionBadgeKind::Idle)
    );
}

#[test]
fn an_open_panel_keeps_its_baseline_when_its_project_slot_is_lost() {
    let mut state = panel();
    state.task_seen.seed(10.0);
    state.sync_task_seen(&mut super::super::TaskSeen::default(), &mut Vec::new());
    let row = Summary {
        updated_at: 20.0,
        ..summary("m", "Mission")
    };
    assert!(state.accept(page("project", vec![row])));
    assert!(!state.task_seen.seen("m", "task", 20.0));
}

#[test]
fn an_overlapping_event_fences_the_first_row_read_and_owes_revalidation() {
    let mut state = panel();
    state.visible = true;
    state.summaries = vec![summary("m", "Mission")];
    let epoch = state.row_activity_epoch;
    let (cancel, _) = CancelToken::new();
    state
        .row_activity_flights
        .insert("m".into(), (epoch, cancel));
    state.activity_changed(0.1, Some("ses_fixture"));
    assert!(
        state
            .row_activity_out
            .try_send(("m".into(), 0, epoch, Ok(RowObservation::default())))
            .is_ok()
    );
    state.poll();
    assert_eq!(state.row_activities["m"].1, 0);
    assert!(state.row_activity_due.is_some());
    assert!(state.row_activity_flights.is_empty());
}

#[test]
fn opening_reads_six_mission_rows_once_despite_unrelated_workspace_activity() {
    use crate::files::test_http::Http;
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let requests = seen.clone();
        let server = tokio::spawn(async move {
            loop {
                let request = http.accept().await;
                let path = request
                    .header
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                if path == "/api/workspaces/owned/missions/v3/summaries" {
                    let missions: Vec<_> = (0..6)
                        .map(|i| {
                            json!({
                                "id":format!("m-{i}"),"parentID":null,"title":format!("Mission {i}"),
                                "excerpt":"Demo","status":"running","scheduled":false,"open":true,
                                "lastOutcome":null,"passes":1,"steps":0,"sessionID":format!("ses_{i}"),
                                "revision":3,"updatedAt":1
                            })
                        })
                        .collect();
                    requests.lock().unwrap().push("summaries".to_owned());
                    let list = json!({"projectID":"project","missions":missions});
                    request.reply(200, list).await;
                    continue;
                }
                let Some(mission) = path
                    .strip_prefix("/api/workspaces/owned/missions/v3/")
                    .and_then(|rest| rest.strip_suffix("/map"))
                else {
                    assert_eq!(path, "/api/workspaces/owned/missions/calendars");
                    request.reply(404, json!({})).await;
                    continue;
                };
                let i = mission.strip_prefix("m-").unwrap();
                let session = json!({"sessionID": format!("ses_{i}")});
                let map = answer("project", mission, 3, session, json!([]));
                requests.lock().unwrap().push(mission.to_owned());
                request
                    .reply(200, serde_json::from_str(&map).unwrap())
                    .await;
            }
        });
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        state.supported = Some(true);
        state.show(true);
        let mut tx = rune::Tx::default();
        let started = tokio::time::Instant::now();
        loop {
            state.poll();
            state.refresh_when_due(started.elapsed().as_secs_f64(), &mut tx);
            if state.row_activities.len() == 6 {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "opening requests: {:?}",
                seen.lock().unwrap()
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            state
                .summaries
                .iter()
                .all(|row| state.row_activities[&row.id].2.activity_read)
        );
        // Seven reads (one directory list, six maps): unrelated workspace activity adds none.
        let settled = state.now;
        state.activity_changed(settled + 0.1, Some("ses_unrelated"));
        state.refresh_when_due(settled + 6.0, &mut tx);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(seen.lock().unwrap().len(), 7);

        // The server reports no live activity, so a read row is not read again for it.
        for offset in [6.0, 6.1, 6.2] {
            state.activity_changed(settled + offset, Some("ses_2"));
        }
        state.refresh_when_due(settled + 8.0, &mut tx);
        assert!(state.row_activity_flights.is_empty());
        server.abort();
    });
}

#[test]
fn retired_completed_steps_never_raise_unseen_activity_or_marks() {
    let header = json!({"root": {
        "id": "m", "projectID": "project", "projectCanonical": "/fixture",
        "excerpt": "Fixture", "template": "custom", "status": "completed",
        "coordinatorSessionId": "ses_fixture", "revision": 1
    }});
    let retired_task = json!({
        "id": "old", "key": "old", "title": "Initial check", "role": "specialist",
        "status": "completed", "retired": true, "blockedBy": [], "order": 0,
        "updatedAt": 20, "dependents": 0, "reportCount": 0,
        "outstandingExecution": false, "actorSessionId": "ses_old"
    });
    let active_task = json!({
        "id": "now", "key": "now", "title": "Final check", "role": "specialist",
        "status": "completed", "retired": false, "blockedBy": [], "order": 1,
        "updatedAt": 21, "dependents": 0, "reportCount": 0,
        "outstandingExecution": false
    });
    let map = MissionMap {
        header: serde_json::from_value(header.clone()).unwrap(),
        tasks: vec![
            serde_json::from_value(retired_task.clone()).unwrap(),
            serde_json::from_value(active_task.clone()).unwrap(),
        ],
        reports: vec![],
        through: 21.0,
    };
    let map_marks = child_activity::Marks::from_map(&map);
    assert_eq!(map_marks.tasks.len(), 1);
    assert_eq!(map_marks.tasks[0].id, "now");

    let combined_snap = snapshot(
        header.clone(),
        vec![retired_task.clone(), active_task.clone()],
        vec![],
    );
    let detail_marks = child_activity::Marks::from_detail(&combined_snap, 21.0);
    assert_eq!(detail_marks.tasks.len(), 1);
    assert_eq!(detail_marks.tasks[0].id, "now");

    let mut state = panel();
    let row = Summary {
        revision: 1,
        status: Status::Completed,
        updated_at: 21.0,
        ..summary("m", "Mission")
    };
    state.summaries = vec![row.clone()];
    state.selected = Some("m".into());
    state.task_seen.seed(10.0);
    state.detail.snapshot = Some(snapshot(header.clone(), vec![retired_task], vec![]));
    assert_eq!(state.child_activity(&row), None);
    assert_eq!(state.unseen_children_through(&row), None);
    state.acknowledge_task("m", "old", "old");
    assert!(!state.task_seen.seen("m", "old", 20.0));

    state.detail.snapshot = Some(snapshot(header, vec![active_task], vec![]));
    assert_eq!(state.child_activity(&row), Some(SessionBadgeKind::Idle));
    assert_eq!(state.unseen_children_through(&row), Some(21));
}
