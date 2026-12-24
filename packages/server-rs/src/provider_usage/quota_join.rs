use super::*;
use crate::provider_usage::quota_marks::Limit;
use crate::shared::now_ms;

#[path = "quota_join/claude_limits.rs"]
mod claude_limits;
#[path = "quota_join/copilot_limits.rs"]
mod copilot_limits;
#[path = "quota_join/reconciliation.rs"]
mod reconciliation;
#[path = "quota_scope_time_tests.rs"]
mod scope_time;

const HOUR: u64 = 3_600_000;
const SONNET: &str = "claude-sonnet-4";
const OPUS: &str = "claude-opus-4";
const COPILOT: &str = "github-copilot";
const CLAUDE: &str = "anthropic";

async fn setup(provider: &str, model: &str) -> Harness {
    let entries = ["A", "B"]
        .into_iter()
        .map(|id| {
            json!({
                "id":id, "active":id=="A", "integrationID":provider,
                "value":{"type":"oauth","access":id}
            })
        })
        .collect();
    let h = Harness::new(provider, provider, model, entries).await;
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "providerAccounts",
        json!({"autoSelect":{(provider):true}}),
    )
    .map_err(|e| e.message())
    .unwrap();
    h.app.provider_usage.accounts.note_policy_change();
    h
}

fn reply(h: &Harness, id: &str, status: u16, body: Value) {
    let mut s = h.state.lock().unwrap();
    let key = if s.integration == COPILOT { format!("token {id}") } else { id.to_owned() };
    s.quota_responses.insert(key, (status, body));
}

fn active(h: &Harness) -> String {
    h.state.lock().unwrap().order[0].clone()
}

async fn decision(h: &Harness, error: Value) -> Value {
    decide_retry(
        &h.app,
        &h.endpoint,
        "ses_test",
        &h.session_record("ses_test"),
        &json!({"error":error}),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await
}

async fn retry_delay(h: &Harness, error: Value) -> u64 {
    let d = decision(h, error).await;
    // A restart on another account is at once; a wait for a reset is the server's own.
    assert_eq!(d["decision"], if d["delayMs"] == 250 { "retry" } else { "wait" });
    d["delayMs"].as_u64().unwrap()
}

async fn recover(h: &Harness, error: Value) {
    let delay = retry_delay(h, error).await;
    if active(h) == "B" {
        assert_eq!(delay, 250);
    } else {
        assert!((3_590_000..=3_645_000).contains(&delay));
    }
}

async fn send(h: &Harness, model: &str) -> String {
    h.state.lock().unwrap().model_id = model.into();
    before_send(&h.app, &h.endpoint, &h.principal, "ses_test", |_| async { true }).await.unwrap();
    active(h)
}

fn copilot(chat_remaining: u32, premium_remaining: u32, reset: u64) -> Value {
    json!({"quota_snapshots":{
        "chat":{"entitlement":100,"percent_remaining":chat_remaining,"quota_reset_at":reset},
        "premium_interactions":{"entitlement":100,"percent_remaining":premium_remaining,"quota_reset_at":reset}
    }})
}

fn premium_only(reset: u64) -> Value {
    let mut usage = copilot(80, 80, reset);
    usage["quota_snapshots"].as_object_mut().unwrap().remove("chat");
    usage
}

fn claude(full: &str, reset: u64) -> Value {
    let percent = |kind: &str| if full == kind { 100 } else { 20 };
    json!({"limits":[
        {"kind":"session","percent":percent("session"),"resets_at":reset},
        {"kind":"weekly_all","percent":percent("weekly_all"),"resets_at":reset},
        {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Sonnet"}},"percent":percent("sonnet"),"resets_at":reset},
        {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Opus"}},"percent":percent("opus"),"resets_at":reset}
    ]})
}

async fn prime_usage(h: &Harness) {
    let session = h.session_record("ses_test");
    let snapshot = crate::provider_usage::read_snapshot_for_session(
        &h.app,
        &h.endpoint,
        "ses_test",
        session["location"]["directory"].as_str().unwrap(),
        session["model"]["providerID"].as_str().unwrap(),
        session["model"]["id"].as_str(),
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(snapshot["ok"], true);
}
