use super::*;
use crate::files::test_http::Http;
use codenomad_client::missions::{ActorState, content_digest};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy)]
enum ServerMode {
    ServerRsUnknown,
    ObservedFamily,
}

#[derive(Clone, Copy)]
enum TaskProfile {
    None,
    LiveNativeAndWorker,
}

#[derive(Default)]
struct FixtureState {
    revisions: [u64; 6],
    requests: Vec<String>,
    direct_children: HashMap<String, Vec<String>>,
    worker_permissions: HashSet<String>,
}

fn page_value(rows: Vec<Value>) -> Value {
    let rows: Vec<_> = rows.into_iter().map(|value| value.to_string()).collect();
    let pieces: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(index, text)| {
            json!({
                "index": index,
                "offset": 0,
                "characters": text.encode_utf16().count(),
                "text": text,
            })
        })
        .collect();
    json!({
        "total": rows.len(),
        "digest": content_digest(&format!("[{}]", rows.join(","))),
        "pieces": pieces,
    })
}

fn mission_index(id: &str) -> usize {
    id.strip_prefix("m-").unwrap().parse().unwrap()
}

fn query_value(header: &str, key: &str) -> Option<String> {
    let path = header.split_whitespace().nth(1)?;
    let (_, query) = path.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then(|| {
            percent_encoding::percent_decode_str(v)
                .decode_utf8_lossy()
                .into_owned()
        })
    })
}

fn spawn_fixture(
    http: Http,
    mode: ServerMode,
    tasks: TaskProfile,
) -> (Arc<Mutex<FixtureState>>, tokio::task::JoinHandle<()>) {
    let shared = Arc::new(Mutex::new(FixtureState {
        revisions: [3; 6],
        ..FixtureState::default()
    }));
    let state = shared.clone();
    let handle = tokio::spawn(async move {
        let order = "a".repeat(43);
        let empty_collection = json!({
            "characters": 0,
            "digest": "0".repeat(43),
            "total": 0,
            "array": true,
        });
        loop {
            let request = http.accept().await;
            let path = request
                .header
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_owned();
            if path.starts_with("/api/workspaces/owned/missions/calendars") {
                state.lock().unwrap().requests.push("calendars".into());
                request.reply(200, json!({ "calendars": [] })).await;
                continue;
            }
            if path.starts_with("/workspaces/owned/instance/api/session/active") {
                state.lock().unwrap().requests.push("native:active".into());
                request.reply(200, json!({ "data": {} })).await;
                continue;
            }
            if path.starts_with("/workspaces/owned/instance/api/session?") {
                let parent = query_value(&request.header, "parentID").unwrap_or_default();
                let children = {
                    let mut guard = state.lock().unwrap();
                    guard.requests.push(format!("native:children:{parent}"));
                    guard
                        .direct_children
                        .get(&parent)
                        .cloned()
                        .unwrap_or_default()
                };
                let rows: Vec<_> = children
                    .into_iter()
                    .map(|id| json!({ "id": id, "parentID": parent, "projectID": "project" }))
                    .collect();
                request.reply(200, json!({ "data": rows })).await;
                continue;
            }
            if let Some(rest) = path.strip_prefix("/workspaces/owned/instance/api/session/") {
                if let Some(sid) = rest.strip_suffix("/permission") {
                    let has_perm = {
                        let mut guard = state.lock().unwrap();
                        guard.requests.push(format!("native:permission:{sid}"));
                        guard.worker_permissions.contains(sid)
                    };
                    let rows = if has_perm {
                        json!([{
                            "sessionID": sid,
                            "id": format!("perm_{sid}"),
                            "action": "bash",
                            "resources": [],
                            "metadata": {},
                        }])
                    } else {
                        json!([])
                    };
                    request.reply(200, json!({ "data": rows })).await;
                    continue;
                }
                if let Some(sid) = rest.strip_suffix("/form") {
                    state
                        .lock()
                        .unwrap()
                        .requests
                        .push(format!("native:form:{sid}"));
                    request.reply(200, json!({ "data": [] })).await;
                    continue;
                }
                if let Some((sid, _)) = rest.split_once("/message") {
                    state
                        .lock()
                        .unwrap()
                        .requests
                        .push(format!("native:message:{sid}"));
                    request.reply(200, json!({ "data": [] })).await;
                    continue;
                }
            }
            let source = request.body["source"].as_str().unwrap_or_else(|| {
                panic!("unexpected request: {} {}", request.header, request.body)
            });
            let mut response = json!({
                "available": true,
                "version": 1,
                "projectID": "project",
                "source": source,
                "discardedEvents": 0,
                "controlUnavailable": false,
                "notificationUnavailable": false,
                "cleanupUnavailable": false,
            });
            let revisions = state.lock().unwrap().revisions;
            let key = match source {
                "summaries" => {
                    if request.body["initial"].as_bool() == Some(true) {
                        response["finishHighWater"] = json!(0);
                    }
                    let task_count = match tasks {
                        TaskProfile::None => 0,
                        TaskProfile::LiveNativeAndWorker => 1,
                    };
                    let rows: Vec<_> = (0..6)
                        .map(|i| {
                            json!({
                                "id": format!("m-{i}"),
                                "title": format!("Mission {i}"),
                                "objective": "Synthetic profile",
                                "status": "active",
                                "runState": "running",
                                "coordinatorSessionId": format!("ses_coord_{i}"),
                                "actorCount": 1,
                                "taskCount": task_count,
                                "updatedAt": 1,
                                "revision": revisions[i],
                            })
                        })
                        .collect();
                    let summary_order = format!(
                        "{}{:02}",
                        "a".repeat(41),
                        revisions.iter().sum::<u64>() % 100
                    );
                    response["window"] = json!({
                        "order": summary_order,
                        "offset": 0,
                        "end": 6,
                        "total": 6,
                    });
                    response["page"] = page_value(rows);
                    "summaries".to_owned()
                }
                "cleanups" => {
                    response["window"] = json!({
                        "order": order,
                        "offset": 0,
                        "end": 0,
                        "total": 0,
                    });
                    response["page"] = page_value(vec![]);
                    "cleanups".to_owned()
                }
                "mission" => {
                    let id = request.body["missionID"].as_str().unwrap();
                    let i = mission_index(id);
                    let rev = revisions[i];
                    let total = match tasks {
                        TaskProfile::None => 0,
                        TaskProfile::LiveNativeAndWorker => 1,
                    };
                    let counts = if total == 1 {
                        json!({ "ready": 1 })
                    } else {
                        json!({})
                    };
                    let version = format!("{}{:02}", "b".repeat(41), rev % 100);
                    response["missionID"] = json!(id);
                    response["revision"] = json!(rev);
                    response["header"] = json!(true);
                    response["page"] = page_value(vec![json!({
                        "root": {
                            "version": 1,
                            "id": id,
                            "projectID": "project",
                            "projectCanonical": "/fixture",
                            "title": format!("Mission {i}"),
                            "excerpt": "Synthetic profile",
                            "template": "custom",
                            "status": "active",
                            "runState": "running",
                            "coordinatorSessionId": format!("ses_coord_{i}"),
                            "revision": rev,
                            "createdAt": 1,
                            "updatedAt": 1,
                            "historyTruncated": false,
                            "bodies": {},
                        },
                        "collections": {
                            "actors": empty_collection,
                            "history": empty_collection,
                            "reports": empty_collection,
                        },
                        "tasks": {
                            "page": {
                                "order": order,
                                "offset": 0,
                                "end": total,
                                "total": total,
                                "counts": counts,
                                "reports": 0,
                            },
                            "pins": [],
                            "reportPins": [],
                            "version": version,
                        },
                    })]);
                    format!("mission:{id}")
                }
                "tasks" => {
                    let id = request.body["task"]["missionID"].as_str().unwrap();
                    let i = mission_index(id);
                    let rev = revisions[i];
                    let mut task = json!({
                        "id": format!("tsk_{i}"),
                        "key": format!("task-{i}"),
                        "title": format!("Task {i}"),
                        "role": "specialist",
                        "status": "ready",
                        "blockedBy": [],
                        "order": 0,
                        "createdAt": 1,
                        "updatedAt": 1,
                        "dependents": 0,
                        "reportCount": 0,
                        "outstandingExecution": false,
                    });
                    if i > 0 {
                        task["actorSessionId"] = json!(format!("ses_worker_{i}"));
                    }
                    response["missionID"] = json!(id);
                    response["revision"] = json!(rev);
                    response["page"] = page_value(vec![json!({
                        "taskPage": {
                            "order": order,
                            "offset": 0,
                            "end": 1,
                            "total": 1,
                            "counts": { "ready": 1 },
                            "reports": 0,
                        },
                        "tasks": [task],
                        "reports": [],
                    })]);
                    format!("tasks:{id}")
                }
                "task-marks" => {
                    let id = request.body["missionID"].as_str().unwrap();
                    let i = mission_index(id);
                    let rev = revisions[i];
                    let mut row = json!({
                        "id": format!("tsk_{i}"),
                        "key": format!("task-{i}"),
                        "status": "ready",
                        "updatedAt": 1,
                    });
                    if i > 0 {
                        row["actorSessionId"] = json!(format!("ses_worker_{i}"));
                    }
                    response["missionID"] = json!(id);
                    response["revision"] = json!(rev);
                    response["taskMarksThrough"] = json!(1);
                    response["window"] = json!({
                        "order": order,
                        "offset": 0,
                        "end": 1,
                        "total": 1,
                    });
                    response["page"] = page_value(vec![row]);
                    format!("task-marks:{id}")
                }
                "activity" => {
                    let id = request.body["missionID"].as_str().unwrap();
                    let i = mission_index(id);
                    let rev = revisions[i];
                    let coord = format!("ses_coord_{i}");
                    let (coverage, req_state, actors, family_state) = match mode {
                        ServerMode::ServerRsUnknown => ("unknown", "unknown", json!([]), "unknown"),
                        ServerMode::ObservedFamily => (
                            "observed",
                            "observed",
                            json!([{ "sessionId": coord, "state": "running" }]),
                            "observed",
                        ),
                    };
                    response["missionID"] = json!(id);
                    response["revision"] = json!(rev);
                    response["phase"] = json!("observed");
                    response["observedAt"] = json!(rev * 10);
                    response["page"] = page_value(vec![json!({
                        "context": {
                            "id": id,
                            "projectID": "project",
                            "revision": rev,
                            "status": "active",
                            "runState": "running",
                            "coordinatorSessionId": coord,
                            "actors": [{
                                "sessionId": coord,
                                "title": "Coordinator",
                                "location": { "directory": "/fixture" },
                                "reportOwed": false,
                                "callOpen": false,
                            }],
                            "actorPage": {
                                "order": order,
                                "offset": 0,
                                "end": 1,
                                "total": 1,
                            },
                            "discardedEvents": 0,
                            "controlUnavailable": false,
                            "notificationUnavailable": false,
                            "cleanupUnavailable": false,
                        },
                        "coverage": coverage,
                        "requests": { "state": req_state, "items": [] },
                        "activity": {
                            "actors": actors,
                            "family": { "state": family_state, "members": [] },
                        },
                    })]);
                    format!("activity:{id}")
                }
                _ => panic!("unexpected Mission selector: {}", request.body),
            };
            state.lock().unwrap().requests.push(key);
            request.reply(200, response).await;
        }
    });
    (shared, handle)
}

async fn settle_panel(
    panel: &mut Panel,
    clock: &mut f64,
    ready: impl Fn(&Panel) -> bool,
    shared: &Arc<Mutex<FixtureState>>,
) {
    let mut tx = rune::Tx::default();
    let started = tokio::time::Instant::now();
    loop {
        panel.poll();
        panel.refresh_when_due(*clock, &mut tx);
        panel.poll();
        if ready(panel) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "timed out waiting for panel to settle; requests={:?}",
            shared.lock().unwrap().requests
        );
        *clock += 0.05;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn initial_settled(panel: &Panel, with_tasks: bool) -> bool {
    let expected_rows = if with_tasks { 6 } else { 5 };
    panel.summaries.len() == 6
        && panel
            .detail
            .snapshot
            .as_ref()
            .is_some_and(|s| s.header.root.id == "m-0")
        && panel.observation.has_current_page()
        && !panel.busy(Kind::Summaries)
        && !panel.busy(Kind::Cleanups)
        && !panel.calendars.busy_read()
        && panel.row_activity_flights.is_empty()
        && panel.row_chevron_flights.is_empty()
        && panel.row_activities.len() >= expected_rows
        && (1..6).all(|i| {
            panel
                .row_activities
                .get(&format!("m-{i}"))
                .is_some_and(|(rev, epoch, obs)| {
                    *rev == 3
                        && *epoch == panel.row_activity_epoch
                        && obs.flag_observed
                        && (!with_tasks || obs.marks.is_some())
                })
        })
        && (!with_tasks
            || panel
                .row_activities
                .get("m-0")
                .is_some_and(|(rev, epoch, obs)| {
                    *rev == 3 && *epoch == panel.row_activity_epoch && obs.marks.is_some()
                }))
}

fn take_requests(shared: &Arc<Mutex<FixtureState>>) -> Vec<String> {
    std::mem::take(&mut shared.lock().unwrap().requests)
}

#[test]
fn phase_1_server_rs_unknown_ignores_ordinary_sessions_without_tasks() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (shared, server) = spawn_fixture(http, ServerMode::ServerRsUnknown, TaskProfile::None);
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        state.supported = Some(true);
        state.selected = Some("m-0".into());
        state.show(true);

        let mut clock = 0.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| initial_settled(p, false),
            &shared,
        )
        .await;
        let _initial = take_requests(&shared);

        // 10 ordinary conversations emit activity & idle-marker transitions.
        let mut ordinary_states = HashMap::new();
        for i in 0..10 {
            let sid = format!("ses_ord_{i}");
            ordinary_states.insert(sid.clone(), ActorState::Running);
            assert!(
                !state.session_activity(ordinary_states.clone()),
                "ordinary session {sid} must not request a Missions redraw"
            );
            state.activity_changed(clock + 0.1 * i as f64, Some(&sid));
        }
        clock += 10.0;
        let mut tx = rune::Tx::default();
        state.refresh_when_due(clock, &mut tx);
        tokio::time::sleep(Duration::from_millis(60)).await;
        state.poll();

        let requests = take_requests(&shared);
        eprintln!(
            "synthetic[phase1-server-rs-unknown-0tasks]: ordinary_sessions=10 http_requests={}",
            requests.len()
        );
        assert_eq!(requests, Vec::<String>::new());
        server.abort();
    });
}

#[test]
fn phase_1_server_rs_unknown_with_live_tasks_filters_foreign_and_keeps_positive_controls() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (shared, server) = spawn_fixture(
            http,
            ServerMode::ServerRsUnknown,
            TaskProfile::LiveNativeAndWorker,
        );
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        state.supported = Some(true);
        state.selected = Some("m-0".into());
        state.show(true);

        let mut clock = 0.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| initial_settled(p, true),
            &shared,
        )
        .await;
        let _initial = take_requests(&shared);

        // Foreign activity from 10 ordinary conversations must trigger 0 HTTP requests.
        for i in 0..10 {
            let sid = format!("ses_ord_{i}");
            assert!(!state.session_activity(HashMap::from([(sid.clone(), ActorState::Running)])));
            state.activity_changed(clock + 0.1 * i as f64, Some(&sid));
        }
        clock += 10.0;
        let mut tx = rune::Tx::default();
        state.refresh_when_due(clock, &mut tx);
        tokio::time::sleep(Duration::from_millis(60)).await;
        state.poll();
        let foreign_requests = take_requests(&shared);
        eprintln!(
            "synthetic[phase1-server-rs-unknown-1task]: ordinary_sessions=10 http_requests={}",
            foreign_requests.len()
        );
        assert_eq!(foreign_requests, Vec::<String>::new());

        // Positive control 1: child session.created with parentID == ses_coord_0 re-probes m-0 only.
        shared
            .lock()
            .unwrap()
            .direct_children
            .insert("ses_coord_0".into(), vec!["ses_child_0".into()]);
        clock += 6.0;
        state.activity_changed(clock, Some("ses_coord_0"));
        clock += 2.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| {
                p.row_activity_flights.is_empty()
                    && p.row_chevron_flights.is_empty()
                    && p.row_activities
                        .get("m-0")
                        .is_some_and(|(_, _, row)| row.has_known_session("ses_child_0"))
            },
            &shared,
        )
        .await;
        let child_requests = take_requests(&shared);
        assert!(
            child_requests
                .iter()
                .any(|req| req == "native:children:ses_coord_0"),
            "child creation under coord_0 must re-probe native children: {child_requests:?}"
        );
        assert!(
            !child_requests.iter().any(|req| {
                (1..6).any(|i| {
                    req.contains(&format!("m-{i}")) || req.contains(&format!("worker_{i}"))
                })
            }),
            "child creation under coord_0 must not probe m-1..m-5: {child_requests:?}"
        );

        // Positive control 2: permission.asked on worker ses_worker_1 re-probes m-1 and surfaces badge.
        shared
            .lock()
            .unwrap()
            .worker_permissions
            .insert("ses_worker_1".into());
        clock += 6.0;
        state.activity_changed(clock, Some("ses_worker_1"));
        clock += 2.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| {
                p.row_activity_flights.is_empty()
                    && p.row_chevron_flights.is_empty()
                    && p.child_activity(&p.summaries[1]) == Some(SessionBadgeKind::Permission)
            },
            &shared,
        )
        .await;
        let worker_requests = take_requests(&shared);
        assert!(
            worker_requests
                .iter()
                .any(|req| req == "native:permission:ses_worker_1"),
            "permission.asked on ses_worker_1 must re-probe m-1 worker: {worker_requests:?}"
        );
        assert!(
            !worker_requests.iter().any(|req| {
                [0, 2, 3, 4, 5]
                    .iter()
                    .any(|i| req.contains(&format!("m-{i}")))
            }),
            "worker permission on m-1 must not probe other missions: {worker_requests:?}"
        );
        server.abort();
    });
}

#[test]
fn phase_1b_observed_family_ignores_foreign_and_root_creations_while_revalidating_coord() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (shared, server) = spawn_fixture(http, ServerMode::ObservedFamily, TaskProfile::None);
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        state.supported = Some(true);
        state.selected = Some("m-0".into());
        state.show(true);

        let mut clock = 0.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| initial_settled(p, false),
            &shared,
        )
        .await;
        let _initial = take_requests(&shared);

        for i in 0..10 {
            state.activity_changed(clock + 0.1 * i as f64, Some(&format!("ses_ord_{i}")));
        }
        clock += 10.0;
        let mut tx = rune::Tx::default();
        state.refresh_when_due(clock, &mut tx);
        tokio::time::sleep(Duration::from_millis(60)).await;
        state.poll();
        let foreign_requests = take_requests(&shared);
        eprintln!(
            "synthetic[phase1b-observed-family]: ordinary_sessions=10 http_requests={}",
            foreign_requests.len()
        );
        assert_eq!(foreign_requests, Vec::<String>::new());

        // Positive control: child creation targeting ses_coord_0 revalidates m-0 observation only.
        clock += 6.0;
        state.activity_changed(clock, Some("ses_coord_0"));
        clock += 6.0;
        settle_panel(
            &mut state,
            &mut clock,
            |_| !shared.lock().unwrap().requests.is_empty(),
            &shared,
        )
        .await;
        tokio::time::sleep(Duration::from_millis(40)).await;
        state.poll();
        let coord_requests = take_requests(&shared);
        assert_eq!(coord_requests, vec!["activity:m-0".to_string()]);
        server.abort();
    });
}

#[test]
fn phase_2_mission_changed_targets_only_changed_row_and_keeps_selected_positive_control() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (shared, server) = spawn_fixture(http, ServerMode::ServerRsUnknown, TaskProfile::None);
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        state.supported = Some(true);
        state.selected = Some("m-0".into());
        state.show(true);

        let mut clock = 0.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| initial_settled(p, false),
            &shared,
        )
        .await;
        let _initial = take_requests(&shared);

        // Phase 2: MissionChanged on m-2 != m-0 refreshes summaries, calendars, and only m-2's row probe.
        shared.lock().unwrap().revisions[2] = 4;
        clock += 2.0;
        state.invalidate(Some(("m-2", 4)), clock);
        clock += 2.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| {
                !p.busy(Kind::Summaries)
                    && !p.calendars.busy_read()
                    && p.row_activity_flights.is_empty()
                    && p.row_activities
                        .get("m-2")
                        .is_some_and(|(rev, _, _)| *rev == 4)
            },
            &shared,
        )
        .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        state.poll();
        let mut phase2 = take_requests(&shared);
        phase2.sort();
        eprintln!(
            "synthetic[phase2-mission-changed-m2]: http_requests={} ({phase2:?})",
            phase2.len()
        );
        assert_eq!(
            phase2,
            vec![
                "activity:m-2".to_string(),
                "calendars".to_string(),
                "summaries".to_string(),
            ]
        );

        // Positive control: MissionChanged on selected m-0 refreshes m-0 detail + observation,
        // without re-probing m-1..m-5.
        shared.lock().unwrap().revisions[0] = 4;
        clock += 2.0;
        state.invalidate(Some(("m-0", 4)), clock);
        clock += 2.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| {
                !p.busy(Kind::Summaries)
                    && !p.calendars.busy_read()
                    && p.detail
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.header.root.revision == 4)
                    && p.observation.revision() == Some(4)
            },
            &shared,
        )
        .await;
        let mut tx = rune::Tx::default();
        clock += 1.0;
        state.refresh_when_due(clock, &mut tx);
        tokio::time::sleep(Duration::from_millis(50)).await;
        state.poll();
        let mut selected_change = take_requests(&shared);
        selected_change.sort();
        assert_eq!(
            selected_change,
            vec![
                "activity:m-0".to_string(),
                "calendars".to_string(),
                "mission:m-0".to_string(),
                "summaries".to_string(),
            ]
        );
        server.abort();
    });
}

#[test]
fn phase_3_hidden_panel_with_open_reader_ignores_foreign_mission_and_ordinary_sessions() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (shared, server) = spawn_fixture(http, ServerMode::ServerRsUnknown, TaskProfile::None);
        let mut state = Panel::new(
            backend,
            Some("project".into()),
            Reads::default(),
            Arc::new(|| {}),
        );
        state.supported = Some(true);
        state.selected = Some("m-0".into());
        state.show(true);

        let mut clock = 0.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| initial_settled(p, false),
            &shared,
        )
        .await;
        assert!(state.toggle_overview("m-0"));
        state.show(false);
        assert!(state.has_reader());
        let _initial = take_requests(&shared);

        // Phase 3: foreign MissionChanged(m-2) and ordinary ses_ord_0 produce 0 HTTP requests and 0 redraws.
        shared.lock().unwrap().revisions[2] = 4;
        clock += 2.0;
        state.invalidate(Some(("m-2", 4)), clock);
        state.activity_changed(clock, Some("ses_ord_0"));
        assert!(!state.session_activity(HashMap::from([
            ("ses_ord_0".into(), ActorState::Running),
            ("ses_coord_2".into(), ActorState::Running),
        ])));
        clock += 10.0;
        let mut tx = rune::Tx::default();
        state.refresh_when_due(clock, &mut tx);
        tokio::time::sleep(Duration::from_millis(60)).await;
        state.poll();

        let hidden_requests = take_requests(&shared);
        eprintln!(
            "synthetic[phase3-hidden-reader-m0]: foreign_mission+ordinary_session http_requests={}",
            hidden_requests.len()
        );
        assert_eq!(hidden_requests, Vec::<String>::new());

        // Positive controls: reader target coordinator activity requests a redraw, and
        // MissionChanged on m-0 refreshes only m-0 detail + observation.
        assert!(
            state.session_activity(HashMap::from([
                ("ses_coord_0".into(), ActorState::Running,)
            ]))
        );
        shared.lock().unwrap().revisions[0] = 4;
        clock += 2.0;
        state.invalidate(Some(("m-0", 4)), clock);
        clock += 2.0;
        settle_panel(
            &mut state,
            &mut clock,
            |p| {
                p.detail
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.header.root.revision == 4)
                    && p.observation.revision() == Some(4)
            },
            &shared,
        )
        .await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        state.poll();
        let mut reader_refresh = take_requests(&shared);
        reader_refresh.sort();
        assert_eq!(
            reader_refresh,
            vec!["activity:m-0".to_string(), "mission:m-0".to_string()]
        );
        server.abort();
    });
}
