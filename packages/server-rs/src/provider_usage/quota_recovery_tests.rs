use super::{
    State as UsageState, google,
    quota_marks::parse_error_reset,
    quota_recovery::{QUOTA_RESUME_PREFIX, decide_retry},
    selection::{ReadState, adapter, before_send, build_credential, quota_outcome},
    shared::{Fields, Usage, window},
};
use crate::{App, Workspace, auth::Principal, opencode::Native};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockState {
    directory: String,
    provider: String,
    integration: String,
    model_id: String,
    order: Vec<String>,
    entries: Vec<Value>,
    quota_responses: HashMap<String, (u16, Value)>,
    automations: Vec<Value>,
    deleted_automations: Vec<String>,
}

fn google_entry(id: &str, method: &str, active: bool, project: Option<&str>, expired: bool) -> Value {
    let now = crate::shared::now_ms();
    let refresh = match project {
        Some(p) => format!("refresh-{id}|{p}"),
        None => format!("refresh-{id}"),
    };
    json!({
        "id": id,
        "integrationID": "google",
        "label": id,
        "active": active,
        "value": {
            "type": "oauth",
            "methodID": method,
            "access": format!("access-{id}"),
            "refresh": refresh,
            "expires": if expired { now.saturating_sub(60_000) } else { now + 3_600_000 },
            "metadata": { "email": format!("{id}@example.com") }
        }
    })
}

fn antigravity_quota(gemini_rem: f64, claude_rem: f64, reset_offset_ms: i64) -> Value {
    let reset =
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(crate::shared::now_ms() as i64 + reset_offset_ms)
            .unwrap()
            .to_rfc3339();
    json!({
        "groups": [
            {
                "displayName": "Gemini",
                "buckets": [{ "window": "5h", "remainingFraction": gemini_rem, "resetTime": reset }]
            },
            {
                "displayName": "Claude and GPT",
                "buckets": [{ "window": "5h", "remainingFraction": claude_rem, "resetTime": reset }]
            }
        ]
    })
}

fn gemini_cli_quota(model_id: &str, rem: f64, reset_offset_ms: i64) -> Value {
    let reset =
        chrono::DateTime::<chrono::Utc>::from_timestamp_millis(crate::shared::now_ms() as i64 + reset_offset_ms)
            .unwrap()
            .to_rfc3339();
    json!({
        "buckets": [
            { "modelId": model_id, "tokenType": "REQUESTS", "remainingFraction": rem, "resetTime": reset }
        ]
    })
}

async fn fake_native(State(state): State<Arc<Mutex<MockState>>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query_dir = req.uri().query().and_then(|q| {
        reqwest::Url::parse(&format!("http://localhost/?{q}"))
            .ok()?
            .query_pairs()
            .find(|(k, _)| k == "location[directory]")
            .map(|(_, v)| v.into_owned())
    });
    if method == Method::POST && path == "/api/experimental/automation" {
        let bytes = axum::body::to_bytes(req.into_body(), 64 * 1024).await.unwrap();
        let mut body: Value = serde_json::from_slice(&bytes).unwrap();
        let mut s = state.lock().unwrap();
        let id = format!("aut_resume_{}", s.automations.len() + 1);
        body["id"] = json!(id);
        body["status"] = json!("active");
        s.automations.push(body.clone());
        return (Status::OK, Json(json!({ "data": body }))).into_response();
    }
    if method == Method::DELETE && path.starts_with("/api/experimental/automation/") {
        let id = path.trim_start_matches("/api/experimental/automation/").to_owned();
        let mut s = state.lock().unwrap();
        s.deleted_automations.push(id.clone());
        s.automations.retain(|a| a["id"] != id);
        return Status::NO_CONTENT.into_response();
    }
    if method == Method::GET && path == "/api/experimental/automation" {
        let s = state.lock().unwrap();
        return Json(json!({ "data": s.automations })).into_response();
    }
    if method == Method::POST && path.starts_with("/api/credential/") && path.ends_with("/activate") {
        let mut s = state.lock().unwrap();
        let id = path.trim_start_matches("/api/credential/").trim_end_matches("/activate").to_owned();
        s.order.retain(|item| item != &id);
        s.order.insert(0, id.clone());
        for entry in &mut s.entries {
            entry["active"] = json!(entry["id"] == id);
        }
        return Status::NO_CONTENT.into_response();
    }
    let s = state.lock().unwrap();
    match (method, path.as_str()) {
        (Method::GET, "/api/credential") => Json(json!({ "data": s.entries })).into_response(),
        (Method::GET, p) if p.starts_with("/api/session/") => Json(json!({
            "data": {
                "id": p.trim_start_matches("/api/session/"),
                "projectID": "prj_test",
                "location": { "directory": s.directory },
                "model": { "providerID": s.provider, "id": s.model_id },
                "time": { "created": 1 }
            }
        }))
        .into_response(),
        (Method::GET, p) if p.starts_with("/api/provider/") => Json(json!({
            "location": { "directory": s.directory },
            "data": { "id": p.trim_start_matches("/api/provider/"), "integrationID": s.integration, "name": "Google" }
        }))
        .into_response(),
        (Method::GET, p) if p.starts_with("/api/integration/") => {
            let iid = p.trim_start_matches("/api/integration/");
            let connections: Vec<Value> = s
                .order
                .iter()
                .filter_map(|id| {
                    let entry = s.entries.iter().find(|e| e["id"] == *id && e["integrationID"] == iid)?;
                    Some(json!({
                        "type": "credential",
                        "id": id,
                        "label": entry["label"],
                        "method": "oauth",
                    }))
                })
                .collect();
            Json(json!({
                "location": { "directory": query_dir.as_deref().unwrap_or(&s.directory) },
                "data": { "id": iid, "name": "Google", "methods": [], "connections": connections }
            }))
            .into_response()
        }
        _ => Status::NOT_FOUND.into_response(),
    }
}

async fn fake_quota(State(state): State<Arc<Mutex<MockState>>>, req: Request) -> Response {
    let auth = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let key = auth.strip_prefix("Bearer ").unwrap_or(&auth).to_owned();
    let result = state.lock().unwrap().quota_responses.get(&key).cloned();
    match result {
        Some((status, body)) => (Status::from_u16(status).unwrap(), Json(body)).into_response(),
        None => (Status::INTERNAL_SERVER_ERROR, Json(json!({ "error": "missing" }))).into_response(),
    }
}

struct Harness {
    app: Arc<App>,
    endpoint: Arc<crate::opencode::Endpoint>,
    principal: Principal,
    state: Arc<Mutex<MockState>>,
    _dir: TempDir,
}

impl Harness {
    async fn new(model_id: &str, entries: Vec<Value>) -> Self {
        let dir = TempDir(crate::shared::test_dir("quota-recovery"));
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let root = dunce::canonicalize(&project).unwrap();
        let directory = root.to_string_lossy().into_owned();
        let order = entries.iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect();
        let state = Arc::new(Mutex::new(MockState {
            directory: directory.clone(),
            provider: "google".into(),
            integration: "google".into(),
            model_id: model_id.into(),
            order,
            entries,
            quota_responses: HashMap::new(),
            automations: Vec::new(),
            deleted_automations: Vec::new(),
        }));
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_addr = native_listener.local_addr().unwrap();
        let native_router = Router::new().fallback(any(fake_native)).with_state(Arc::clone(&state));
        tokio::spawn(async move {
            let _ = axum::serve(native_listener, native_router).await;
        });

        let quota_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let quota_addr = quota_listener.local_addr().unwrap();
        let quota_router = Router::new().fallback(any(fake_quota)).with_state(Arc::clone(&state));
        tokio::spawn(async move {
            let _ = axum::serve(quota_listener, quota_router).await;
        });

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "codenomad".into(),
            password: None,
            file: None,
            cookie: crate::auth::DEFAULT_COOKIE.into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.0.join("config.yaml").to_str().unwrap(),
        ));
        let native = Native::test_connection(native_addr);
        let endpoint = native.endpoint().unwrap();
        let mut app = App::new(
            auth,
            0,
            dir.0.clone(),
            root.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        );
        app.provider_usage = Arc::new(UsageState::with_test_accounts(
            reqwest::Url::parse(&format!("http://{quota_addr}/")).unwrap(),
            Duration::ZERO,
        ));
        let ws_id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: ws_id,
            request_id: None,
            path: root,
            name: Some("project".into()),
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: "opencode".into(),
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            location: json!({ "directory": directory }),
            temporary: None,
        });
        Self { app: Arc::new(app), endpoint, principal: Principal(CancellationToken::new()), state, _dir: dir }
    }

    fn enable_google_auto_select(&self) {
        crate::settings::patch_owner(
            &self.app,
            crate::settings::Kind::Config,
            "providerAccounts",
            json!({ "autoSelect": { "google": true } }),
        )
        .map_err(|e| e.message())
        .unwrap();
        self.app.provider_usage.accounts.note_policy_change();
    }

    fn session_record(&self, session_id: &str) -> Value {
        let s = self.state.lock().unwrap();
        json!({
            "id": session_id,
            "location": { "directory": s.directory },
            "model": { "providerID": s.provider, "id": s.model_id }
        })
    }
}

#[test]
fn google_credential_eligibility_family_scoping_and_error_reset_parsing() {
    let now = crate::shared::now_ms();
    let spec = adapter("google").expect("google adapter must be registered");

    // Antigravity requires a project segment; Gemini CLI accepts refresh-only when access is expired.
    let anti_no_proj = google_entry("a1", "antigravity", true, None, false);
    assert!(build_credential(spec, &anti_no_proj, now).is_none());
    let anti_ok = google_entry("a2", "antigravity", true, Some("proj-1"), false);
    let anti_cred = build_credential(spec, &anti_ok, now).unwrap();
    assert_eq!(anti_cred.quota_scope(Some("google/gemini-4-neon")), "gemini");
    assert_eq!(anti_cred.quota_scope(Some("claude-sonnet-5")), "claude/gpt");

    let cli_expired_with_refresh = google_entry("g1", "gemini-cli", true, None, true);
    let cli_cred = build_credential(spec, &cli_expired_with_refresh, now).unwrap();
    assert_eq!(cli_cred.quota_scope(Some("google/gemini-2.5-pro")), "gemini-2.5-pro");

    // Antigravity family filtering isolates Gemini from an exhausted Claude/GPT window.
    let mut windows = Fields::new();
    let reset = (now + 7_200_000) as f64;
    windows.insert("5h:Gemini".into(), window(Some(20.0), Some(18_000.0), Some(reset), None));
    windows.insert("5h:Claude/GPT".into(), window(Some(100.0), Some(18_000.0), Some(reset), None));
    let usage: Usage = windows.into();
    let gemini_w = google::select_windows(&usage, Some("antigravity"), Some("gemini-4-neon"));
    assert_eq!(quota_outcome(&gemini_w, now).state, ReadState::Available);
    let claude_w = google::select_windows(&usage, Some("antigravity"), Some("claude-sonnet-5"));
    let claude_out = quota_outcome(&claude_w, now);
    assert_eq!(claude_out.state, ReadState::Exhausted);
    assert_eq!(claude_out.reset_at, Some(now + 7_200_000));

    // Error reset parser extracts RFC3339 timestamps and retryDelay durations safely.
    let future_iso = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now as i64 + 600_000).unwrap().to_rfc3339();
    let body = json!({ "error": { "details": [{ "retryDelay": "300s" }] } }).to_string();
    assert_eq!(parse_error_reset(Some(&body), None, now), Some(now + 300_000));
    let msg = format!("Quota exhausted, resets at {future_iso}.");
    assert_eq!(parse_error_reset(None, Some(&msg), now), Some(now + 600_000));
}

#[tokio::test]
async fn google_antigravity_rotates_by_family_and_mid_turn_retry_switches_and_pauses_at_reset() {
    let h = Harness::new(
        "gemini-4-neon",
        vec![
            google_entry("g1", "antigravity", true, Some("proj-1"), false),
            google_entry("g2", "antigravity", false, Some("proj-2"), false),
        ],
    )
    .await;
    h.enable_google_auto_select();

    // g1 has Gemini exhausted (reset in 2h) while Claude/GPT is free; g2 has Gemini free.
    {
        let mut s = h.state.lock().unwrap();
        s.quota_responses.insert("access-g1".into(), (200, antigravity_quota(0.0, 0.9, 7_200_000)));
        s.quota_responses.insert("access-g2".into(), (200, antigravity_quota(0.8, 0.0, 3_600_000)));
    }

    // Mid-turn retry on g1 rotates to g2 and instructs OpenCode to retry immediately.
    let decision = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_mid",
        &h.session_record("ses_mid"),
        &json!({
            "model": { "providerID": "google", "id": "gemini-4-neon" },
            "error": { "type": "provider.quota", "message": "Quota exhausted", "status": 429 },
            "attempt": 1,
            "proposed": { "retry": false }
        }),
        h.app.provider_usage.http(),
    )
    .await;
    assert_eq!(decision["decision"], "retry");
    assert_eq!(decision["delayMs"], 250);
    assert_eq!(h.state.lock().unwrap().order[0], "g2");

    // Anti-ping-pong: even if a Claude/GPT session immediately runs on g2 (where Claude is 0%),
    // it does not ping-pong back to g1 within the 15s cooldown window.
    h.state.lock().unwrap().model_id = "claude-sonnet-5".into();
    before_send(&h.app, &h.endpoint, &h.principal, "ses_claude", |_| async { true }).await.unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "g2");

    // Now both g1 (reset 2h) and g2 (reset 1h) are exhausted on Gemini -> stops retry and schedules
    // a native session Automation at the earliest reset (g2: ~1h + 15s margin).
    {
        let mut s = h.state.lock().unwrap();
        s.model_id = "gemini-4-neon".into();
        s.quota_responses.insert("access-g2".into(), (200, antigravity_quota(0.0, 0.0, 3_600_000)));
    }
    let paused = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_mid",
        &h.session_record("ses_mid"),
        &json!({
            "model": { "providerID": "google", "id": "gemini-4-neon" },
            "error": { "type": "provider.quota", "message": "Quota exhausted", "status": 429 },
            "attempt": 2,
            "proposed": { "retry": true, "delay": 4_000 }
        }),
        h.app.provider_usage.http(),
    )
    .await;
    assert_eq!(paused["decision"], "stop");
    let aut_id = paused["automationId"].as_str().expect("automationId scheduled").to_owned();
    assert!(paused["resumeAt"].as_u64().is_some());
    {
        let s = h.state.lock().unwrap();
        assert_eq!(s.automations.len(), 1);
        assert!(s.automations[0]["name"].as_str().unwrap().starts_with(QUOTA_RESUME_PREFIX));
        assert_eq!(s.automations[0]["trigger"]["type"], "at");
        assert_eq!(s.automations[0]["action"]["type"], "prompt");
        assert_eq!(s.automations[0]["action"]["to"]["session"], "ses_mid");
    }

    // User sending a new prompt automatically cancels the pending quota-resume Automation.
    before_send(&h.app, &h.endpoint, &h.principal, "ses_mid", |_| async { true }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.state.lock().unwrap().deleted_automations.contains(&aut_id));
}

#[tokio::test]
async fn short_reset_waits_in_place_and_weekly_reset_pauses_without_scheduling() {
    let h = Harness::new("gemini-2.5-pro", vec![google_entry("cli1", "gemini-cli", true, Some("proj-1"), false)]).await;

    // Reset in 25s (< 60s): waits in-place instead of creating an Automation.
    h.state
        .lock()
        .unwrap()
        .quota_responses
        .insert("access-cli1".into(), (200, gemini_cli_quota("gemini-2.5-pro", 0.0, 25_000)));
    let short = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_cli",
        &h.session_record("ses_cli"),
        &json!({
            "model": { "providerID": "google", "id": "gemini-2.5-pro" },
            "error": { "type": "provider.quota", "message": "Quota exhausted", "status": 429 },
            "attempt": 1,
            "proposed": { "retry": false }
        }),
        h.app.provider_usage.http(),
    )
    .await;
    assert_eq!(short["decision"], "retry");
    let delay = short["delayMs"].as_u64().unwrap();
    assert!((20_000..=30_000).contains(&delay), "unexpected short wait delay: {delay}");
    assert!(h.state.lock().unwrap().automations.is_empty());

    // Reset in 5 days (> 26h): cleanly stops retry loop without scheduling a stale days-later prompt.
    h.state
        .lock()
        .unwrap()
        .quota_responses
        .insert("access-cli1".into(), (200, gemini_cli_quota("gemini-2.5-pro", 0.0, 5 * 24 * 3_600_000)));
    let weekly = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_cli",
        &h.session_record("ses_cli"),
        &json!({
            "model": { "providerID": "google", "id": "gemini-2.5-pro" },
            "error": { "type": "provider.quota", "message": "Weekly quota exhausted", "status": 429 },
            "attempt": 1,
            "proposed": { "retry": true, "delay": 2_000 }
        }),
        h.app.provider_usage.http(),
    )
    .await;
    assert_eq!(weekly["decision"], "stop");
    assert!(weekly.get("automationId").is_none());
    assert!(h.state.lock().unwrap().automations.is_empty());
}
