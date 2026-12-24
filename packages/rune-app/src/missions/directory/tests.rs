mod coordinator_activity;
mod foreign_events;
mod pause_activity;
mod selection_refresh;

use super::{row_activity::task_marks_wanted, *};
use crate::missions::child_activity;
use codenomad_client::missions::{Status, TaskMark, TaskStatus};
use rune_theme_codenomad::shell::notices::sidebar::SessionBadgeKind;
use std::time::Duration;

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
        root_id: None,
        title: Some(title.into()),
        objective: "Fixture".into(),
        status: Status::Active,
        run_state: None,
        coordinator_session_id: "ses_fixture".into(),
        actor_count: 1,
        updated_at: 0.0,
        revision: 0,
        finish_sequence: None,
        task_count: None,
    }
}

pub(super) fn page(
    project: &str,
    order: &str,
    offset: u64,
    total: u64,
    rows: Vec<Summary>,
) -> DirectoryPage {
    DirectoryPage {
        project_id: project.into(),
        finish_high_water: None,
        window: Window {
            order: order.into(),
            offset,
            end: offset + rows.len() as u64,
            total,
        },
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
        tasks: vec![
            serde_json::from_value(serde_json::json!({
                "id":"task","key":"worker-task","status":"ready","updatedAt":1
            }))
            .unwrap(),
        ],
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
    use serde_json::json;

    let mut state = panel();
    let completed = |updated_at, revision| Summary {
        status: Status::Completed,
        task_count: Some(2),
        updated_at,
        revision,
        ..summary("m", "Backlog #27")
    };
    assert!(state.accept(
        Read::Refresh,
        page("project", "first", 0, 1, vec![completed(10.0, 0)]),
    ));
    let mut row = completed(20.0, 1);
    state.summaries[0] = completed(20.0, 1);
    assert!(task_marks_wanted(&row, state.task_seen.through));
    assert_eq!(state.child_activity(&row), None);

    let marks = |status| {
        Arc::new(child_activity::Marks {
            revision: row.revision,
            through: row.updated_at,
            tasks: vec![
                serde_json::from_value(json!({
                    "id": "worker", "key": "worker", "status": status, "updatedAt": 18,
                    "actorSessionId": "ses_worker"
                }))
                .unwrap(),
                serde_json::from_value(json!({
                    "id": "result", "key": "result", "status": "completed", "updatedAt": 19
                }))
                .unwrap(),
            ],
            unseen_tail: false,
            tail_covered_at: None,
            partial: false,
        })
    };
    for (status, worker, expected) in [
        ("ready", Permission, Some(SessionBadgeKind::Permission)),
        ("blocked", Form, Some(SessionBadgeKind::Permission)),
        ("ready", Running, Some(Working)),
        ("blocked", Running, Some(Working)),
        ("needs-input", Unknown, Some(Idle)),
        ("completed", Permission, Some(SessionBadgeKind::Permission)),
        ("completed", Running, Some(Working)),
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
                    "{status}/{worker:?}, selected={:?}, expanded={expanded}",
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
fn completed_unselected_row_reads_task_marks_without_loading_its_map() {
    use crate::files::test_http::Http;
    use codenomad_client::missions::content_digest;
    use serde_json::json;

    for (first_page_unseen, watermark_evicted) in [(false, false), (true, false), (false, true)] {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut state = panel();
            state.backend = http.backend.clone();
            let mut row = summary("m", "Backlog #27");
            row.status = Status::Completed;
            row.task_count = Some(51);
            row.revision = 3;
            row.updated_at = 21.0;
            state.summaries = vec![Summary {
                status: row.status,
                task_count: row.task_count,
                revision: row.revision,
                updated_at: row.updated_at,
                ..summary("m", "Backlog #27")
            }];
            state.task_seen.seed(10.0);
            if watermark_evicted {
                state.mark_children_read("m", 20);
                state.row_activities.insert(
                    row.id.clone(),
                    (
                        row.revision,
                        0,
                        RowObservation {
                            detail_marks: Some(child_activity::Marks {
                                revision: 4,
                                through: 20.0,
                                partial: true,
                                ..Default::default()
                            }),
                            ..Default::default()
                        },
                    ),
                );
            }
            state.visible = true;
            let server = tokio::spawn(async move {
                let order = "a".repeat(43);
                let offsets: &[u64] = if watermark_evicted {
                    &[0, 0, 50]
                } else if first_page_unseen {
                    &[0]
                } else {
                    &[0, 50]
                };
                for &offset in offsets {
                    let request = http.accept().await;
                    let mut selector =
                        json!({"source":"task-marks","missionID":"m","window":{"offset":offset}});
                    if offset > 0 {
                        selector["window"]["order"] = json!(order);
                    }
                    assert_eq!(request.body, selector);
                    let end = (offset + 50).min(51);
                    let rows: Vec<_> = (offset..end)
                    .map(|i| {
                        json!({"id":format!("task-{i}"),"key":format!("task-{i}"),
                         "status":if i == 50 || first_page_unseen && i == 0 {"completed"} else {"failed"},
                        "updatedAt":if i < 50 {20} else {19}})
                        .to_string()
                    })
                    .collect();
                    let pieces: Vec<_> = rows.iter().enumerate().map(|(index, text)| {
                    json!({"index":index,"offset":0,"characters":text.encode_utf16().count(),"text":text})
                }).collect();
                    request.reply(200, json!({
                    "available":true,"version":1,"projectID":"project","source":"task-marks",
                     "missionID":"m","revision":4,"taskMarksThrough":20,"discardedEvents":0,
                    "controlUnavailable":false,"notificationUnavailable":false,"cleanupUnavailable":false,
                    "window":{"order":order,"offset":offset,"end":end,"total":51},
                    "page":{"total":rows.len(),"digest":content_digest(&format!("[{}]", rows.join(","))),"pieces":pieces},
                })).await;
                }
            });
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
            tokio::time::timeout(Duration::from_secs(3), async {
                while state.child_activity(&row) != Some(SessionBadgeKind::Idle) {
                    let completion = state.row_activity_in.recv().await.unwrap();
                    assert!(state.row_activity_out.try_send(completion).is_ok());
                    state.poll();
                }
            })
            .await
            .unwrap();
            tokio::time::timeout(Duration::from_secs(3), server)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(state.selected, None);
            assert!(!state.is_mission_expanded("m"));
            assert!(state.detail.snapshot.is_none());
            assert_eq!(state.child_activity(&row), Some(SessionBadgeKind::Idle));
        });
    }
}

#[test]
fn a_failed_tail_reread_keeps_a_known_unread_task() {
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
    state.mark_children_read("known", 20);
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
                    tasks: vec![TaskMark {
                        id: "task".into(),
                        key: "task".into(),
                        status: TaskStatus::Completed,
                        updated_at: 21.0,
                        actor_session_id: None,
                    }],
                    tail_covered_at: Some(20.0),
                    ..Default::default()
                })),
                ..Default::default()
            },
        ),
    );
    for index in 0..128 {
        state.record_task_seen(Acknowledgement::Through {
            mission: format!("mission-{index}"),
            at: 20,
        });
    }
    assert_eq!(state.task_seen.through("known"), Some(10));
    assert_eq!(
        state.child_activity(&state.summaries[0]),
        Some(SessionBadgeKind::Idle)
    );

    let (cancel, _) = CancelToken::new();
    state
        .row_chevron_flights
        .insert(id.clone(), (epoch, cancel));
    // The row observer returned without marks when the task-marks read failed.
    assert!(
        state
            .row_activity_out
            .try_send((id, revision, epoch, Ok(RowObservation::default()),))
            .is_ok()
    );
    state.poll();
    assert_eq!(
        state.child_activity(&state.summaries[0]),
        Some(SessionBadgeKind::Idle)
    );
    assert!(state.row_chevron_flights.is_empty());

    // Both read scopes can still prove an unread task at the same revision.
    use super::super::{detail::Snapshot, task_rows::TaskRows};
    use serde_json::json;
    state.selected = Some("known".into());
    state.detail.snapshot = Some(Snapshot {
        header: serde_json::from_value(json!({
            "root": {
                "version": 1, "id": "known", "projectID": "project", "projectCanonical": "/fixture",
                "excerpt": "Fixture", "template": "custom", "status": "completed", "coordinatorSessionId": "ses_fixture",
                "revision": 0, "createdAt": 1, "updatedAt": 21, "historyTruncated": false, "bodies": {}
            },
            "collections": {},
            "tasks": {
                "page": {"order": "", "offset": 0, "end": 1, "total": 2, "counts": {"completed": 2}, "reports": 0},
                "pins": [], "reportPins": [], "version": ""
            }
        })).unwrap(),
        tasks: std::rc::Rc::new(TaskRows::new(vec![serde_json::from_value(json!({
            "id": "another", "key": "another", "title": "Another", "role": "developer",
            "status": "completed", "blockedBy": [], "order": 0, "createdAt": 1, "updatedAt": 21,
            "dependents": 0, "reportCount": 0, "outstandingExecution": false
        })).unwrap()])),
        reports: HashMap::new(),
        end: 1,
    });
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
    assert!(state.accept(Read::Refresh, page("project", "first", 0, 1, vec![row]),));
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
    use codenomad_client::missions::content_digest;
    use serde_json::{Value, json};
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
            let order = "a".repeat(43);
            let page = |rows: Vec<Value>| {
                let rows: Vec<_> = rows.into_iter().map(|value| value.to_string()).collect();
                let pieces: Vec<_> = rows.iter().enumerate().map(|(index, text)| {
                    json!({"index":index,"offset":0,"characters":text.encode_utf16().count(),"text":text})
                }).collect();
                json!({"total": rows.len(), "digest": content_digest(&format!("[{}]", rows.join(","))), "pieces":pieces})
            };
            loop {
                let request = http.accept().await;
                let Some(source) = request.body["source"].as_str() else {
                    assert!(
                        request
                            .header
                            .starts_with("GET /api/workspaces/owned/missions/calendars ")
                    );
                    request.reply(404, json!({})).await;
                    continue;
                };
                let mut response = json!({
                    "available":true,"version":1,"projectID":"project","source":source,
                    "discardedEvents":0,"controlUnavailable":false,
                    "notificationUnavailable":false,"cleanupUnavailable":false
                });
                let key = match source {
                    "summaries" => {
                        response["finishHighWater"] = json!(0);
                        response["window"] = json!({"order":order,"offset":0,"end":6,"total":6});
                        response["page"] = page((0..6).map(|i| json!({
                            "id":format!("m-{i}"),"title":format!("Mission {i}"),"objective":"Demo",
                            "status":"active","runState":"running","coordinatorSessionId":format!("ses_{i}"),
                            "actorCount":1,"taskCount":0,"updatedAt":1,"revision":3
                        })).collect());
                        source.to_owned()
                    }
                    "activity" => {
                        let mission = request.body["missionID"].as_str().unwrap();
                        let i = mission.strip_prefix("m-").unwrap();
                        let session = format!("ses_{i}");
                        response["missionID"] = json!(mission);
                        response["revision"] = json!(3);
                        response["phase"] = json!("observed");
                        response["observedAt"] = json!(1);
                        response["page"] = page(vec![json!({
                            "context":{
                                "id":mission,"projectID":"project","revision":3,
                                "status":"active","runState":"running","coordinatorSessionId":session,
                                "actors":[{"sessionId":session,"title":"Coordinator",
                                    "location":{"directory":"/fixture"},"reportOwed":false,"callOpen":false}],
                                "actorPage":{"order":order,"offset":0,"end":1,"total":1},
                                "discardedEvents":0,"controlUnavailable":false,
                                "notificationUnavailable":false,"cleanupUnavailable":false
                            },
                            "coverage":"unknown","requests":{"state":"unknown","items":[]},
                            "activity":{"actors":[],"family":{"state":"unknown","members":[]}}
                        })]);
                        mission.to_owned()
                    }
                    _ => panic!("unexpected Mission selector: {}", request.body),
                };
                requests.lock().unwrap().push(key);
                request.reply(200, response).await;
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
        // The same seven reads (one directory page, six exact observations) used to be
        // followed by another six observations after unrelated workspace activity.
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
