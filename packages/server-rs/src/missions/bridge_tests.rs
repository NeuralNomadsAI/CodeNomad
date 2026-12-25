use super::*;
use crate::{Workspace, auth, files, opencode, settings, shared::panic_guard::Lock};
use axum::http::Method;
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

// Only loopback fixtures: real Mission HTTP handlers, recorded engine requests, scripted replies.
async fn listen(router: Router) -> SocketAddr {
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
    address
}

struct Bridge {
    root: PathBuf,
    url: String,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Bridge {
    async fn new(doc: Value) -> Self {
        Self::fixture(doc, false).await
    }

    async fn fixture(doc: Value, admit_start: bool) -> Self {
        Self::with_readback(doc, admit_start, |_| {}).await
    }

    async fn with_readback(doc: Value, admit_start: bool, readback: fn(&mut Value)) -> Self {
        Self::with_control(doc, admit_start, move |method, mission| {
            if method == "document" {
                readback(mission);
            }
        })
        .await
    }

    async fn with_control(
        doc: Value,
        admit_start: bool,
        after_control: impl Fn(&str, &mut Value) + Clone + Send + Sync + 'static,
    ) -> Self {
        Self::with_inventory(doc, vec![], admit_start, after_control).await
    }

    async fn with_inventory(
        mut doc: Value,
        mut peers: Vec<Value>,
        admit_start: bool,
        after_control: impl Fn(&str, &mut Value) + Clone + Send + Sync + 'static,
    ) -> Self {
        let id = Uuid::new_v4();
        let root = dunce::canonicalize(".").unwrap().join(format!("trial-missions-{id}"));
        std::fs::create_dir(&root).unwrap();
        doc["projectCanonical"] = json!(root);
        for peer in &mut peers {
            peer["projectCanonical"] = json!(root);
        }
        let location = json!({"directory":root, "project":{"id":"proj_1","canonical":root}});
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = calls.clone();
        let engine = move |method: &str, input: Value| {
            let body = json!({ "input": input });
            let mut log = recorded.lock().unwrap();
            log.push((method.to_owned(), body["input"].clone()));
            let mut mission = doc.clone();
            if let Some((_, input)) = log.iter().find(|(op, input)| {
                op == "control"
                    && (matches!(input["action"].as_str(), Some("stop" | "pause"))
                        || admit_start && input["action"] == "start")
            }) {
                mission["status"] = json!(match input["action"].as_str() {
                    Some("stop") => "stopped",
                    Some("pause") => "paused",
                    _ => "running",
                });
                mission["revision"] = json!(5);
                if input["graceful"] == true {
                    mission["gracefulPause"] = json!(true);
                }
            }
            if log.iter().any(|(op, _)| op == "control") {
                after_control(method, &mut mission);
            }
            let after_unschedule = log.iter().any(|(op, input)| op == "update" && input["schedules"] == json!([]));
            if after_unschedule {
                mission["schedules"] = json!([]);
                mission["revision"] = json!(5);
            }
            let output = match method {
                "document" => json!({"mission":mission}),
                "update" => mission.clone(),
                "summaries" => json!({"missions": peers.iter().chain([&mission]).collect::<Vec<_>>()}),
                "inventory" => {
                    let calendars = match body["input"]["view"].as_str() {
                        Some("calendars") => true,
                        Some("summaries") => false,
                        view => panic!("unexpected view {view:?}"),
                    };
                    let offset = body["input"]["offset"].as_u64().unwrap() as usize;
                    assert!(!calendars || offset == 0);
                    let rows: Vec<_> = peers
                        .iter()
                        .chain([&mission])
                        .filter(|doc| !calendars || is_active_calendar_doc(doc))
                        .filter(|doc| body["input"].get("missionID").is_none_or(|id| id == &doc["id"]))
                        .collect();
                    let page: Vec<_> = rows.iter().skip(offset).take(50).collect();
                    json!({"order":"a".repeat(43), "total":rows.len(), "missions":page})
                }
                "delete" => json!({"affectedIDs":["msn_root"]}),
                "control" => json!({"affectedIDs":["msn_root"], "mission":mission}),
                "create" => {
                    mission["id"] = json!(format!("msn_{}", log.len()));
                    mission
                }
                _ => panic!("unexpected RPC {method}"),
            };
            let response = match body["input"]["missionID"].as_str() {
                _ if after_unschedule && method == "control" && body["input"]["expectedRevision"] == 5 => (
                    // A concurrent Start advanced the Mission to revision 6 after the rules were removed.
                    Status::OK,
                    json!({"error":{"type":"mission.error","message":"Changed","data":{"code":"revision-conflict"}}}),
                ),
                Some("msn_absent") => (
                    Status::OK,
                    json!({"error":{
                        "type":"mission.error", "message":"Missing Mission", "data":{"code":"not-found"}
                    }}),
                ),
                Some("msn_unavailable") => (Status::NOT_FOUND, json!({"message":"Route unavailable"})),
                _ => (Status::OK, json!({"output":output})),
            };
            response
        };
        let addr = listen(Router::new().route("/api/location", get(move || async move { Json(location) }))).await;
        let auth = auth::Auth::new(auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings =
            settings::Settings::new(settings::document::Location::resolve(root.join("config.yaml").to_str().unwrap()));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let mut app = App::new(
            auth,
            0,
            root.clone(),
            root.clone(),
            false,
            settings,
            Value::Null,
            opencode::Native::test_connection(addr),
            PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        );
        app.mission_reads = true;
        let record = Arc::new(Lock::new(codenomad_missions::Store::in_memory().unwrap()));
        assert!(app.missions.set(record).is_ok());
        assert!(app.mission_script.set(Box::new(engine)).is_ok());
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id,
            path: root.clone(),
            location: json!({"directory":root}),
            status: "ready",
            name: None,
            request_id: None,
            temporary: None,
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: "1".into(),
            updated_at: "1".into(),
        });
        let http = listen(crate::missions::routes().with_state(Arc::new(app))).await;
        Self { root, url: format!("http://{http}/api/workspaces/{id}/missions"), calls }
    }

    async fn send(&self, method: Method, suffix: &str, body: Value) -> (Status, Value) {
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build().unwrap();
        let request = client.request(method, format!("{}{suffix}", self.url));
        let request = if body.is_null() { request } else { request.json(&body) };
        let reply = request.send().await.unwrap();
        (reply.status(), reply.json().await.unwrap())
    }
}

#[path = "bridge_review_tests.rs"]
mod review;

#[tokio::test]
async fn stale_delete_cannot_remove_a_newer_mission_tree() {
    let mut doc = parent_doc();
    doc["status"] = json!("stopped");
    let bridge = Bridge::new(doc).await;
    let (status, body) = bridge
        .send(
            Method::DELETE,
            "/msn_root",
            json!({
                "requestId":"req-delete", "expectedRevision":3, "deleteManagedSessions":true
            }),
        )
        .await;
    let calls = bridge.calls.lock().unwrap();
    assert_eq!(status, Status::CONFLICT, "stored revision 4, response {body}, RPC {calls:?}");
    assert_eq!(body["code"], "revision-conflict");
    assert!(!calls.iter().any(|(method, _)| method == "delete"));
}

#[tokio::test]
async fn deleting_managed_tasks_keeps_coordinator_sessions() {
    let bridge = Bridge::new(parent_doc()).await;
    let (status, body) = bridge
        .send(
            Method::DELETE,
            "/msn_root",
            json!({
                "requestId":"req-delete", "expectedRevision":4, "deleteManagedSessions":true
            }),
        )
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["deleted"], true);
    let calls = bridge.calls.lock().unwrap();
    let (_, input) = calls.iter().find(|(method, _)| method == "delete").unwrap();
    assert_eq!(input["expectedRevision"], 4);
    assert_eq!(input["deleteManagedSessions"], true);
    assert_eq!(input["deleteSessions"], false);
}

#[tokio::test]
async fn summaries_hold_every_mission_once_and_in_order() {
    let ids: Vec<_> = (0..120).map(|index| format!("msn_{index}")).chain(["msn_root".into()]).collect();
    let peers = ids[..120].iter().map(|id| {
        let mut peer = parent_doc();
        peer["id"] = json!(id);
        peer
    });
    let bridge = Bridge::with_inventory(parent_doc(), peers.collect(), false, |_, _| {}).await;
    let (status, body) = bridge.send(Method::GET, "/v3/summaries", Value::Null).await;
    assert_eq!(status, Status::OK, "{body}");
    let read: Vec<_> = body["missions"].as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap()).collect();
    assert_eq!(read, ids);
}

#[tokio::test]
async fn repeated_creation_request_identifies_one_mission() {
    let bridge = Bridge::new(parent_doc()).await;
    let request = json!({"objective":"Build tree navigation","requestId":"req-once","template":"custom"});
    let (status, first) = bridge.send(Method::POST, "", request.clone()).await;
    assert_eq!(status, Status::OK);
    let (status, second) = bridge.send(Method::POST, "", request).await;
    assert_eq!(status, Status::OK);
    assert_eq!(second["missionID"], first["missionID"], "RPC {:?}", bridge.calls.lock().unwrap());
    assert_eq!(second["acknowledgement"], "replayed");
    let (status, body) = bridge.send(Method::POST, "", json!({"objective":"Other","requestId":"req-once"})).await;
    assert_eq!(status, Status::CONFLICT);
    assert_eq!(body["code"], "request-conflict");
    assert_eq!(bridge.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn simultaneous_creations_share_one_dispatch() {
    let bridge = Bridge::new(parent_doc()).await;
    let request = json!({"objective":"Build tree navigation","requestId":"req-once"});
    let (first, second) =
        tokio::join!(bridge.send(Method::POST, "", request.clone()), bridge.send(Method::POST, "", request));
    assert_eq!((first.0, second.0), (Status::OK, Status::OK));
    assert_eq!(first.1["missionID"], second.1["missionID"]);
    assert_eq!(bridge.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn stop_can_be_confirmed_by_rereading_the_map_after_a_lost_reply() {
    let bridge = Bridge::new(parent_doc()).await;
    let (status, ack) = bridge
        .send(
            Method::POST,
            "/msn_root/control",
            json!({
                "requestId":"req-stop", "expectedRevision":4, "action":"stop"
            }),
        )
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(ack["mission"]["control"]["completedRevision"], 5);
    let (status, page) = bridge
        .send(
            Method::POST,
            "/panel-page",
            json!({
                "source":"mission", "missionID":"msn_root", "header":true
            }),
        )
        .await;
    assert_eq!(status, Status::OK);
    let header: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(header["root"]["status"], "stopped");
    assert_eq!(header["root"]["revision"], 5);
    assert_eq!(header["control"]["requestID"], "req-stop", "receipt: {}", header["control"]);
    assert_eq!(
        header["control"],
        json!({
            "id":"req-stop", "requestID":"req-stop", "action":"stop", "expectedRevision":4,
            "completedRevision":5, "pending":0, "receipts":0, "unconfirmedReceipts":0, "partialDescendants":0,
        })
    );
    let (status, map) = bridge.send(Method::GET, "/v3/msn_root/map", Value::Null).await;
    assert_eq!(status, Status::OK, "{map}");
    assert_eq!(map["mission"]["control"], header["control"]);
}

#[tokio::test]
async fn graceful_pause_must_not_dispatch_an_immediate_interrupt() {
    let bridge = Bridge::new(parent_doc()).await;
    let (status, reply) = bridge
        .send(
            Method::POST,
            "/msn_root/control",
            json!({
                "requestId":"req-pause", "expectedRevision":4, "action":"pause", "graceful":true
            }),
        )
        .await;
    let calls = bridge.calls.lock().unwrap();
    assert_eq!(status, Status::OK);
    assert_eq!(calls.last().unwrap().1["expectedRevision"], 4);
    assert_eq!(calls.last().unwrap().1["graceful"], true);
    assert!(
        !calls.iter().any(|(op, input)| op == "control" && input["action"] == "pause" && input["graceful"] != true),
        "RPC {calls:?}, HTTP {status}, claimed graceful: {}",
        reply["mission"]["control"]["graceful"]
    );
}

#[tokio::test]
async fn calendar_first_graceful_pause_confirms_only_the_witnessed_transition() {
    let mut doc = parent_doc();
    doc["schedules"] = child_draft_doc()["schedules"].take();
    let bridge = Bridge::new(doc).await;
    let (status, _) = bridge.send(Method::POST, "/calendars/msn_root/pause", json!({})).await;
    assert_eq!(status, Status::OK);
    for (revision, expected) in [(3, Status::CONFLICT), (4, Status::OK)] {
        let (status, _) = bridge
            .send(
                Method::POST,
                "/msn_root/control",
                json!({
                    "requestId":"req-pause", "expectedRevision":revision, "action":"pause", "graceful":true
                }),
            )
            .await;
        assert_eq!(status, expected);
    }
    let calls = bridge.calls.lock().unwrap();
    let controls: Vec<_> = calls.iter().filter(|(method, _)| method == "control").collect();
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].1["graceful"], true);
}

#[tokio::test]
async fn failed_coordinator_recovery_does_not_confirm_a_noop_resume() {
    let mut doc = parent_doc();
    doc["status"] = json!("failed");
    let bridge = Bridge::new(doc).await;
    let (status, body) = bridge
        .send(
            Method::POST,
            "/msn_root/recover",
            json!({
                "expectedRevision":4,"target":"coordinator"
            }),
        )
        .await;
    assert!(
        !status.is_success() || body["admitted"] == true && body["mission"]["status"] == "active",
        "recovery returned {status} {body}, RPC {:?}",
        bridge.calls.lock().unwrap()
    );
    assert!(!status.is_success());
}

#[tokio::test]
async fn failed_coordinator_restarts_once_in_its_original_session() {
    let mut doc = parent_doc();
    doc["status"] = json!("failed");
    doc["runs"] = json!([]);
    let bridge = Bridge::with_control(doc, true, |_, mission| {
        mission["launches"] = json!(1);
        mission["runs"] = json!([{"id":"run_retry","trigger":"manual","startedAt":2100,"status":"running"}]);
    })
    .await;
    let recover = json!({"expectedRevision":4, "target":"coordinator"});
    let (status, body) = bridge.send(Method::POST, "/msn_root/recover", recover.clone()).await;
    assert_eq!(status, Status::OK);
    assert_eq!(body["admitted"], true);
    assert_eq!(body["mission"]["status"], "active");
    assert_eq!(body["mission"]["coordinatorSessionId"], "ses_root");
    assert_eq!(body["mission"]["revision"], 5);
    assert_eq!(bridge.send(Method::POST, "/msn_root/recover", recover).await.0, Status::CONFLICT);
    let calls = bridge.calls.lock().unwrap();
    let controls: Vec<_> = calls.iter().filter(|(method, _)| method == "control").collect();
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].1["expectedRevision"], 4);
    assert_eq!(controls[0].1["action"], "start");
}

#[test]
fn incomplete_actor_family_cannot_certify_absence_of_questions() {
    let doc = parent_doc();
    let page = build_activity_envelope("proj_1", "/repo", "msn_root", &doc, &json!({}));
    let row: Value = serde_json::from_str(page["page"]["pieces"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(actor_count(&doc), 3);
    assert_eq!(row["context"]["actorPage"]["total"], actor_count(&doc));
    assert_ne!(row["activity"]["family"]["state"], "observed");
    assert_ne!(row["requests"]["state"], "observed");
}

#[test]
fn unregistered_active_rule_is_not_acknowledged_as_an_automation() {
    let mut doc = child_draft_doc();
    doc["status"] = json!("idle");
    doc["sessionID"] = json!("ses_child");
    let rule = &mut doc["schedules"][0];
    rule["kind"] = json!("mission");
    rule["id"] = json!("cal:cal_daily");
    rule.as_object_mut().unwrap().remove("automationID");
    let view = project_calendar_view(&doc, &HashMap::new()).unwrap();
    assert!(
        view["paused"] == true || view["rules"][0]["automationID"].is_null() || view["unavailable"] == true,
        "active calendar with no native registration: {}",
        view["rules"]
    );
}

#[test]
fn long_task_key_keeps_its_advertised_brief_readable() {
    let mut doc = parent_doc();
    doc["nodes"][0]["key"] = json!("a".repeat(65));
    doc["nodes"][1]["blockedBy"] = json!(["a".repeat(65)]);
    let window = project_task_window(&doc, &json!({"offset":0})).unwrap();
    let task = &window["tasks"][0];
    assert_eq!(window["tasks"][1]["blockedBy"][0], task["key"]);
    let result = build_content_response(
        "proj_1",
        "msn_root",
        &doc,
        &HashMap::from([
            ("kind".into(), "task".into()),
            ("field".into(), "brief".into()),
            ("taskKey".into(), task["key"].as_str().unwrap().to_owned()),
            ("digest".into(), task["bodies"]["brief"]["digest"].as_str().unwrap().to_owned()),
        ]),
    );
    assert_eq!(result["content"]["text"], doc["nodes"][0]["brief"], "key {}, {result}", task["key"]);
}
