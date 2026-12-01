use super::*;
use codenomad_client::missions::Status;

fn panel() -> Panel {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = "fixture".into();
    Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        std::sync::Arc::new(|| {}),
    )
}

fn summary(id: &str, title: &str) -> Summary {
    Summary {
        id: id.into(),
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

fn page(project: &str, order: &str, offset: u64, total: u64, rows: Vec<Summary>) -> DirectoryPage {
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
                    rune::el(),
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
        ("blocked", Running, Some(Idle)),
        ("queued", Queued, Some(Idle)),
        ("needs-input", IdleWithoutReport, Some(Idle)),
        ("completed", Running, Some(Idle)),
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
    state.mark_children_read("m", through);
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

#[test]
fn keeps_selection_until_complete_coverage_and_pins_it_in_search() {
    let mut panel = panel();
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("b", "Beta")])
    ));
    panel.select("b");
    panel.filter = TextEdit::new("Alpha");
    assert_eq!(
        panel
            .shown_rows()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert_eq!(
        panel.summaries.len(),
        2,
        "same snapshot keeps previously loaded rows"
    );
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "changed", 0, 2, vec![summary("a", "Alpha")])
    ));
    assert_eq!(panel.selected.as_deref(), Some("b"));
    assert!(!panel.accept(
        kind,
        Read::More,
        page("other", "changed", 1, 2, vec![summary("c", "Other")])
    ));
    assert!(!panel.accept(
        kind,
        Read::More,
        page("project", "first", 1, 2, vec![summary("c", "Other")])
    ));
    assert_eq!(
        panel.summaries.len(),
        2,
        "partial refresh retains last-good rows"
    );
    assert!(!panel.covered(kind));
    assert!(panel.accept(
        kind,
        Read::More,
        page("project", "changed", 1, 2, vec![summary("c", "Gamma")])
    ));
    assert!(panel.selected.is_none());
    assert_eq!(
        panel
            .summaries
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "c"]
    );
}

#[test]
fn a_changed_order_parks_retry_at_the_first_window() {
    let mut panel = panel();
    let kind = Kind::Summaries;
    assert!(panel.accept(
        kind,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    let (cancel, _) = CancelToken::new();
    panel.lanes[kind as usize].active = Some((1, cancel));
    panel
        .out
        .try_send(Completion {
            kind,
            read: Read::More,
            serial: 1,
            page: Err(DirectoryChanged.into()),
        })
        .unwrap();
    assert!(panel.poll());
    assert_eq!(panel.lanes[kind as usize].failed, Some(Read::Refresh));
    assert_eq!(panel.summaries.len(), 1);
}

#[test]
fn hide_cancels_reads_and_rejects_stale_completions() {
    let mut panel = panel();
    panel.visible = true;
    let (cancel, cancelled) = CancelToken::new();
    panel.lanes[Kind::Summaries as usize].active = Some((3, cancel));
    panel.show(false);
    assert!(cancelled.is_cancelled());
    let (cancel, _) = CancelToken::new();
    panel.lanes[Kind::Summaries as usize].active = Some((4, cancel));
    panel
        .out
        .try_send(Completion {
            kind: Kind::Summaries,
            read: Read::Refresh,
            serial: 3,
            page: Ok(page(
                "project",
                "old",
                0,
                1,
                vec![summary("other", "Stale")],
            )),
        })
        .unwrap();
    assert!(!panel.poll());
    assert!(panel.summaries.is_empty());
    assert!(panel.busy(Kind::Summaries));
}

#[test]
fn the_read_only_panel_exposes_the_search_status_and_selection() {
    use crate::missions::panel as view;
    use rune::{Env, Runtime};

    let mut state = panel();
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![summary("a", "Alpha")])
    ));
    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("missions-search").is_some());
    let (x, y) = rt.find("mission-row-a").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.0.selected.as_deref(), Some("a"));
    fn row(tree: &serde_json::Value) -> Option<&serde_json::Value> {
        if tree["key"] == "mission-row-a" {
            Some(tree)
        } else {
            tree["children"].as_array()?.iter().find_map(row)
        }
    }
    let tree = rt.accessibility_json();
    let row = row(&tree).unwrap();
    assert_eq!(row["name"], "Alpha");
    assert_eq!(row["description"], "In progress");
    let tree = tree.to_string();
    assert!(tree.contains("Search filters loaded missions only"));
    assert!(!tree.contains("No missions yet"));
    assert!(!tree.contains("No matching mission"));

    // Visual parity (MI9-MI13): no extra panel heading, Barre 1 = Create/Preferences/Refresh
    // on row 1, Barre 2 = 6 Solid buttons in exact order, selected row = 37px without duplicate
    // status pill.
    let elements = rt.elements();
    assert!(
        !elements
            .iter()
            .any(|el| el.role == "heading" && el.rect[1] < 60.0),
        "MI9: Missions header must not render an extra title heading"
    );
    let find_el = |key: &str| {
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
    };
    let create = find_el("missions-create");
    let prefs = find_el("missions-preferences");
    let refresh = find_el("missions-refresh");
    assert!(
        refresh.rect[2] <= 36.0 && refresh.rect[3] <= 36.0,
        "missions-refresh must be a compact icon button: {:?}",
        refresh.rect
    );
    assert!(
        create.rect[0] < prefs.rect[0] && prefs.rect[0] < refresh.rect[0],
        "MI10 Barre 1 order must be Create < Preferences < Refresh: create={:?} prefs={:?} refresh={:?}",
        create.rect,
        prefs.rect,
        refresh.rect
    );
    assert!(
        (create.rect[1] - refresh.rect[1]).abs() <= 1.0 && create.rect[1] <= 12.0,
        "MI9/MI10 Barre 1 must be the top row of the panel: create={:?} refresh={:?}",
        create.rect,
        refresh.rect
    );
    let bar2_keys = [
        "mission-control-primary",
        "mission-control-stop",
        "mission-toolbar-overview",
        "mission-toolbar-open-conversation",
        "mission-toolbar-delete",
        "mission-toolbar-more",
    ];
    let bar2: Vec<_> = bar2_keys.iter().map(|k| find_el(k)).collect();
    for pair in bar2.windows(2) {
        assert!(
            pair[0].rect[0] < pair[1].rect[0],
            "MI10 Barre 2 buttons must stay in exact Solid order: left={:?} right={:?}",
            pair[0].rect,
            pair[1].rect
        );
    }
    assert!(
        !elements
            .iter()
            .any(|el| el.key.as_deref() == Some("mission-toolbar-edit")),
        "MI10: Edit belongs in the overflow menu, not as a top-level Barre 2 button"
    );
    let container = find_el("mission-row-container-a");
    assert!(
        container.fill.a > 0.0,
        "selected mission row container must highlight the entire row: {:?}",
        container.fill
    );
    assert!(
        (container.rect[3] - 37.0).abs() <= 0.5,
        "MI13: mission row height must match Solid 37px, got {:?}",
        container.rect
    );
    assert!(
        !elements.iter().any(|el| el.role == "status"
            && el.rect[1] >= container.rect[1]
            && el.rect[1] < container.rect[1] + container.rect[3]),
        "MI11: selected mission row must not render a duplicate status pill"
    );

    // Refresh stays enabled even while a summaries read is in flight so coalesced refresh
    // can queue a trailing read and refresh detail/activity/calendars immediately.
    let (cancel, _cancelled) = CancelToken::new();
    rt.state.0.lanes[Kind::Summaries as usize].active = Some((1, cancel));
    rt.frame(0.04);
    assert!(rt.state.0.busy(Kind::Summaries));
    fn find_key<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_key(child, key))
        }
    }
    let busy_tree = rt.accessibility_json();
    let refresh_node = find_key(&busy_tree, "missions-refresh").expect("missions-refresh node");
    assert!(
        !refresh_node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled")),
        "missions-refresh must remain enabled while Kind::Summaries is busy: {refresh_node}"
    );
}

#[test]
fn mission_row_chevron_toggles_expansion_and_omits_settled_cleanups() {
    use crate::missions::panel as view;
    use rune::{Env, Runtime};

    let mut state = panel();
    let mut with_tasks = summary("a", "Alpha");
    with_tasks.task_count = Some(3);
    let mut leaf = summary("b", "Beta");
    leaf.task_count = Some(0);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![with_tasks, leaf])
    ));
    let settled = Cleanup {
        mission_id: "old".into(),
        deletion_id: "del-settled".into(),
        request_id: "req-1".into(),
        expected_revision: 1,
        delete_managed_sessions: true,
        objective: "Settled cleanup".into(),
        created_at: 1.0,
        removed: 2,
        retained: 0,
        pending: 0,
        reasons: vec![],
        document_pending: None,
    };
    let pending = Cleanup {
        mission_id: "cur".into(),
        deletion_id: "del-pending".into(),
        request_id: "req-2".into(),
        expected_revision: 2,
        delete_managed_sessions: true,
        objective: "Pending cleanup".into(),
        created_at: 2.0,
        removed: 1,
        retained: 0,
        pending: 1,
        reasons: vec![],
        document_pending: None,
    };
    assert!(state.accept(
        Kind::Cleanups,
        Read::Refresh,
        DirectoryPage {
            project_id: "project".into(),
            finish_high_water: None,
            window: Window {
                order: "cleanups".into(),
                offset: 0,
                end: 2,
                total: 2,
            },
            rows: DirectoryRows::Cleanups(vec![settled, pending]),
        }
    ));

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Non-leaf row exposes chevron; leaf row does not.
    assert!(rt.find("mission-row-expand-a").is_some());
    assert!(rt.find("mission-row-expand-b").is_none());
    // Settled cleanups stay out of the panel; pending cleanups stay visible.
    assert!(rt.find("mission-cleanup-old-del-settled").is_none());
    assert!(rt.find("mission-cleanup-cur-del-pending").is_some());

    // Clicking chevron expands and selects the mission; clicking again collapses it.
    let (x, y) = rt.find("mission-row-expand-a").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.0.selected.as_deref(), Some("a"));
    assert!(rt.state.0.is_mission_expanded("a"));

    let (x, y) = rt.find("mission-row-expand-a").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.04);
    assert!(!rt.state.0.is_mission_expanded("a"));
}

#[test]
fn mission_rows_distinguish_programmed_waiting_interrupted_and_hide_internal_control_fields() {
    use crate::missions::{
        Lifecycle, controls, detail::Snapshot, panel as view, task_rows::TaskRows,
    };
    use codenomad_client::missions::{ActorState, CalendarView, MapHeader, RunState};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::rc::Rc;

    let mut state = panel();
    let mut waiting_cal_mission = summary("m-sched", "Sync Rust");
    waiting_cal_mission.status = Status::Completed;
    waiting_cal_mission.task_count = Some(0);
    let mut paused_cal_mission = summary("m-paused", "Security");
    paused_cal_mission.status = Status::Completed;
    paused_cal_mission.task_count = Some(0);
    let mut interrupted = summary("m-int", "Backlog #10");
    interrupted.status = Status::Active;
    interrupted.run_state = Some(RunState::Running);
    interrupted.task_count = Some(4);
    let running = summary("m-run", "Active work");
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page(
            "project",
            "first",
            0,
            4,
            vec![
                waiting_cal_mission,
                paused_cal_mission,
                interrupted,
                running
            ]
        )
    ));
    let waiting_cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-sync",
        "title": "Sync Rust",
        "paused": false,
        "missionID": "m-sched",
        "mission": {"title": "Sync Rust", "objective": "Sync"},
        "last": {
            "at": 1700000000000u64,
            "launches": 14,
            "missionID": "m-sched",
            "outcome": "idle",
            "status": "completed",
            "history": []
        },
        "rules": [{
            "automationID": "aut-1",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1700000000000u64,
            "runCount": 1
        }]
    }))
    .unwrap();
    let paused_cal: CalendarView = serde_json::from_value(json!({
        "id": "cal-sec",
        "title": "Security",
        "paused": true,
        "missionID": "m-paused",
        "mission": {"title": "Security", "objective": "Audit"},
        "rules": [{
            "automationID": "aut-2",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1700000000000u64,
            "runCount": 1
        }]
    }))
    .unwrap();
    state.calendars.entries = vec![waiting_cal, paused_cal];
    state.fixture_row_activity(
        "m-int",
        0,
        RowActivity {
            has_permission: false,
            has_working: false,
            coordinator_state: Some(ActorState::IdleWithoutReport),
        },
    );

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Programmed missions with 0 tasks still expose chevrons because their schedule detail unfolds,
    // and there is no invented "Programming" section rendered below the mission list (MI12).
    assert!(rt.find("mission-row-expand-m-sched").is_some());
    assert!(rt.find("mission-row-expand-m-paused").is_some());
    assert!(
        rt.find("mission-calendars-section").is_none(),
        "MI12: no standalone Programming section may appear below the mission list"
    );

    // Selecting a programmed mission between runs surfaces Programming · Pause and Stop
    // programming permanently on Barre 2, and More actions (`…`) exposes Edit.
    let (sx, sy) = rt.find("mission-row-m-sched").unwrap();
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(0.02);
    fn find_key_tree<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_key_tree(child, key))
        }
    }
    fn is_disabled(node: &serde_json::Value) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled"))
    }
    let selected_tree = rt.accessibility_json();
    let primary_node =
        find_key_tree(&selected_tree, "mission-control-primary").expect("primary button");
    assert_eq!(primary_node["name"], "Scheduling · Pause");
    assert!(!is_disabled(primary_node));
    let stop_node = find_key_tree(&selected_tree, "mission-control-stop").expect("stop button");
    assert_eq!(stop_node["name"], "Stop scheduling permanently");
    assert!(!is_disabled(stop_node));

    // Clicking Stop programming opens the calendar delete confirmation.
    let (stx, sty) = rt.find("mission-control-stop").unwrap();
    rt.pointer_down(stx, sty);
    rt.pointer_up(stx, sty);
    rt.frame(0.02);
    assert!(rt.state.0.calendars.pending_delete().is_some());
    rt.state.0.calendars.cancel();

    // Clicking `…` opens the overflow menu with Request an update, Interrupt now, and Edit.
    let (mx, my) = rt.find("mission-toolbar-more").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let menu_tree = rt.accessibility_json();
    assert!(find_key_tree(&menu_tree, "mission-toolbar-more-menu").is_some());
    assert!(find_key_tree(&menu_tree, "mission-menu-request").is_some());
    assert!(find_key_tree(&menu_tree, "mission-menu-interrupt").is_some());
    assert!(find_key_tree(&menu_tree, "mission-menu-edit").is_some());

    // Escape dismisses the modal overflow menu and restores row accessibility.
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(!rt.state.0.overflow_menu_open);

    // Opening the calendar editor disables Barre 2 and closes when selecting another mission.
    rt.update(|s, _| s.0.open_calendar_editor("cal-sync"));
    rt.frame(0.02);
    let edit_tree = rt.accessibility_json();
    assert!(is_disabled(
        find_key_tree(&edit_tree, "mission-control-primary").unwrap()
    ));
    assert!(is_disabled(
        find_key_tree(&edit_tree, "missions-create").unwrap()
    ));
    rt.update(|s, _| s.0.select("m-paused"));
    assert!(rt.state.0.calendars.editor.is_none());

    // A calendar read failure still surfaces a visible alert in the panel.
    rt.update(|s, _| s.0.calendars.failed = true);
    rt.frame(0.02);
    let failed_tree = rt.accessibility_json();
    assert!(find_key_tree(&failed_tree, "mission-calendars-error").is_some());
    rt.update(|s, _| s.0.calendars.failed = false);
    rt.frame(0.02);

    fn find_key<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_key(child, key))
        }
    }
    let tree = rt.accessibility_json();
    let sched_desc = find_key(&tree, "mission-row-m-sched").unwrap()["description"]
        .as_str()
        .unwrap();
    assert!(
        sched_desc.starts_with("Waiting for scheduled run · "),
        "programmed waiting description: {sched_desc}"
    );
    assert_eq!(
        find_key(&tree, "mission-row-m-paused").unwrap()["description"],
        "Paused"
    );
    assert_eq!(
        find_key(&tree, "mission-row-m-int").unwrap()["description"],
        "Interrupted"
    );
    assert_eq!(
        find_key(&tree, "mission-row-m-run").unwrap()["description"],
        "In progress"
    );

    // Internal control_fields diagnostic labels stay out of the normal lifecycle controls view.
    let mut panel_with_control = panel();
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "m-int", "projectID": "project", "projectCanonical": "/fixture",
            "excerpt": "Backlog #10", "template": "custom", "status": "active",
            "coordinatorSessionId": "ses_fixture", "revision": 5, "createdAt": 1, "updatedAt": 1,
            "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""},
        "control": {"id": "op", "requestID": "req", "action": "pause", "expectedRevision": 4,
            "pending": 0, "receipts": 1, "unconfirmedReceipts": 0, "partialDescendants": 0}
    }))
    .unwrap();
    panel_with_control.detail.snapshot = Some(Snapshot {
        header,
        tasks: Rc::new(TaskRows::new(vec![])),
        reports: Default::default(),
        end: 0,
        attention_end: 0,
    });
    let owner = Lifecycle::default();
    let mut ctrl_rt = Runtime::new(
        (panel_with_control, owner),
        |s, _| crate::strings::with_locale("en", || controls(&s.0, &s.1, "occ", |_, _, _| {})),
        (360.0, 200.0),
        Env::new(true, 1.0),
    );
    ctrl_rt.frame(0.0);
    let ctrl_tree = ctrl_rt.accessibility_json().to_string();
    assert!(!ctrl_tree.contains("control.receipts"));
    assert!(!ctrl_tree.contains("control.pending"));
    assert!(!ctrl_tree.contains("Read recorded fields"));
}

#[test]
fn passive_row_activity_probe_marks_interrupted_before_selection_and_survives_selection_refresh() {
    use crate::files::test_http::Http;
    use crate::missions::{panel as view, view::mission_status_and_tone};
    use codenomad_client::missions::{RunState, content_digest};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let rt_io = tokio::runtime::Runtime::new().unwrap();
    rt_io.block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.workspace = "fixture".into();
        let woken = Arc::new(AtomicBool::new(false));
        let wake_flag = woken.clone();
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(move || wake_flag.store(true, Ordering::Relaxed)),
        );
        state.visible = true;
        state.supported = Some(true);

        let mut interrupted = summary("m-int", "Backlog #10");
        interrupted.status = Status::Active;
        interrupted.run_state = Some(RunState::Running);
        // The journal can advance between the summary and the exact activity read.
        interrupted.revision = 4;
        interrupted.task_count = Some(4);
        assert!(state.accept(
            Kind::Summaries,
            Read::Refresh,
            page("project", "first", 0, 1, vec![interrupted]),
        ));

        let mut tx = rune::Tx::default();
        // Arm and fire the passive row-activity probe without selecting `m-int`.
        state.refresh_when_due(0.30, &mut tx);
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("POST /api/workspaces/fixture/missions/panel-page "),
            "unexpected request: {}",
            req.header
        );
        assert_eq!(req.body["source"], "activity");
        assert_eq!(req.body["missionID"], "m-int");

        let obs = json!({
            "context": {
                "id": "m-int",
                "projectID": "project",
                "revision": 5,
                "status": "active",
                "coordinatorSessionId": "ses_fixture",
                "actors": [{
                    "sessionId": "ses_fixture",
                    "title": "Coordinator",
                    "location": {"directory": "/fixture"},
                    "reportOwed": true,
                    "callOpen": false
                }],
                "actorPage": {"order": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "offset": 0, "end": 1, "total": 1},
                "discardedEvents": 0,
                "controlUnavailable": false,
                "notificationUnavailable": false,
                "cleanupUnavailable": false
            },
            "coverage": "observed",
            "requests": {"state": "observed", "items": []},
            "activity": {
                "actors": [{"sessionId": "ses_fixture", "state": "idle-without-report"}],
                "family": {"state": "observed", "members": []}
            }
        })
        .to_string();
        let digest = content_digest(&format!("[{obs}]"));
        woken.store(false, Ordering::Relaxed);
        req.reply(
            200,
            json!({
                "available": true,
                "version": 1,
                "projectID": "project",
                "source": "activity",
                "missionID": "m-int",
                "revision": 5,
                "phase": "observed",
                "observedAt": 100,
                "discardedEvents": 0,
                "controlUnavailable": false,
                "notificationUnavailable": false,
                "cleanupUnavailable": false,
                "page": {
                    "digest": digest,
                    "total": 1,
                    "pieces": [{"index": 0, "offset": 0, "characters": obs.encode_utf16().count(), "text": obs}]
                }
            }),
        )
        .await;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while !woken.load(Ordering::Relaxed) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(state.poll(), "passive activity completion must wake and settle");

        fn find_key<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
            if tree["key"] == key {
                Some(tree)
            } else {
                tree["children"]
                    .as_array()?
                    .iter()
                    .find_map(|child| find_key(child, key))
            }
        }

        // Before selection: unselected row already shows Interrupted.
        let mut rt = Runtime::new(
            (state, TextEdit::new("")),
            |s, _| {
                crate::strings::with_locale("en", || {
                    view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
                })
            },
            (360.0, 600.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let before_tree = rt.accessibility_json();
        assert_eq!(
            find_key(&before_tree, "mission-row-m-int").unwrap()["description"],
            "Interrupted"
        );

        // Selecting the mission and running sync_row_activities must preserve Interrupted
        // while the selected mission's detail and observation reads are still in flight.
        rt.state.0.select("m-int");
        rt.state.0.sync_row_activities();
        rt.frame(0.05);
        let after_tree = rt.accessibility_json();
        assert_eq!(
            find_key(&after_tree, "mission-row-m-int").unwrap()["description"],
            "Interrupted"
        );
        crate::strings::with_locale("en", || {
            let (reader_label, reader_tone) = mission_status_and_tone(
                &rt.state.0,
                "m-int",
                Status::Active,
                Some(RunState::Running),
            );
            assert_eq!(reader_label, "Interrupted");
            assert_eq!(reader_tone, rune_theme_codenomad::missions::StatusTone::Paused);
        });
    });
}

#[test]
fn ba57_row_click_selects_without_expanding_and_chevron_alone_toggles_expansion() {
    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut first = summary("m-1", "First mission");
    first.task_count = Some(3);
    let mut second = summary("m-2", "Second mission");
    second.task_count = Some(2);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 2, vec![first, second]),
    ));

    // Selecting a mission row selects it without expanding its disclosure.
    state.select("m-2");
    assert_eq!(state.selected.as_deref(), Some("m-2"));
    assert!(
        !state.is_mission_expanded("m-2"),
        "BA57: clicking/selecting a mission row must not auto-expand it"
    );

    // Only toggling the chevron expands and collapses the mission.
    state.toggle_mission_expanded("m-2");
    assert!(
        state.is_mission_expanded("m-2"),
        "BA57: chevron toggle must expand the mission"
    );
    state.toggle_mission_expanded("m-2");
    assert!(
        !state.is_mission_expanded("m-2"),
        "BA57: second chevron toggle must collapse the mission"
    );
}

#[test]
fn ba92_and_ba57_single_selection_toolbar_handoff_no_scenario_chip_and_task_reader_parity() {
    use crate::missions::{
        detail::Snapshot, panel_body, reader_view_with_open, task_rows::TaskRows,
    };
    use codenomad_client::missions::{MapHeader, Report, Task, content_digest};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::rc::Rc;

    struct Harness {
        panel: Panel,
        fallback: TextEdit,
        opened_sessions: Vec<String>,
    }

    let mut state = panel();
    state.visible = true;
    state.supported = Some(true);
    let mut m1 = summary("msn-1", "Fiche 25 — Authentification");
    m1.task_count = Some(2);
    assert!(state.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", "first", 0, 1, vec![m1]),
    ));
    state.select("msn-1");
    state.toggle_mission_expanded("msn-1");

    let brief_digest = content_digest("Write complete specification.");
    let summary_digest = content_digest("Spec completed cleanly.");
    let evidence_digest = content_digest("[\"docs/spec.md\"]");
    let task_with_worker_json = json!({
        "id": "tsk-spec",
        "key": "spec",
        "title": "Rédiger la spécification",
        "role": "business-analyst",
        "status": "completed",
        "blockedBy": [],
        "order": 0,
        "createdAt": 1,
        "updatedAt": 2,
        "dependents": 1,
        "reportCount": 1,
        "outstandingExecution": false,
        "actorSessionId": "ses_worker_spec",
        "bodies": { "brief": { "characters": 29, "digest": brief_digest } },
        "report": {
            "id": "rep-spec",
            "taskKey": "spec",
            "sessionId": "ses_worker_spec",
            "outcome": "completed",
            "excerpt": "Spec completed cleanly.",
            "createdAt": 2
        }
    });
    let task_with_worker: Task = serde_json::from_value(task_with_worker_json.clone()).unwrap();
    let task_without_worker: Task = serde_json::from_value(json!({
        "id": "tsk-impl",
        "key": "impl",
        "title": "Implémenter la couche API",
        "role": "developer",
        "status": "ready",
        "blockedBy": ["spec"],
        "order": 1,
        "createdAt": 1,
        "updatedAt": 2,
        "dependents": 0,
        "reportCount": 0,
        "outstandingExecution": false
    }))
    .unwrap();
    let report: Report = serde_json::from_value(json!({
        "id": "rep-spec",
        "taskKey": "spec",
        "sessionId": "ses_worker_spec",
        "outcome": "completed",
        "excerpt": "Spec completed cleanly.",
        "createdAt": 2,
        "bodies": {
            "summary": { "characters": 23, "digest": summary_digest },
            "evidence": { "characters": 17, "digest": evidence_digest }
        }
    }))
    .unwrap();
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1, "id": "msn-1", "projectID": "project", "projectCanonical": "/fixture",
            "title": "Fiche 25 — Authentification", "excerpt": "Deliver auth",
            "template": "delivery", "status": "active", "coordinatorSessionId": "ses_fixture",
            "revision": 2, "createdAt": 1, "updatedAt": 2, "historyTruncated": false, "bodies": {}
        },
        "collections": {},
        "tasks": {
            "page": {"order": "", "offset": 0, "end": 2, "total": 2, "counts": {"completed": 1, "ready": 1}, "reports": 1},
            "pins": [], "reportPins": [], "version": ""
        }
    }))
    .unwrap();
    let mut reports = HashMap::new();
    reports.insert(report.id.clone(), report);
    state.detail.observe("msn-1", 2);
    state.detail.snapshot = Some(Snapshot {
        header,
        tasks: Rc::new(TaskRows::new(vec![task_with_worker, task_without_worker])),
        reports,
        end: 2,
        attention_end: 0,
    });
    state.observation.fixture_actor("ses_worker_spec");

    let harness = Harness {
        panel: state,
        fallback: TextEdit::new(""),
        opened_sessions: Vec::new(),
    };
    let mut rt = Runtime::new(
        harness,
        |s, _| {
            crate::strings::with_locale("en", || {
                let open_conv = Rc::new(|h: &mut Harness, session_id: String, _: &mut rune::Tx| {
                    h.opened_sessions.push(session_id);
                });
                let panel_el = panel_body(
                    &s.panel,
                    |h: &mut Harness| (Some(&mut h.panel), &mut h.fallback),
                    rune::el(),
                    Some(open_conv.clone()),
                    None,
                    false,
                    |_, _| {},
                );
                let reader_el = reader_view_with_open(
                    &s.panel,
                    |h: &mut Harness| Some(&mut h.panel),
                    Some(open_conv),
                    |h: &mut Harness, _| {
                        let _ = h.panel.close_reader();
                    },
                );
                if s.panel.visible {
                    rune::row().child(panel_el).child(reader_el)
                } else {
                    reader_el
                }
            })
        },
        (1100.0, 680.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    fn find_key<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            Some(tree)
        } else {
            tree["children"]
                .as_array()?
                .iter()
                .find_map(|child| find_key(child, key))
        }
    }
    fn is_disabled(node: &serde_json::Value) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled"))
    }

    // BA57: selected mission title stays regular weight (400) and no scenario chip row mounts.
    let initial_tree = rt.accessibility_json();
    let initial_dump = initial_tree.to_string();
    assert!(
        rt.find("mission-detail-playbook").is_none() && !initial_dump.contains("Product delivery"),
        "BA57: expanded one-time mission must omit scenario/playbook chip row"
    );
    let mission_title = rt
        .elements()
        .into_iter()
        .find(|el| el.text.as_deref() == Some("Fiche 25 — Authentification"))
        .expect("mission title text");
    assert_eq!(
        mission_title.text_style.as_ref().map(|f| f.weight),
        Some(400.0),
        "BA57: selected mission title must keep regular weight (400)"
    );

    // BA92: zero per-row controls, zero role chips, zero inline preview cards on tasks.
    assert!(rt.find("mission-task-eye-tsk-spec").is_none());
    assert!(rt.find("mission-task-open-tsk-spec").is_none());
    assert!(rt.find("mission-task-expand-tsk-spec").is_none());
    assert!(rt.find("mission-task-preview-tsk-spec").is_none());
    assert!(!initial_dump.contains("Business analyst"));
    assert!(!initial_dump.contains("Developer"));

    // Clicking a task selects ONLY the task (clearing mission row highlight) without opening reader.
    let (tx, ty) = rt
        .find("mission-task-select-tsk-spec")
        .expect("task select button");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.02);
    assert!(
        !rt.state.panel.has_reader(),
        "click alone must not open reader"
    );
    let mission_container = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-row-container-msn-1"))
        .expect("mission row container");
    let task_container = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-task-tsk-spec"))
        .expect("task row container");
    assert_eq!(
        mission_container.fill.a, 0.0,
        "BA92: mission row highlight must clear when a child task is selected"
    );
    assert!(
        task_container.fill.a > 0.0,
        "BA92: selected task row must hold the single tree highlight"
    );

    // Toolbar hands off to the selected task: Play/Stop/Delete/More disabled, Eye & Open enabled.
    let task_tree = rt.accessibility_json();
    assert!(is_disabled(
        find_key(&task_tree, "mission-control-primary").unwrap()
    ));
    assert!(is_disabled(
        find_key(&task_tree, "mission-control-stop").unwrap()
    ));
    assert!(!is_disabled(
        find_key(&task_tree, "mission-toolbar-overview").unwrap()
    ));
    let open_node = find_key(&task_tree, "mission-toolbar-open-conversation").unwrap();
    assert!(!is_disabled(open_node));
    assert!(is_disabled(
        find_key(&task_tree, "mission-toolbar-delete").unwrap()
    ));
    assert!(is_disabled(
        find_key(&task_tree, "mission-toolbar-more").unwrap()
    ));

    // Clicking Open conversation on the toolbar opens the task's owned worker conversation.
    let (ox, oy) = rt.find("mission-toolbar-open-conversation").unwrap();
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert_eq!(rt.state.opened_sessions, vec!["ses_worker_spec"]);

    // Clicking the single Eye button opens the Task Reader for the selected task.
    let (ex, ey) = rt.find("mission-toolbar-overview").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(rt.state.panel.reader.is_task_open("msn-1", "tsk-spec"));

    // Task Reader header has title + Open conversation + close, NO status pill, NO `key · role` subtitle.
    assert!(rt.find("mission-reader-open-conversation").is_some());
    assert!(rt.find("mission-reader-info").is_some());

    // Hiding the Missions panel while the Task Reader stays open must preserve observed actors
    // so the reader's Open conversation button stays mounted and clickable.
    let epoch_before_hide = rt.state.panel.navigation_epoch();
    rt.update(|h, _| h.panel.show(false));
    rt.frame(0.02);
    assert!(
        rt.state.panel.observation.includes_actor("ses_worker_spec"),
        "BA92: hiding panel while reader is open must keep observed actors alive"
    );
    let (rox, roy) = rt
        .find("mission-reader-open-conversation")
        .expect("BA92: reader Open conversation must remain mounted while panel is hidden");
    rt.pointer_down(rox, roy);
    rt.pointer_up(rox, roy);
    rt.frame(0.02);
    assert_eq!(
        rt.state.opened_sessions,
        vec!["ses_worker_spec", "ses_worker_spec"]
    );
    assert_eq!(rt.state.panel.navigation_epoch(), epoch_before_hide);
    rt.update(|h, _| h.panel.fixture_set_visible(true));
    rt.frame(0.02);
    let reader_elements = rt.elements();
    let reader_el = reader_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-reader"))
        .expect("mission reader");
    let reader_prefix = format!("{}/", reader_el.path);
    let outcome_el = reader_elements
        .iter()
        .find(|el| el.path.starts_with(&reader_prefix) && el.text.as_deref() == Some("Complete"))
        .expect("BA92: plain text outcome line in Task Reader");
    assert!(
        outcome_el.fill.a == 0.0 && outcome_el.radius == 0.0 && outcome_el.role != "status",
        "BA92: Task Reader must render outcome as plain text without a status badge pill: {outcome_el:?}"
    );
    assert!(
        !reader_elements.iter().any(|el| {
            el.path.starts_with(&reader_prefix)
                && el.role == "status"
                && el
                    .text
                    .as_deref()
                    .is_some_and(|s| s == "Complete" || s == "Completed")
        }),
        "BA92: Task Reader must not mount a status pill for task/report outcome"
    );
    assert!(
        !reader_elements.iter().any(|el| {
            el.path.starts_with(&reader_prefix)
                && el
                    .text
                    .as_deref()
                    .is_some_and(|s| s.contains("spec · Business analyst"))
        }),
        "BA92: Task Reader header must not render visible `key · role` subtitle"
    );
    // Collapsible Brief and Technical details disclosures are present, closed by default, and not full-width buttons.
    let brief_btn = reader_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-reader-toggle-task-brief"))
        .expect("brief disclosure");
    let tech_btn = reader_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-reader-toggle-task-technical"))
        .expect("technical details disclosure");
    assert!(
        brief_btn.rect[2] < 300.0 && tech_btn.rect[2] < 300.0,
        "BA92: Brief and Technical details disclosures must not be full-width buttons: brief={:?} tech={:?}",
        brief_btn.rect,
        tech_btn.rect
    );

    // Selecting the second task (no worker conversation) while the Eye is open follows the reader,
    // advances navigation_epoch (invalidating any in-flight conversation open), and disables Open conversation.
    let epoch_before_switch = rt.state.panel.navigation_epoch();
    let (t2x, t2y) = rt.find("mission-task-select-tsk-impl").unwrap();
    rt.pointer_down(t2x, t2y);
    rt.pointer_up(t2x, t2y);
    rt.frame(0.02);
    assert_ne!(rt.state.panel.navigation_epoch(), epoch_before_switch);
    assert!(rt.state.panel.reader.is_task_open("msn-1", "tsk-impl"));
    assert!(rt.find("mission-reader-open-conversation").is_none());
    let t2_tree = rt.accessibility_json();
    assert!(is_disabled(
        find_key(&t2_tree, "mission-toolbar-open-conversation").unwrap()
    ));

    // Clicking the mission row while the Eye is open returns selection and reader to mission overview.
    let (mx, my) = rt.find("mission-row-msn-1").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    assert!(rt.state.panel.selected_task.is_none());
    assert!(rt.state.panel.reader.is_overview_open("msn-1"));

    // Clicking the Eye again closes the reader.
    let (ex, ey) = rt.find("mission-toolbar-overview").unwrap();
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.02);
    assert!(!rt.state.panel.has_reader());

    // M2: when a selected task disappears from a complete snapshot, poll() clears selected_task
    // and returns the toolbar to mission controls instead of leaving it wedged in disabled task mode.
    rt.state.panel.select_task("msn-1", "tsk-impl", "impl");
    assert!(rt.state.panel.selected_task.is_some());
    if let Some(snap) = rt.state.panel.detail.snapshot.as_mut() {
        let remaining_task: Task = serde_json::from_value(task_with_worker_json).unwrap();
        snap.tasks = Rc::new(TaskRows::new(vec![remaining_task]));
        snap.header.tasks.page.total = 1;
        snap.header.tasks.page.end = 1;
    }
    assert!(
        rt.state.panel.poll(),
        "poll must report change when clearing a disappeared selected_task"
    );
    assert!(
        rt.state.panel.selected_task.is_none(),
        "disappeared selected_task must be cleared"
    );
    rt.frame(0.02);
    let restored_tree = rt.accessibility_json();
    assert!(
        !is_disabled(find_key(&restored_tree, "mission-toolbar-delete").unwrap()),
        "toolbar must return to mission controls after disappeared task selection clears"
    );
}
