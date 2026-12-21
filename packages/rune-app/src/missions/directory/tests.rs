mod coordinator_activity;
mod foreign_events;
mod pause_activity;
mod selection_refresh;

use super::{row_activity::task_marks_wanted, *};
use crate::missions::{child_activity, observation::RowActivity};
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
        rows: DirectoryRows::Summaries(rows),
    }
}

pub(super) fn find_key<'a>(
    tree: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if tree["key"] == key {
        Some(tree)
    } else {
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_key(child, key))
    }
}

#[test]
fn closed_mission_opens_its_observed_request_on_the_first_click() {
    use codenomad_client::missions::{MissionQuestion, RequestIdentity};
    use rune::{Env, Runtime};

    let mut panel = panel();
    panel.summaries.push(summary("mission", "Waiting Mission"));
    let request = RequestIdentity {
        session_id: "ses_fixture".into(),
        id: "form-exact".into(),
        form: true,
    };
    panel.row_activities.insert(
        "mission".into(),
        (
            0,
            panel.row_activity_epoch,
            RowObservation {
                flag_questions: vec![MissionQuestion {
                    request: request.clone(),
                    actor_session_id: "ses_fixture".into(),
                    coordinator_child: None,
                    decision_tasks: vec![],
                }],
                ..Default::default()
            },
        ),
    );
    type Harness = (Panel, TextEdit, Vec<RequestIdentity>);
    let mut rt = Runtime::new(
        (panel, TextEdit::new(""), vec![]),
        |s: &Harness, _| {
            crate::strings::with_locale("en", || {
                super::super::panel_body(
                    &s.0,
                    |s: &mut Harness| (Some(&mut s.0), &mut s.1),
                    None,
                    Some(std::rc::Rc::new(
                        |s: &mut Harness, request, _: &mut rune::Tx| {
                            assert!(s.0.matches_active_question(&request));
                            s.2.push(request);
                        },
                    )),
                    false,
                    |_, _| {},
                )
            })
        },
        (420.0, 620.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("mission-row-mission").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.2.as_slice(), std::slice::from_ref(&request));
    rt.state.0.settle_question(&request);
    assert!(!rt.state.0.matches_active_question(&request));
    assert!(rt.state.0.closed_row_question("mission").is_none());
}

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
        actor_session_id: "ses_fixture".into(),
        coordinator_child: Some("worker".into()),
        decision_tasks: vec![],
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
                task_questions: vec![first.clone(), last.clone()],
                native: child_activity::native::Evidence {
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
    use ActorState::{Background, Form, IdleWithoutReport, Permission, Queued, Running};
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
        Kind::Summaries,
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
        ("ready", Background, Some(Working)),
        ("ready", Running, Some(Working)),
        ("blocked", Running, Some(Working)),
        ("queued", Queued, Some(Working)),
        ("needs-input", IdleWithoutReport, Some(Idle)),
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
        .insert("ses_worker".into(), IdleWithoutReport);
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
                        replaced_by_task_key: None,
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
        attention_end: 0,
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
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 1, vec![row]),
    ));
    assert!(!state.task_seen.seen("m", "task", 20.0));
}

#[test]
fn an_overlapping_event_preserves_the_first_row_display_and_owes_revalidation() {
    let mut state = panel();
    state.visible = true;
    state.summaries = vec![summary("m", "Mission")];
    let epoch = state.row_activity_epoch;
    let (cancel, _) = CancelToken::new();
    state
        .row_activity_flights
        .insert("m".into(), (epoch, cancel));
    state.activity_changed(0.1, Some("ses_fixture"));
    let observation = RowObservation {
        display: RowActivity {
            has_working: true,
            ..RowActivity::default()
        },
        family_sessions: Some(HashSet::from(["ses_fixture".into()])),
        ..RowObservation::default()
    };
    assert!(
        state
            .row_activity_out
            .try_send(("m".into(), 0, epoch, Ok(observation)))
            .is_ok()
    );
    state.poll();
    assert!(state.row_activity(&state.summaries[0]).unwrap().has_working);
    assert!(state.row_activity_due.is_some());
    assert!(state.row_activity_flights.is_empty());
}

#[test]
fn a_chevron_read_never_clears_the_coordinators_interrupted_indication() {
    let mut state = panel();
    state.summaries = vec![summary("m", "Mission")];
    let flag = RowActivity {
        coordinator_state: Some(ActorState::IdleWithoutReport),
        ..RowActivity::default()
    };
    state.fixture_row_activity("m", 0, flag);
    let epoch = state.row_activity_epoch;
    let (cancel, _) = CancelToken::new();
    state
        .row_chevron_flights
        .insert("m".into(), (epoch, cancel));
    let row = RowObservation {
        actors: Some(HashMap::new()),
        ..RowObservation::default()
    };
    assert!(
        state
            .row_activity_out
            .try_send(("m".into(), 0, epoch, Ok(row)))
            .is_ok()
    );
    state.poll();
    assert_eq!(state.row_activity(&state.summaries[0]), Some(flag));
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
                    "cleanups" => {
                        response["window"] = json!({"order":order,"offset":0,"end":0,"total":0});
                        response["page"] = page(vec![]);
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
                                    "location":{"directory":"/fixture"},"reportOwed":true,"callOpen":false}],
                                "actorPage":{"order":order,"offset":0,"end":1,"total":1},
                                "discardedEvents":0,"controlUnavailable":false,
                                "notificationUnavailable":false,"cleanupUnavailable":false
                            },
                            "coverage":"observed","requests":{"state":"observed","items":[]},
                            "activity":{"actors":[{"sessionId":session,"state":"running"}],
                                "family":{"state":"observed","members":[]}}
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
                .all(|row| state.row_activity(row).unwrap().has_working)
        );
        // The same eight reads (two directory pages, six exact observations) used to be
        // followed by another six observations after unrelated workspace activity.
        let settled = state.now;
        state.activity_changed(settled + 0.1, Some("ses_unrelated"));
        state.refresh_when_due(settled + 6.0, &mut tx);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert_eq!(seen.lock().unwrap().len(), 8);

        for offset in [6.0, 6.1, 6.2] {
            state.activity_changed(settled + offset, Some("ses_2"));
        }
        state.refresh_when_due(settled + 8.0, &mut tx);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while !state.row_activity_flights.is_empty() {
            state.poll();
            assert!(tokio::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(&seen.lock().unwrap()[8..], ["m-2"]);
        server.abort();
    });
}
