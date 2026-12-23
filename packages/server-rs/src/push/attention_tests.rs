//! What rings a phone, from OpenCode events to the outbound Web Push. No project is open.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Json, Router, extract::Request, http::StatusCode as Status, response::IntoResponse};
use ring::agreement::EphemeralPrivateKey;
use serde_json::{Value, json};

use super::{
    observe,
    store::{PushAlertKind, PushCaller, PushPreferences},
    tests::{decrypt_push_for_test, gen_subscriber_keys, test_app_at},
    transport::PushSendOutcome,
};
use crate::Shared;

struct Phone {
    caller: PushCaller,
    endpoint: String,
    private: EphemeralPrivateKey,
    public: [u8; 65],
    auth: [u8; 16],
}

struct Fixture {
    app: Shared,
    /// What OpenCode answers, by path.
    opencode: Arc<Mutex<HashMap<String, Value>>>,
    /// Sent pushes: endpoint and encrypted body.
    sent: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
    directory: String,
}

impl Fixture {
    async fn new() -> Self {
        let opencode: Arc<Mutex<HashMap<String, Value>>> = Default::default();
        let served = opencode.clone();
        let router = Router::new().fallback(move |request: Request| {
            let answer = served.lock().unwrap().get(request.uri().path()).cloned();
            async move {
                match answer {
                    Some(data) => Json(json!({ "data": data })).into_response(),
                    None => Status::NOT_FOUND.into_response(),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let app = test_app_at(false, listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let sent: Arc<Mutex<Vec<(String, Vec<u8>)>>> = Default::default();
        let record = sent.clone();
        app.push.set_test_sender(Some(Arc::new(move |endpoint, _, body, _| {
            record.lock().unwrap().push((endpoint.url.to_string(), body));
            PushSendOutcome::Delivered
        })));

        let folder = app.scope.join("secret-project");
        std::fs::create_dir_all(&folder).unwrap();
        let directory = folder.to_string_lossy().into_owned();
        let row = |id: &str, parent: Option<&str>| {
            json!({ "id": id, "parentID": parent, "title": "Confidential", "location": { "directory": directory },
                "time": { "created": 1, "busy": 2, "idle": 3 } })
        };
        {
            let mut answers = opencode.lock().unwrap();
            answers.insert("/api/session/ses_root".into(), row("ses_root", None));
            answers.insert("/api/session/ses_child".into(), row("ses_child", Some("ses_root")));
            answers.insert("/api/session/ses_root/permission".into(), json!([{ "id": "per_root" }]));
            answers.insert("/api/session/ses_child/permission".into(), json!([{ "id": "per_child" }]));
            answers.insert("/api/session/active".into(), json!({}));
        }
        Self { app, opencode, sent, directory }
    }

    fn phone(&self, name: &str, needs_input: bool, session_done: bool) -> Phone {
        let (private, public, auth, p256dh, auth_b64) = gen_subscriber_keys();
        let caller = PushCaller::for_local(name, "https://remote.codenomad.example".into());
        let endpoint = format!("https://fcm.googleapis.com/fcm/send/{name}");
        let preferences = PushPreferences { direct_messages: true, needs_input, session_done };
        self.app.push.upsert_subscription(&caller, &endpoint, &p256dh, &auth_b64, preferences, 1).unwrap();
        Phone { caller, endpoint, private, public, auth }
    }

    fn event(&self, event: Value) {
        observe(&self.app, &self.app.native.endpoint().unwrap(), &event);
    }

    fn asked(&self, session: &str, request: &str) {
        self.event(json!({ "type": "permission.asked",
            "data": { "id": request, "sessionID": session, "action": "shell", "resources": ["rm -rf secret-target"] } }));
    }

    fn turn(&self, kind: &str, id: &str, session: &str) {
        self.event(json!({ "id": id, "type": format!("session.execution.{kind}"), "data": { "sessionID": session } }));
    }

    /// Waits for `expected` pushes, then long enough for one too many.
    async fn rung(&self, expected: usize) -> Vec<(String, Vec<u8>)> {
        for _ in 0..500 {
            if self.sent.lock().unwrap().len() >= expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        let sent: Vec<_> = self.sent.lock().unwrap().drain(..).collect();
        assert_eq!(sent.len(), expected);
        sent
    }
}

#[tokio::test]
async fn an_approval_rings_every_phone_once_and_names_nothing() {
    let f = Fixture::new().await;
    let first = f.phone("first", true, false);
    f.phone("second", true, false);
    f.asked("ses_child", "per_child");
    // A reconnection that delivers the event again.
    f.asked("ses_child", "per_child");
    let sent = f.rung(2).await;

    let body = &sent.iter().find(|(endpoint, _)| *endpoint == first.endpoint).unwrap().1;
    let alert = decrypt_push_for_test(body, first.private, &first.public, &first.auth);
    let mut keys: Vec<_> = alert.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["kind", "routeToken", "tag", "ts", "v"]);
    assert_eq!(alert["kind"], "needs_input");
    for detail in ["secret", "rm -rf", "shell", "Confidential", "ses_", "per_child"] {
        assert!(!alert.to_string().contains(detail), "{detail} reached the alert: {alert}");
    }
    // The subagent's request opens the conversation that started it.
    let token = alert["routeToken"].as_str().unwrap();
    let route = f.app.push.resolve_route(&first.caller, token, 0).unwrap().unwrap();
    assert_eq!(route.kind, PushAlertKind::NeedsInput);
    assert_eq!(route.session_id.as_deref(), Some("ses_root"));
    assert_eq!(route.directory.as_deref(), Some(f.directory.as_str()));
}

#[tokio::test]
async fn an_approval_that_no_longer_waits_and_a_question_stay_silent() {
    let f = Fixture::new().await;
    f.phone("phone", true, true);
    // Answered at once, by the user elsewhere or by an automatic mode.
    f.asked("ses_root", "per_root");
    f.event(json!({ "type": "permission.replied",
        "data": { "sessionID": "ses_root", "requestID": "per_root", "reply": "once" } }));
    // Withdrawn without an event: OpenCode no longer lists it.
    f.asked("ses_root", "per_gone");
    // Stopped by the user.
    f.asked("ses_child", "per_child");
    f.event(json!({ "id": "evt_stop", "type": "session.execution.interrupted",
        "data": { "sessionID": "ses_child", "reason": "manual" } }));
    // A question is announced by its Direct card.
    f.event(json!({ "type": "form.created",
        "data": { "form": { "id": "form_1", "sessionID": "ses_root", "metadata": { "kind": "question" } } } }));
    f.rung(0).await;
}

#[tokio::test]
async fn a_finished_turn_rings_once_and_only_when_the_conversation_rests() {
    let f = Fixture::new().await;
    f.phone("phone", false, true);
    f.turn("succeeded", "evt_1", "ses_root");
    f.turn("succeeded", "evt_1", "ses_root");
    f.rung(1).await;

    f.turn("succeeded", "evt_child", "ses_child");
    // A queued message or an automatic continuation starts the next turn.
    f.turn("succeeded", "evt_2", "ses_root");
    f.turn("started", "evt_3", "ses_root");
    f.rung(0).await;

    f.opencode.lock().unwrap().insert("/api/session/active".into(), json!({ "ses_root": {} }));
    f.turn("failed", "evt_4", "ses_root");
    f.rung(0).await;

    f.opencode.lock().unwrap().insert("/api/session/active".into(), json!({}));
    f.turn("failed", "evt_5", "ses_root");
    f.rung(1).await;
}

#[tokio::test]
async fn nothing_is_kept_once_an_alert_is_over() {
    let f = Fixture::new().await;
    f.phone("phone", true, true);
    let held = || f.app.push.waiting.held();
    // Sent.
    f.asked("ses_child", "per_child");
    f.turn("succeeded", "evt_1", "ses_root");
    f.rung(2).await;
    assert_eq!(held(), 0);
    // Answered, withdrawn without an event, a subagent's turn.
    f.asked("ses_root", "per_root");
    f.event(json!({ "type": "permission.replied",
        "data": { "sessionID": "ses_root", "requestID": "per_root", "reply": "once" } }));
    f.asked("ses_root", "per_gone");
    f.turn("succeeded", "evt_2", "ses_child");
    f.rung(0).await;
    assert_eq!(held(), 0);
    // A reconnection forgets what it may have missed the end of.
    f.asked("ses_child", "per_child");
    f.turn("succeeded", "evt_3", "ses_root");
    f.event(json!({ "type": "server.connected", "data": {} }));
    assert_eq!(held(), 0);
    f.rung(0).await;
}

#[tokio::test]
async fn each_preference_silences_its_own_alert() {
    let f = Fixture::new().await;
    let input = f.phone("input", true, false);
    let done = f.phone("done", false, true);
    f.asked("ses_root", "per_root");
    assert_eq!(f.rung(1).await[0].0, input.endpoint);
    f.turn("succeeded", "evt_1", "ses_root");
    assert_eq!(f.rung(1).await[0].0, done.endpoint);
}
