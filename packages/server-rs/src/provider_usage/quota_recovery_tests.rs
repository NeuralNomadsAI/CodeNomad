#[path = "freshness_tests.rs"]
mod freshness;
#[path = "quota_join.rs"]
mod quota_join;

use super::{
    State as UsageState, google,
    quota_marks::parse_error_reset,
    quota_recovery::{Ask, decide_retry, extract_reset_from_snapshot},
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
    next_quota_response: HashMap<String, (u16, Value)>,
    quota_calls: Vec<String>,
    quota_hold: HashMap<String, (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    plugin_usage: Option<Value>,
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
        jiff::Timestamp::from_millisecond(crate::shared::now_ms() as i64 + reset_offset_ms).unwrap().to_string();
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
        jiff::Timestamp::from_millisecond(crate::shared::now_ms() as i64 + reset_offset_ms).unwrap().to_string();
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
    if method == Method::POST && path.starts_with("/api/rpc/provider-usage.") && path.ends_with("/read") {
        let output = state.lock().unwrap().plugin_usage.clone();
        return match output {
            Some(value) => Json(json!({ "output": value })).into_response(),
            None => Status::NOT_FOUND.into_response(),
        };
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
        (Method::GET, "/api/location") => Json(json!({
            "directory": s.directory,
            "project": { "id": "prj_test", "directory": s.directory, "canonical": s.directory }
        }))
        .into_response(),
        (Method::GET, "/api/worktree") => Json(json!([{ "directory": s.directory }])).into_response(),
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
            "data": { "id": p.trim_start_matches("/api/provider/"), "integrationID": s.integration, "name": "Fixture" }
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
                "data": { "id": iid, "name": "Fixture", "methods": [], "connections": connections }
            }))
            .into_response()
        }
        _ => Status::NOT_FOUND.into_response(),
    }
}

async fn fake_quota(State(state): State<Arc<Mutex<MockState>>>, req: Request) -> Response {
    let auth = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let key = auth.strip_prefix("Bearer ").unwrap_or(&auth).to_owned();
    let hold = {
        let mut s = state.lock().unwrap();
        s.quota_calls.push(key.clone());
        s.quota_hold.remove(&key)
    };
    if let Some((entered, release)) = hold {
        entered.notify_one();
        release.notified().await;
    }
    let result = {
        let mut state = state.lock().unwrap();
        state.next_quota_response.remove(&key).or_else(|| state.quota_responses.get(&key).cloned())
    };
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
    async fn new(provider: &str, integration: &str, model_id: &str, entries: Vec<Value>) -> Self {
        let dir = TempDir(crate::shared::test_dir("quota-recovery"));
        let project = dir.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let root = dunce::canonicalize(&project).unwrap();
        let directory = root.to_string_lossy().into_owned();
        let order = entries.iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect();
        let state = Arc::new(Mutex::new(MockState {
            directory: directory.clone(),
            provider: provider.into(),
            integration: integration.into(),
            model_id: model_id.into(),
            order,
            entries,
            quota_responses: HashMap::new(),
            next_quota_response: HashMap::new(),
            quota_calls: Vec::new(),
            quota_hold: HashMap::new(),
            plugin_usage: None,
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
fn google_eligibility_snapshot_reset_extraction_and_error_reset_parsing() {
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
    assert_eq!(cli_cred.quota_scope(Some("google/gemini-helium")), "gemini-helium");
    assert_eq!(cli_cred.quota_scope(Some("models/gemini-4-neon")), "gemini-4-neon");
    assert_eq!(cli_cred.quota_scope(Some("claude-sonnet-5")), "");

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

    // Universal snapshot extractor picks the 5h window when 5h is lagging at 96% and weekly is 22%.
    let plugin_snapshot = json!({
        "windows": {
            "5h": { "usedPercent": 96.0, "remainingPercent": 4.0, "resetAt": (now + 3_600_000) as f64 },
            "weekly": { "usedPercent": 22.0, "remainingPercent": 78.0, "resetAt": (now + 5 * 24 * 3_600_000) as f64 }
        }
    });
    let lagging = extract_reset_from_snapshot(&plugin_snapshot, Some("gemini-4-neon"), true, now);
    assert!(!lagging.exhausted);
    assert_eq!(lagging.reset_at, Some(now + 3_600_000));

    // Error reset parser extracts RFC3339 timestamps and retryDelay durations safely.
    let future_iso = jiff::Timestamp::from_millisecond(now as i64 + 600_000).unwrap().to_string();
    let body = json!({ "error": { "details": [{ "retryDelay": "300s" }] } }).to_string();
    assert_eq!(parse_error_reset(Some(&body), None, now), Some(now + 300_000));
    let msg = format!("Quota exhausted, resets at {future_iso}.");
    assert_eq!(parse_error_reset(None, Some(&msg), now), Some(now + 600_000));
}

#[tokio::test]
async fn plugin_provider_waits_for_five_hour_reset_and_stops_on_weekly_exhaustion() {
    let h = Harness::new("agy-agent", "agy-agent", "gemini-4-neon", vec![]).await;
    let now = crate::shared::now_ms();

    // Antigravity Agent plugin reports 5h at 100% (resets in 2h 15m) and Weekly at 22% (resets in 6 days).
    let reset_5h = now + 2 * 3_600_000 + 15 * 60_000;
    let reset_weekly = now + 6 * 24 * 3_600_000;
    h.state.lock().unwrap().plugin_usage = Some(json!({
        "providerName": "Antigravity Agent",
        "configured": true,
        "ok": true,
        "windows": {
            "5h": { "usedPercent": 100.0, "remainingPercent": 0.0, "resetAt": reset_5h as f64 },
            "weekly": { "usedPercent": 22.0, "remainingPercent": 78.0, "resetAt": reset_weekly as f64 }
        }
    }));

    let decision = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_agy",
        &h.session_record("ses_agy"),
        &json!({
            "model": { "providerID": "agy-agent", "id": "gemini-4-neon" },
            "error": { "type": "provider.quota", "message": "Quota exhausted", "status": 429 },
            "attempt": 1,
            "proposed": { "retry": false }
        }),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(decision["decision"], "wait");
    let delay = decision["delayMs"].as_u64().unwrap();
    let expected = 2 * 3_600_000 + 15 * 60_000 + 15_000;
    assert!((expected - 5_000..=expected + 35_000).contains(&delay), "unexpected 5h retry delay: {delay}");

    // When the binding exhausted window is Weekly (6 days > 26h cap), stop retries cleanly.
    h.state.lock().unwrap().plugin_usage = Some(json!({
        "providerName": "Antigravity Agent",
        "configured": true,
        "ok": true,
        "windows": {
            "5h": { "usedPercent": 100.0, "remainingPercent": 0.0, "resetAt": reset_5h as f64 },
            "weekly": { "usedPercent": 100.0, "remainingPercent": 0.0, "resetAt": reset_weekly as f64 }
        }
    }));
    let weekly_stop = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_agy",
        &h.session_record("ses_agy"),
        &json!({
            "model": { "providerID": "agy-agent", "id": "gemini-4-neon" },
            "error": { "type": "provider.quota", "message": "Weekly quota exhausted", "status": 429 },
            "attempt": 1,
            "proposed": { "retry": true, "delay": 4_000 }
        }),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(weekly_stop["decision"], "stop");
}

#[tokio::test]
async fn google_antigravity_rotates_mid_turn_guards_ping_pong_and_waits_for_earliest_reset() {
    let h = Harness::new(
        "google",
        "google",
        "gemini-4-neon",
        vec![
            google_entry("g1", "antigravity", true, Some("proj-1"), false),
            google_entry("g2", "antigravity", false, Some("proj-2"), false),
        ],
    )
    .await;
    h.enable_google_auto_select();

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
        Ask::Stopped,
    )
    .await;
    assert_eq!(decision["decision"], "retry");
    assert_eq!(decision["delayMs"], 250);
    assert_eq!(h.state.lock().unwrap().order[0], "g2");

    // Cross-family anti-ping-pong keeps g2 active within the 15s cooldown window.
    h.state.lock().unwrap().model_id = "claude-sonnet-5".into();
    before_send(&h.app, &h.endpoint, &h.principal, "ses_claude", |_| async { true }).await.unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "g2");

    // Both g1 (2h) and g2 (1h) exhausted on Gemini -> native retry timer waits for earliest reset (g2: ~1h + 15s).
    {
        let mut s = h.state.lock().unwrap();
        s.model_id = "gemini-4-neon".into();
        s.quota_responses.insert("access-g2".into(), (200, antigravity_quota(0.0, 0.0, 3_600_000)));
    }
    let waiting = decide_retry(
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
        Ask::Stopped,
    )
    .await;
    assert_eq!(waiting["decision"], "wait");
    let delay = waiting["delayMs"].as_u64().unwrap();
    assert!((3_610_000..=3_650_000).contains(&delay), "unexpected earliest-reset delay: {delay}");
}

#[tokio::test]
async fn audit_prefs_missing_gemini_quota_does_not_wait_for_claude_reset() {
    let h = Harness::new(
        "google",
        "google",
        "gemini-4-neon",
        vec![google_entry("g1", "antigravity", true, Some("proj-1"), false)],
    )
    .await;
    let mut quota = antigravity_quota(0.9, 0.0, 3 * 24 * 3_600_000);
    quota["groups"].as_array_mut().unwrap().remove(0);
    h.state.lock().unwrap().quota_responses.insert("access-g1".into(), (200, quota));
    let decision = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_gemini",
        &h.session_record("ses_gemini"),
        &json!({"error":{"type":"provider.quota","retryAfterMs":600_000}}),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(decision["decision"], "wait");
    assert!((600_000..=645_000).contains(&decision["delayMs"].as_u64().unwrap()));
}

#[tokio::test]
async fn audit_prefs_copilot_chat_only_waits_for_reset_without_retry_after() {
    assert_copilot_chat_reset(json!({"type": "provider.quota"}), false).await;
}

#[tokio::test]
async fn audit_prefs_copilot_chat_429_waits_for_reset_despite_available_premium() {
    let error = json!({"type": "provider.rate-limit", "status": 429, "message": "Chat quota exhausted"});
    assert_copilot_chat_reset(error, true).await;
}

async fn assert_copilot_chat_reset(error: Value, with_premium: bool) {
    let entry = json!({
        "integrationID": "github-copilot", "id": "one", "active": true,
        "value": {"type": "oauth", "access": "one"}
    });
    let h = Harness::new("github-copilot", "github-copilot", "gpt-5", vec![entry]).await;
    let reset = crate::shared::now_ms() + 3_600_000;
    let mut quota = json!({"quota_snapshots": {
        "chat": {"entitlement": 100, "percent_remaining": 0, "quota_reset_at": reset}
    }});
    if with_premium {
        quota["quota_snapshots"]["premium_interactions"] = json!({"entitlement": 100, "percent_remaining": 80});
    }
    h.state.lock().unwrap().quota_responses.insert("token one".into(), (200, quota));
    let decision = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_copilot",
        &h.session_record("ses_copilot"),
        &json!({"error": error}),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(decision["decision"], "wait");
    let delay = decision["delayMs"].as_u64().unwrap();
    assert!((reset - crate::shared::now_ms() + 15_000..=3_645_000).contains(&delay), "unexpected delay: {delay}");
}

#[tokio::test]
async fn audit_prefs_copilot_chat_429_skips_exhausted_candidate_and_waits_for_first_reset() {
    let entry = |id: &str| {
        json!({
            "integrationID": "github-copilot", "id": id, "active": id == "one",
            "value": {"type": "oauth", "access": id}
        })
    };
    let h = Harness::new("github-copilot", "github-copilot", "gpt-5", vec![entry("one"), entry("two")]).await;
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "providerAccounts",
        json!({"autoSelect": {"github-copilot": true}}),
    )
    .map_err(|e| e.message())
    .unwrap();
    h.app.provider_usage.accounts.note_policy_change();
    let now = crate::shared::now_ms();
    for (id, reset) in [("one", now + 7_200_000), ("two", now + 3_600_000)] {
        let quota = json!({"quota_snapshots": {
            "chat": {"entitlement": 100, "percent_remaining": 0, "quota_reset_at": reset},
            "premium_interactions": {"entitlement": 100, "percent_remaining": 80}
        }});
        h.state.lock().unwrap().quota_responses.insert(format!("token {id}"), (200, quota));
    }
    let decision = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_copilot",
        &h.session_record("ses_copilot"),
        &json!({"error": {"type": "provider.rate-limit", "status": 429, "message": "Chat quota exhausted"}}),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(h.state.lock().unwrap().order[0], "one");
    assert_eq!(decision["decision"], "wait");
    let delay = decision["delayMs"].as_u64().unwrap();
    assert!((now + 3_615_000 - crate::shared::now_ms()..=3_645_000).contains(&delay), "unexpected delay: {delay}");
}

#[tokio::test]
async fn manual_switch_invalidates_queued_and_late_failures_but_not_a_new_attempt() {
    let h = Harness::new("agy-agent", "agy-agent", "gemini-4-neon", vec![]).await;
    let service = &h.app.provider_usage.accounts;
    let state = service.connection_state(&h.endpoint);
    let gate = state.gate.lock().await;
    let session = h.session_record("ses_switch");
    let failure = json!({"error":{"type":"provider.quota","retryAfterMs":3600000}});
    let step = crate::shared::now_ms() as f64;
    state.inner.lock().unwrap().marks.step_started("ses_switch", step, None, None);
    let retry =
        decide_retry(&h.app, &h.endpoint, "ses_switch", &session, &failure, h.app.provider_usage.http(), Ask::Stopped);
    tokio::pin!(retry);
    tokio::select! {
        biased;
        result = &mut retry => panic!("retry ignored the occupied gate: {result}"),
        _ = std::future::ready(()) => {}
    }
    let switch = service.manual_fence(&h.endpoint).await;
    state.inner.lock().unwrap().marks.step_started("ses_during", crate::shared::now_ms() as f64, None, None);
    drop(switch);
    drop(gate);
    assert_eq!(retry.await["decision"], "keep");
    let mut native_retry = failure.clone();
    native_retry["proposed"] = json!({"retry":true,"delay":1000});
    for id in ["ses_switch", "ses_during", "ses_unobserved"] {
        let late = decide_retry(
            &h.app,
            &h.endpoint,
            id,
            &h.session_record(id),
            &native_retry,
            h.app.provider_usage.http(),
            Ask::Stopped,
        )
        .await;
        assert_eq!(late["decision"], "keep");
    }
    let retry =
        decide_retry(&h.app, &h.endpoint, "ses_switch", &session, &failure, h.app.provider_usage.http(), Ask::Stopped);
    assert_eq!(retry.await["decision"], "wait");
}

#[tokio::test]
async fn partial_hook_model_cannot_borrow_the_other_half_from_the_session() {
    let h = Harness::new("agy-agent", "agy-agent", "gemini-4-neon", vec![]).await;
    for model in [json!({"providerID":"google"}), json!({"id":"other-model"})] {
        let result = decide_retry(
            &h.app,
            &h.endpoint,
            "ses_partial",
            &h.session_record("ses_partial"),
            &json!({"model":model,"error":{"type":"provider.quota","retryAfterMs":3600000}}),
            h.app.provider_usage.http(),
            Ask::Stopped,
        )
        .await;
        assert_eq!(result["decision"], "keep");
    }
}

#[tokio::test]
async fn short_reset_waits_with_two_second_margin() {
    let h = Harness::new(
        "google",
        "google",
        "gemini-2.5-pro",
        vec![google_entry("cli1", "gemini-cli", true, Some("proj-1"), false)],
    )
    .await;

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
        Ask::Stopped,
    )
    .await;
    assert_eq!(short["decision"], "wait");
    let delay = short["delayMs"].as_u64().unwrap();
    assert!((20_000..=30_000).contains(&delay), "unexpected short wait delay: {delay}");
}
