use super::*;
use crate::provider_usage::{
    include_model_windows, quota_marks::Limit, selection::read_credential_quota, subscriptions,
};
use crate::shared::now_ms;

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
    )
    .await
}

async fn retry_delay(h: &Harness, error: Value) -> u64 {
    let d = decision(h, error).await;
    assert_eq!(d["decision"], "retry");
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

async fn chat_failure(h: &Harness) {
    recover(h, json!({"type":"provider.rate-limit","status":429,"message":"Chat quota exhausted"})).await;
}

#[tokio::test]
async fn copilot_do_not_reactivate_chat_exhausted_account() {
    let h = setup(COPILOT, "gpt-5").await;
    let reset = now_ms() + 3_600_000;
    reply(&h, "A", 200, copilot(0, 80, reset));
    reply(&h, "B", 200, copilot(80, 80, reset));
    chat_failure(&h).await;
    assert_eq!(active(&h), "B");
    // Only the active B premium balance changes.
    reply(&h, "B", 200, copilot(80, 0, reset));
    assert_eq!(send(&h, "gpt-5").await, "B", "A still has zero chat");
}

#[tokio::test]
async fn copilot_premium_only_does_not_restore_exhausted_chat() {
    let h = setup(COPILOT, "gpt-5").await;
    let reset = now_ms() + 3_600_000;
    reply(&h, "A", 200, copilot(0, 80, reset));
    reply(&h, "B", 200, copilot(80, 80, reset));
    chat_failure(&h).await;
    assert_eq!(active(&h), "B");
    reply(&h, "B", 200, copilot(80, 0, reset));
    reply(&h, "A", 200, premium_only(reset));
    assert_eq!(send(&h, "gpt-5").await, "B");
    let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
    assert_eq!(active(&h), "B");
    assert!((3_590_000..=3_645_000).contains(&delay));
    reply(&h, "A", 200, copilot(10, 80, reset));
    assert_eq!(send(&h, "gpt-5").await, "A");
}

#[tokio::test]
async fn copilot_undated_chat_uses_the_failure_deadline_across_partial_reads() {
    let h = setup(COPILOT, "gpt-5").await;
    let start = now_ms();
    let mut usage = copilot(0, 80, start + 7_200_000);
    usage["quota_snapshots"]["chat"].as_object_mut().unwrap().remove("quota_reset_at");
    reply(&h, "A", 200, usage.clone());
    reply(&h, "B", 200, copilot(80, 80, start + 7_200_000));
    recover(
        &h,
        json!({"type":"provider.rate-limit","status":429,"message":"Chat quota exhausted","retryAfterMs":3600000}),
    )
    .await;
    assert_eq!(active(&h), "B");
    let latest = now_ms() + 3_600_000;
    usage["quota_snapshots"].as_object_mut().unwrap().remove("chat");
    reply(&h, "A", 200, usage);
    reply(&h, "B", 200, copilot(80, 0, start + 7_200_000));
    assert_eq!(send(&h, "gpt-5").await, "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(COPILOT, "A", "", start + 3_599_999));
    assert!(!marks.has(COPILOT, "A", "", latest));
}

#[tokio::test]
async fn copilot_current_still_exhausted_when_only_b_chat_recovers() {
    let h = setup(COPILOT, "gpt-5").await;
    let reset = now_ms() + 3_600_000;
    for id in ["A", "B"] {
        reply(&h, id, 200, copilot(0, 80, reset));
    }
    chat_failure(&h).await;
    assert_eq!(active(&h), "A");
    reply(&h, "B", 200, copilot(80, 80, reset));
    assert_eq!(send(&h, "gpt-5").await, "B", "B has recovered, A has not");
}

#[tokio::test]
async fn copilot_can_reactivate_when_chat_recovers() {
    let h = setup(COPILOT, "gpt-5").await;
    let reset = now_ms() + 3_600_000;
    reply(&h, "A", 200, copilot(0, 80, reset));
    reply(&h, "B", 200, copilot(80, 80, reset));
    chat_failure(&h).await;
    assert_eq!(active(&h), "B");
    reply(&h, "B", 200, copilot(80, 0, reset));
    reply(&h, "A", 200, copilot(10, 80, reset));
    assert_eq!(send(&h, "gpt-5").await, "A");
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, copilot(80, 80, reset));
    assert_eq!(send(&h, "gpt-5").await, "A");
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

async fn marked_claude(full: &str) -> Harness {
    claude_failure(full, "provider.quota").await
}

async fn claude_failure(full: &str, kind: &str) -> Harness {
    let h = setup(CLAUDE, SONNET).await;
    let reset = now_ms() + 3_600_000;
    reply(&h, "A", 200, claude(full, reset));
    reply(&h, "B", 200, claude("sonnet", reset));
    recover(&h, json!({"type":kind})).await;
    assert_eq!(active(&h), "A");
    reply(&h, "B", 200, claude("", reset));
    h
}

#[tokio::test]
async fn account_budget_survives_a_simultaneous_sonnet_limit() {
    let h = claude_failure("sonnet", "provider.budget-limit").await;
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, OPUS).await, "B");
}

#[tokio::test]
async fn model_budget_survives_session_recovery() {
    let h = claude_failure("session", "provider.model-budget-limit").await;
    reply(&h, "A", 200, json!({"limits":[{"kind":"session","percent":20}]}));
    assert_eq!(send(&h, OPUS).await, "A");
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, SONNET).await, "B");
}

#[tokio::test]
async fn shared_and_model_limits_expire_independently() {
    let h = setup(CLAUDE, SONNET).await;
    let reset = now_ms() + 3_600_000;
    let mut both = claude("sonnet", reset);
    both["limits"][0] = json!({"kind":"session","percent":100,"resets_at":reset - 600_000});
    reply(&h, "A", 200, both);
    reply(&h, "B", 200, claude("sonnet", reset));
    recover(&h, json!({"type":"provider.quota"})).await;
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(CLAUDE, "A", OPUS, reset - 600_001));
    assert!(!marks.has(CLAUDE, "A", OPUS, reset - 600_000));
    assert!(marks.has(CLAUDE, "A", SONNET, reset - 1));
    assert!(!marks.has(CLAUDE, "A", SONNET, reset));
}

#[tokio::test]
async fn retry_waits_for_both_the_budget_and_the_measured_limit() {
    let h = setup(CLAUDE, SONNET).await;
    let reset = now_ms() + 3_600_000;
    reply(&h, "A", 200, claude("sonnet", reset));
    reply(&h, "B", 200, claude("session", reset + 7_200_000));
    let delay = retry_delay(&h, json!({"type":"provider.budget-limit","retryAfterMs":7200000})).await;
    assert!((7_190_000..=7_245_000).contains(&delay), "{delay}");
    reply(&h, "A", 200, json!({"limits":[{"kind":"session","percent":20}]}));
    reply(&h, "B", 200, claude("", reset));
    assert_eq!(send(&h, OPUS).await, "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(CLAUDE, "A", OPUS, reset + 3_599_999));
    assert!(!marks.has(CLAUDE, "A", OPUS, now_ms() + 7_200_000));
}

#[tokio::test]
async fn global_limits_only_recover_on_their_own_reading() {
    for (full, other) in [("weekly_all", "session"), ("session", "weekly_all")] {
        let h = marked_claude(full).await;
        reply(&h, "A", 200, json!({"limits":[{"kind":other,"percent":20}]}));
        assert_eq!(send(&h, OPUS).await, "B", "{full}");
        let reset = now_ms() + 3_600_000;
        reply(&h, "B", 200, claude("session", reset));
        assert_eq!(send(&h, SONNET).await, "B", "{full} as candidate");
        reply(&h, "A", 200, json!({"limits":[{"kind":full,"percent":20}]}));
        assert_eq!(send(&h, SONNET).await, "A", "{full} recovered");
    }
}

#[tokio::test]
async fn opus_unknown_should_not_inherit_sonnet_exhaustion() {
    let h = marked_claude("sonnet").await;
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, OPUS).await, "A", "Opus never exhausted");
}

#[tokio::test]
async fn opus_available_should_not_clear_sonnet_exhaustion() {
    let h = marked_claude("sonnet").await;
    assert_eq!(send(&h, OPUS).await, "A");
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, SONNET).await, "B", "Sonnet still marked before reset");
}

#[tokio::test]
async fn opus_can_use_a_candidate_that_is_still_out_of_sonnet() {
    let h = setup(CLAUDE, SONNET).await;
    let reset = now_ms() + 3_600_000;
    reply(&h, "A", 200, claude("sonnet", reset));
    reply(&h, "B", 200, claude("opus", reset));
    recover(&h, json!({"type":"provider.quota"})).await;
    assert_eq!(active(&h), "B");
    assert_eq!(send(&h, OPUS).await, "A");
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, SONNET).await, "B");
}

#[tokio::test]
async fn sonnet_rotation_remembers_opus_even_if_the_next_read_omits_it() {
    let h = setup(CLAUDE, SONNET).await;
    let reset = now_ms() + 3_600_000;
    reply(&h, "A", 200, claude("sonnet", reset));
    reply(&h, "B", 200, claude("opus", reset));
    recover(&h, json!({"type":"provider.quota"})).await;
    assert_eq!(active(&h), "B");
    reply(&h, "B", 200, json!({"limits":[{"kind":"session","percent":20}]}));
    assert_eq!(send(&h, SONNET).await, "B");
    assert_eq!(send(&h, OPUS).await, "A");
    reply(&h, "A", 200, claude("opus", reset));
    reply(&h, "B", 200, claude("", reset));
    assert_eq!(send(&h, OPUS).await, "B");
}

#[tokio::test]
async fn same_sonnet_unknown_still_rotates_without_opus_read() {
    let h = marked_claude("sonnet").await;
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, SONNET).await, "B");
}

#[tokio::test]
async fn same_sonnet_recovery_clears_own_mark() {
    let h = marked_claude("sonnet").await;
    reply(&h, "A", 200, claude("", now_ms() + 3_600_000));
    assert_eq!(send(&h, SONNET).await, "A");
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, SONNET).await, "A");
}

#[tokio::test]
async fn account_wide_limits_apply_to_unknown_opus() {
    for full in ["session", "weekly_all"] {
        let h = marked_claude(full).await;
        reply(&h, "A", 503, json!({}));
        assert_eq!(send(&h, OPUS).await, "B", "{full}");
    }
}

async fn observe_failure(kind: &str) -> Harness {
    let h = setup(CLAUDE, SONNET).await;
    let service = &h.app.provider_usage.accounts;
    let now = now_ms();
    service.observe_event(
        &h.app,
        &h.endpoint,
        &json!({
            "type":"session.step.started","created":now-1000,
            "data":{"sessionID":"ses_test","model":{"providerID":CLAUDE,"id":SONNET}}
        }),
    );
    let failure = crate::provider_usage::quota_marks::parse_quota_failure(&json!({
        "type":"session.step.failed","created":now,
        "data":{"sessionID":"ses_test","error":{"type":kind,"retryAfterMs":3600000}}
    }))
    .unwrap();
    assert!(service.mark_quota_failure(&h.app, &h.endpoint, &failure).await);
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, claude("", now + 3_600_000));
    h
}

#[tokio::test]
async fn structured_model_failure_observer_preserves_model_boundary() {
    let h = observe_failure("provider.model-budget-limit").await;
    assert_eq!(send(&h, OPUS).await, "A", "model-only event on Sonnet");
    assert_eq!(send(&h, SONNET).await, "B");
}

#[tokio::test]
async fn structured_account_budget_applies_across_models() {
    let h = observe_failure("provider.budget-limit").await;
    assert_eq!(send(&h, OPUS).await, "B");
}

#[tokio::test]
async fn recovering_global_window_does_not_clear_a_missing_model_window() {
    let h = setup(CLAUDE, SONNET).await;
    let reset = now_ms() + 3_600_000;
    let mut both = claude("sonnet", reset);
    both["limits"][0]["percent"] = json!(100);
    reply(&h, "A", 200, both);
    reply(&h, "B", 200, claude("sonnet", reset));
    recover(&h, json!({"type":"provider.quota"})).await;
    assert_eq!(active(&h), "A");
    reply(&h, "B", 200, claude("", reset));
    reply(&h, "A", 200, json!({"limits":[{"kind":"session","percent":20,"resets_at":reset}]}));
    assert_eq!(send(&h, OPUS).await, "A");
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, OPUS).await, "A");
    assert_eq!(send(&h, SONNET).await, "B");
}

#[tokio::test]
async fn regression_chat_failure_survives_missing_usage_and_partial_recovery() {
    for status in [200, 503] {
        let h = setup(COPILOT, "gpt-5").await;
        let reset = now_ms() + 2 * HOUR;
        reply(&h, "A", status, if status == 200 { copilot(0, 80, reset) } else { json!({}) });
        reply(&h, "B", 200, copilot(80, 80, reset));
        let error =
            json!({"type":"provider.rate-limit","status":429,"message":"Chat quota exhausted","retryAfterMs":HOUR});
        assert_eq!(retry_delay(&h, error).await, 250);
        assert_eq!(active(&h), "B");
        reply(&h, "B", 200, copilot(80, 0, reset));
        reply(&h, "A", 200, premium_only(reset));
        assert_eq!(send(&h, "gpt-5").await, "B", "initial Usage status {status}");
        let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
        let expected = if status == 200 { 2 * HOUR } else { HOUR };
        assert!((expected - 10_000..=expected + 45_000).contains(&delay), "{delay}");
        reply(&h, "A", 200, copilot(80, 80, reset));
        assert_eq!(send(&h, "gpt-5").await, "A");
    }
}

#[tokio::test]
async fn regression_model_budget_deadline_is_independent_of_weekly_usage() {
    for kind in ["session", "weekly_scoped"] {
        let h = setup(CLAUDE, SONNET).await;
        let start = now_ms();
        let available = |kind: &str| json!({"limits":[{"kind":kind,"percent":20,"scope":{"model":{"display_name":"Claude Sonnet"}}}]});
        reply(&h, "A", 200, available("weekly_scoped"));
        reply(&h, "B", 200, claude("", start + HOUR));
        let error = json!({"type":"provider.model-budget-limit","retryAfterMs":2 * HOUR});
        assert_eq!(retry_delay(&h, error).await, 250);
        assert_eq!(active(&h), "B");
        reply(&h, "B", 200, claude("session", start + 3 * HOUR));
        reply(&h, "A", 200, available(kind));
        assert_eq!(send(&h, SONNET).await, "B", "{kind}");
        let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
        let marks = &state.inner.lock().unwrap().marks;
        assert!(marks.has(CLAUDE, "A", SONNET, start + 2 * HOUR - 1));
        assert!(!marks.has(CLAUDE, "A", SONNET, now_ms() + 2 * HOUR));
        assert!(!marks.has(CLAUDE, "A", OPUS, start));
    }
}

#[tokio::test]
async fn regression_retry_compares_active_error_deadline_with_candidate_resets() {
    for hours in [0, 3, 72] {
        let h = setup(CLAUDE, SONNET).await;
        reply(&h, "A", 503, json!({}));
        if hours == 0 {
            reply(&h, "B", 403, json!({}));
        } else {
            reply(&h, "B", 200, claude("session", now_ms() + hours * HOUR));
        }
        let delay = retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":HOUR})).await;
        assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "B +{hours}h: {delay}");
        assert_eq!(active(&h), "A");
    }
}

#[tokio::test]
async fn regression_measured_resets_outlive_the_reactive_recheck() {
    for age in [23, 25] {
        for (provider, model, limit) in [(CLAUDE, SONNET, Limit::Weekly), (COPILOT, "gpt-5", Limit::Chat)] {
            let h = setup(provider, model).await;
            let start = now_ms() - age * HOUR;
            let reset = start + 72 * HOUR;
            let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
            {
                let marks = &mut state.inner.lock().unwrap().marks;
                marks.mark_until(provider, "B", limit, Some(reset), None, start);
                marks.mark_until(provider, "A", Limit::Scope(String::new()), Some(reset), None, start);
                assert!(!marks.has(provider, "A", model, start + 24 * HOUR));
            }
            if provider == CLAUDE {
                reply(&h, "A", 200, claude("session", reset));
                reply(&h, "B", 503, json!({}));
            } else {
                reply(&h, "A", 200, copilot(80, 0, reset));
                reply(&h, "B", 200, premium_only(reset));
            }
            assert_eq!(send(&h, model).await, "A", "{provider} after {age}h");
            let marks = &state.inner.lock().unwrap().marks;
            assert!(marks.has(provider, "B", model, reset - 1));
            assert!(!marks.has(provider, "B", model, reset));
        }
    }
}

#[tokio::test]
async fn regression_sonnet_versions_agree_across_display_selection_and_cached_marks() {
    let versions = [(SONNET, "Claude Sonnet 4"), ("claude-sonnet-4-5", "Claude Sonnet 4.5")];
    for (model, _) in versions {
        let h = setup(CLAUDE, model).await;
        let limits: Vec<_> = versions
            .iter()
            .map(|(id, name)| {
                json!({"kind":"weekly_scoped","scope":{"model":{"display_name":name}},
                   "percent":if *id == model { 20 } else { 100 }})
            })
            .collect();
        reply(&h, "A", 200, json!({"limits":limits}));
        reply(&h, "B", 200, claude("", now_ms() + HOUR));
        let http = h.app.provider_usage.http();
        let mut usage =
            subscriptions::claude_fresh(&json!({"anthropic":{"type":"oauth","access":"A"}}), http).await.unwrap();
        include_model_windows(&mut usage, Some(model));
        assert_eq!(usage.windows["7d"]["usedPercent"].as_f64(), Some(20.0));
        let entry = h.state.lock().unwrap().entries[0].clone();
        let cred = build_credential(adapter(CLAUDE).unwrap(), &entry, now_ms()).unwrap();
        let read = read_credential_quota(&h.app.provider_usage, &cred, http, Some(model)).await;
        assert_eq!(read.outcome.state, ReadState::Available, "{model}");
        assert_eq!(send(&h, model).await, "A");
        let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
        for (id, _) in versions {
            assert_eq!(state.inner.lock().unwrap().marks.has(CLAUDE, "A", id, now_ms()), id != model);
        }
        reply(&h, "A", 503, json!({}));
        assert_eq!(send(&h, model).await, "A");
    }
}

#[tokio::test]
async fn review_undated_mark_does_not_hide_the_active_retry_hint() {
    let h = setup(CLAUDE, SONNET).await;
    reply(&h, "A", 200, json!({"limits":[{"kind":"weekly_all","percent":100}]}));
    reply(&h, "B", 200, claude("session", now_ms() + 72 * HOUR));
    assert_eq!(send(&h, SONNET).await, "A");
    reply(&h, "A", 503, json!({}));
    let delay = retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":HOUR})).await;
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
}

#[tokio::test]
async fn review_undated_reread_keeps_the_measured_weekly_reset() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(&h, "A", 200, claude("weekly_all", start + 72 * HOUR));
    reply(&h, "B", 200, claude("session", start + 3 * HOUR));
    assert_eq!(send(&h, SONNET).await, "A");
    reply(
        &h,
        "A",
        200,
        json!({"limits":[
            {"kind":"weekly_all","percent":100},
            {"kind":"session","percent":100,"resets_at": start + HOUR}
        ]}),
    );
    let delay = retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":HOUR})).await;
    assert!((3 * HOUR - 10_000..=3 * HOUR + 45_000).contains(&delay), "{delay}");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    assert!(state.inner.lock().unwrap().marks.has(CLAUDE, "A", OPUS, start + 72 * HOUR - 1));
}

#[tokio::test]
async fn review_exact_sonnet_overrides_the_family_only_for_its_version() {
    let h = setup(CLAUDE, SONNET).await;
    reply(
        &h,
        "A",
        200,
        json!({"limits":[
            {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Sonnet"}},"percent":100},
            {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Sonnet 4"}},"percent":20}
        ]}),
    );
    reply(&h, "B", 200, claude("", now_ms() + HOUR));
    let http = h.app.provider_usage.http();
    let mut usage =
        subscriptions::claude_fresh(&json!({"anthropic":{"type":"oauth","access":"A"}}), http).await.unwrap();
    include_model_windows(&mut usage, Some(SONNET));
    assert_eq!(usage.windows["7d"]["usedPercent"].as_f64(), Some(20.0));
    assert_eq!(send(&h, SONNET).await, "A");
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, SONNET).await, "A");
    assert_eq!(send(&h, "claude-sonnet-4-5").await, "B");
}

#[tokio::test]
async fn review_undated_chat_inherits_the_chat_failure_deadline() {
    let h = setup(COPILOT, "gpt-5").await;
    let start = now_ms();
    let reset = start + 3 * HOUR;
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, copilot(80, 80, reset));
    let error = json!({"type":"provider.rate-limit","status":429,"message":"Chat quota exhausted","retryAfterMs":HOUR});
    assert_eq!(retry_delay(&h, error).await, 250);
    let latest = now_ms() + HOUR;
    let mut usage = copilot(0, 80, reset);
    usage["quota_snapshots"]["chat"].as_object_mut().unwrap().remove("quota_reset_at");
    reply(&h, "A", 200, usage);
    reply(&h, "B", 200, copilot(80, 0, reset));
    assert_eq!(send(&h, "gpt-5").await, "B");
    reply(&h, "A", 200, premium_only(reset));
    assert_eq!(send(&h, "gpt-5").await, "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(COPILOT, "A", "", start + HOUR - 1));
    assert!(!marks.has(COPILOT, "A", "", latest));
}

#[tokio::test]
async fn review_global_read_recovers_generic_failure_only() {
    let h = setup(CLAUDE, SONNET).await;
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, claude("", now_ms() + HOUR));
    assert_eq!(retry_delay(&h, json!({"type":"provider.quota"})).await, 250);
    reply(&h, "B", 200, claude("session", now_ms() + HOUR));
    reply(&h, "A", 200, json!({"five_hour":{"utilization":20}}));
    assert_eq!(send(&h, SONNET).await, "B");
    let global = json!({"five_hour":{"utilization":20},"seven_day":{"utilization":20}});
    reply(&h, "A", 200, global.clone());
    assert_eq!(send(&h, SONNET).await, "A");
    let h = marked_claude("sonnet").await;
    reply(&h, "A", 200, global);
    assert_eq!(send(&h, SONNET).await, "B");
}

#[tokio::test]
async fn review_unrelated_gauges_do_not_reset_undated_budgets() {
    for kind in ["provider.model-budget-limit", "provider.budget-limit"] {
        let h = setup(CLAUDE, SONNET).await;
        let start = now_ms();
        reply(&h, "A", 200, claude("", start + HOUR));
        reply(&h, "B", 200, claude("", start + HOUR));
        assert_eq!(retry_delay(&h, json!({"type":kind})).await, 250);
        reply(&h, "B", 200, claude("session", start + HOUR));
        assert_eq!(send(&h, SONNET).await, "B", "{kind}");
        let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
        let marks = &state.inner.lock().unwrap().marks;
        assert!(marks.has(CLAUDE, "A", SONNET, start + 24 * HOUR - 1));
        assert!(!marks.has(CLAUDE, "A", SONNET, now_ms() + 24 * HOUR));
    }
}

#[tokio::test]
async fn reconcile_missing_chat_prefers_its_measured_reset_to_a_later_hint() {
    let h = setup(COPILOT, "gpt-5").await;
    let reset = now_ms() + HOUR;
    reply(&h, "A", 200, copilot(0, 80, reset));
    reply(&h, "B", 403, json!({}));
    assert_eq!(send(&h, "gpt-5").await, "A");
    reply(&h, "A", 200, premium_only(reset));
    let error = json!({"status":429,"message":"Chat quota exhausted","retryAfterMs":72 * HOUR});
    let delay = retry_delay(&h, error).await;
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(COPILOT, "A", "", reset - 1));
    assert!(!marks.has(COPILOT, "A", "", reset));
}

#[tokio::test]
async fn reconcile_concurrent_opus_rotation_retries_on_recovered_sonnet() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    h.app.provider_usage.accounts.observe_event(
        &h.app,
        &h.endpoint,
        &json!({
            "type":"session.step.started","created":start-1000,
            "data":{"sessionID":"ses_test","model":{"providerID":CLAUDE,"id":SONNET}}
        }),
    );
    reply(&h, "A", 200, claude("session", start + 72 * HOUR));
    reply(&h, "B", 200, claude("sonnet", start + 72 * HOUR));
    h.state.lock().unwrap().model_id = OPUS.into();
    before_send(&h.app, &h.endpoint, &h.principal, "ses_other", |_| async { true }).await.unwrap();
    assert_eq!(active(&h), "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    assert!(state.inner.lock().unwrap().marks.has(CLAUDE, "B", SONNET, now_ms()));
    h.state.lock().unwrap().model_id = SONNET.into();
    reply(&h, "B", 200, claude("", start + HOUR));
    assert_eq!(retry_delay(&h, json!({"type":"provider.quota"})).await, 250);
    assert_eq!(active(&h), "B");
    assert!(!state.inner.lock().unwrap().marks.has(CLAUDE, "B", SONNET, now_ms()));
}

fn sonnet_limits(start: u64, exact_percent: u32) -> Value {
    json!({"limits":[
        {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Sonnet"}},"percent":100,"resets_at":start+72*HOUR},
        {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Sonnet 4"}},"percent":exact_percent,"resets_at":start+HOUR}
    ]})
}

#[tokio::test]
async fn reconcile_exact_reset_precedes_family_before_combining_session() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(&h, "A", 200, sonnet_limits(start, 100));
    reply(&h, "B", 200, claude("session", start + 3 * HOUR));
    assert_eq!(send(&h, SONNET).await, "A");
    let mut partial = sonnet_limits(start, 100);
    partial["limits"].as_array_mut().unwrap().pop();
    reply(&h, "A", 200, partial.clone());
    let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
    partial["limits"].as_array_mut().unwrap().push(json!({"kind":"session","percent":100,"resets_at":start+2*HOUR}));
    reply(&h, "A", 200, partial);
    let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
    assert!((2 * HOUR - 10_000..=2 * HOUR + 45_000).contains(&delay), "{delay}");
}

#[tokio::test]
async fn reconcile_confirmed_failure_retires_stale_positive_override() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    let mut usage = sonnet_limits(start, 20);
    reply(&h, "A", 200, usage.clone());
    reply(&h, "B", 200, claude("", start + HOUR));
    assert_eq!(send(&h, SONNET).await, "A");
    usage["limits"].as_array_mut().unwrap().pop();
    reply(&h, "A", 200, usage);
    assert_eq!(retry_delay(&h, json!({"type":"provider.quota"})).await, 250);
    assert_eq!(active(&h), "B");
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, claude("session", start + HOUR));
    assert_eq!(send(&h, SONNET).await, "B");
    reply(&h, "A", 200, sonnet_limits(start, 20));
    assert_eq!(send(&h, SONNET).await, "A");
}

fn chat_error(hours: u64) -> Value {
    copilot_error("Chat", hours)
}

fn copilot_error(window: &str, hours: u64) -> Value {
    json!({"type":"provider.rate-limit","status":429,"message":format!("{window} quota exhausted"),"retryAfterMs":hours*HOUR})
}

#[tokio::test]
async fn chat_deadline_replaces_an_undated_preflight_mark() {
    let h = setup(COPILOT, "gpt-5").await;
    let start = now_ms();
    let reset = start + 3 * HOUR;
    let mut usage = copilot(0, 80, reset);
    usage["quota_snapshots"]["chat"].as_object_mut().unwrap().remove("quota_reset_at");
    reply(&h, "A", 200, usage);
    reply(&h, "B", 403, json!({}));
    assert_eq!(send(&h, "gpt-5").await, "A");
    reply(&h, "A", 200, premium_only(reset));
    reply(&h, "B", 200, copilot(80, 80, reset));
    assert_eq!(retry_delay(&h, chat_error(1)).await, 250);
    let latest = now_ms() + HOUR;
    reply(&h, "B", 200, copilot(80, 0, reset));
    assert_eq!(send(&h, "gpt-5").await, "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(COPILOT, "A", "", start + HOUR - 1));
    assert!(!marks.has(COPILOT, "A", "", latest));
}

#[tokio::test]
async fn chat_deadline_uses_latest_hint_until_a_measured_reset() {
    for undated in [false, true] {
        let h = setup(COPILOT, "gpt-5").await;
        let reset = now_ms() + 2 * HOUR;
        reply(&h, "A", 503, json!({}));
        reply(&h, "B", 403, json!({}));
        assert_eq!(decision(&h, chat_error(72)).await["decision"], "stop");
        if undated {
            let mut usage = copilot(0, 80, reset);
            usage["quota_snapshots"]["chat"].as_object_mut().unwrap().remove("quota_reset_at");
            reply(&h, "A", 200, usage);
            assert_eq!(send(&h, "gpt-5").await, "A");
        }
        let delay = retry_delay(&h, chat_error(1)).await;
        assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
        let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
        assert!(!state.inner.lock().unwrap().marks.has(COPILOT, "A", "", now_ms() + HOUR));
        assert_eq!(decision(&h, chat_error(72)).await["decision"], "stop");
        reply(&h, "A", 200, copilot(0, 80, reset));
        for hours in [1, 72] {
            let delay = retry_delay(&h, chat_error(hours)).await;
            assert!((2 * HOUR - 10_000..=2 * HOUR + 45_000).contains(&delay), "{delay}");
            reply(&h, "A", 200, premium_only(reset));
        }
    }
}

#[tokio::test]
async fn chat_deadline_replacement_keeps_independent_premium_reset() {
    let h = setup(COPILOT, "gpt-5").await;
    let reset = now_ms() + 3 * HOUR;
    let mut premium = premium_only(reset);
    premium["quota_snapshots"]["premium_interactions"]["percent_remaining"] = json!(0);
    reply(&h, "A", 200, premium);
    reply(&h, "B", 403, json!({}));
    assert_eq!(decision(&h, chat_error(72)).await["decision"], "stop");
    let delay = retry_delay(&h, chat_error(1)).await;
    assert!((3 * HOUR - 10_000..=3 * HOUR + 45_000).contains(&delay), "{delay}");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(COPILOT, "A", "", reset - 1));
    assert!(!marks.has(COPILOT, "A", "", reset));
}

#[tokio::test]
async fn source_premium_updates_both_directions_without_a_measurement() {
    let h = setup(COPILOT, "gpt-5").await;
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 403, json!({}));
    for hours in [72, 1, 72] {
        let error = copilot_error("Premium", hours);
        if hours == 72 {
            assert_eq!(decision(&h, error).await["decision"], "stop");
        } else {
            let delay = retry_delay(&h, error).await;
            assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
        }
    }
}

#[tokio::test]
async fn source_premium_measurement_wins_before_or_after_a_hint() {
    for prior_hint in [true, false] {
        let h = setup(COPILOT, "gpt-5").await;
        reply(&h, "A", 503, json!({}));
        reply(&h, "B", 403, json!({}));
        if prior_hint {
            assert_eq!(decision(&h, copilot_error("Premium", 72)).await["decision"], "stop");
        }
        let reset = now_ms() + HOUR;
        reply(&h, "A", 200, copilot(80, 0, reset));
        for _ in 0..2 {
            let delay = retry_delay(&h, copilot_error("Premium", 72)).await;
            assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
            reply(&h, "A", 503, json!({}));
        }
        let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
        let marks = &state.inner.lock().unwrap().marks;
        assert!(marks.has(COPILOT, "A", "", reset - 1));
        assert!(!marks.has(COPILOT, "A", "", reset));
    }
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

async fn check_usage_precedence(cached: bool) {
    for (window, chat, premium) in [("Chat", 0, 80), ("Premium", 80, 0)] {
        for (measured, hint, other, expected) in [(1, 72, 0, 1), (72, 1, 3, 3), (1, 72, 3, 1)] {
            let h = setup(COPILOT, "gpt-5").await;
            let start = now_ms();
            reply(&h, "A", 200, copilot(chat, premium, start + measured * HOUR));
            if cached {
                prime_usage(&h).await;
                reply(&h, "A", 503, json!({}));
            } else {
                h.state.lock().unwrap().next_quota_response.insert("token A".into(), (503, json!({})));
            }
            if other == 0 {
                reply(&h, "B", 403, json!({}));
            } else {
                reply(&h, "B", 200, copilot(0, 80, start + other * HOUR));
            }
            let delay = retry_delay(&h, copilot_error(window, hint)).await;
            assert!((expected * HOUR - 10_000..=expected * HOUR + 45_000).contains(&delay), "{window}: {delay}");
            assert_eq!(active(&h), "A");
        }
    }
}

#[tokio::test]
async fn source_cached_usage_precedes_reactive_hints() {
    check_usage_precedence(true).await;
}

#[tokio::test]
async fn source_second_usage_read_after_503_precedes_reactive_hints() {
    check_usage_precedence(false).await;
}

#[tokio::test]
async fn source_usage_cannot_replace_the_other_windows_hint() {
    let h = setup(COPILOT, "gpt-5").await;
    reply(&h, "A", 200, copilot(0, 80, now_ms() + HOUR));
    prime_usage(&h).await;
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 403, json!({}));
    let delay = retry_delay(&h, copilot_error("Premium", 3)).await;
    assert!((3 * HOUR - 10_000..=3 * HOUR + 45_000).contains(&delay), "{delay}");
    let delay = retry_delay(&h, chat_error(72)).await;
    assert!((3 * HOUR - 10_000..=3 * HOUR + 45_000).contains(&delay), "{delay}");
}

#[tokio::test]
async fn source_confirmed_limit_uses_its_lagging_usage_meter() {
    let h = setup(COPILOT, "gpt-5").await;
    let mut usage = copilot(5, 1, now_ms() + HOUR);
    usage["quota_snapshots"]["premium_interactions"]["quota_reset_at"] = json!(now_ms() + 72 * HOUR);
    reply(&h, "A", 200, usage);
    prime_usage(&h).await;
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 403, json!({}));
    let error = json!({"type":"provider.quota","message":"Chat quota exhausted","retryAfterMs":72*HOUR});
    let delay = retry_delay(&h, error).await;
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
}

fn generic_error(hours: u64) -> Value {
    json!({"type":"provider.rate-limit","status":429,"message":"Quota exhausted","retryAfterMs":hours*HOUR})
}

#[tokio::test]
async fn generic_undated_claude_windows_consult_usage_before_comparing_accounts() {
    for kind in ["session", "weekly_all", "weekly_scoped"] {
        for (hint, measured, candidate, expected) in [(72, 1, 0, 1), (1, 72, 3, 3)] {
            let h = setup(CLAUDE, SONNET).await;
            let start = now_ms();
            let mut row = json!({"kind":kind,"percent":100,"scope":{"model":{"display_name":"Claude Sonnet"}}});
            let first = json!({"limits":[row]});
            h.state.lock().unwrap().next_quota_response.insert("A".into(), (200, first));
            row["resets_at"] = json!(start + measured * HOUR);
            reply(&h, "A", 200, json!({"limits":[row]}));
            if candidate == 0 {
                reply(&h, "B", 403, json!({}));
            } else {
                reply(&h, "B", 200, claude("session", start + candidate * HOUR));
            }
            let delay = retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":hint*HOUR})).await;
            assert!((expected * HOUR - 10_000..=expected * HOUR + 45_000).contains(&delay), "{kind}: {delay}");
        }
    }
}

#[tokio::test]
async fn generic_latest_hint_replaces_the_previous_one_in_both_directions() {
    for (provider, model, undated) in
        [(COPILOT, "gpt-5", false), (CLAUDE, SONNET, false), (COPILOT, "gpt-5", true), (CLAUDE, SONNET, true)]
    {
        let h = setup(provider, model).await;
        reply(&h, "A", 503, json!({}));
        reply(&h, "B", 403, json!({}));
        if undated {
            let (id, usage) = if provider == CLAUDE {
                ("A", json!({"limits":[{"kind":"session","percent":100}]}))
            } else {
                ("token A", json!({"quota_snapshots":{"chat":{"entitlement":100,"percent_remaining":0}}}))
            };
            h.state.lock().unwrap().next_quota_response.insert(id.into(), (200, usage));
        }
        for hours in [72, 1, 72] {
            let result = decision(&h, generic_error(hours)).await;
            if hours == 1 {
                assert_eq!(result["decision"], "retry", "{provider}");
                assert!((HOUR - 10_000..=HOUR + 45_000).contains(&result["delayMs"].as_u64().unwrap()));
            } else {
                assert_eq!(result["decision"], "stop", "{provider}");
            }
            let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
            assert_eq!(state.inner.lock().unwrap().marks.has(provider, "A", model, now_ms() + 2 * HOUR), hours == 72);
        }
    }
}

#[tokio::test]
async fn generic_hint_yields_to_measured_exhaustion_even_on_partial_reread() {
    for (provider, model) in [(COPILOT, "gpt-5"), (CLAUDE, SONNET)] {
        let h = setup(provider, model).await;
        reply(&h, "A", 503, json!({}));
        reply(&h, "B", 403, json!({}));
        assert_eq!(decision(&h, generic_error(72)).await["decision"], "stop");
        let reset = now_ms() + HOUR;
        reply(&h, "A", 200, if provider == COPILOT { copilot(0, 0, reset) } else { claude("session", reset) });
        for _ in 0..2 {
            let delay = retry_delay(&h, generic_error(72)).await;
            assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{provider}: {delay}");
            reply(&h, "A", 503, json!({}));
        }
        let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
        let marks = &state.inner.lock().unwrap().marks;
        assert!(marks.has(provider, "A", model, reset - 1));
        assert!(!marks.has(provider, "A", model, reset));
    }
}

#[tokio::test]
async fn generic_usage_resolves_only_the_matching_undated_window() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    let first = json!({"limits":[{"kind":"session","percent":100},{"kind":"weekly_all","percent":100,"resets_at":start+2*HOUR}]});
    h.state.lock().unwrap().next_quota_response.insert("A".into(), (200, first));
    reply(&h, "A", 200, claude("session", start + HOUR));
    reply(&h, "B", 403, json!({}));
    let delay = retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":72*HOUR})).await;
    assert!((2 * HOUR - 10_000..=2 * HOUR + 45_000).contains(&delay), "{delay}");
}

#[tokio::test]
async fn measure_undated_session_keeps_the_original_deadline_after_rotation() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, claude("", start + HOUR));
    assert_eq!(retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":HOUR})).await, 250);
    let latest = now_ms() + HOUR;
    assert_eq!(active(&h), "B");
    reply(&h, "B", 200, claude("session", start + 3 * HOUR));
    reply(
        &h,
        "A",
        200,
        json!({"limits":[
            {"kind":"session","percent":100},
            {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Opus"}},"percent":100}
        ]}),
    );
    assert_eq!(send(&h, SONNET).await, "B");
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, SONNET).await, "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(CLAUDE, "A", SONNET, start + HOUR - 1));
    assert!(!marks.has(CLAUDE, "A", SONNET, latest));
    assert!(marks.has(CLAUDE, "A", OPUS, latest));
}

#[tokio::test]
async fn measure_scope_transfer_preserves_independent_weekly_reset() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, claude("", start + HOUR));
    assert_eq!(retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":HOUR})).await, 250);
    let reset = start + 2 * HOUR;
    reply(&h, "B", 200, claude("session", start + 3 * HOUR));
    reply(
        &h,
        "A",
        200,
        json!({"limits":[
            {"kind":"session","percent":100},{"kind":"weekly_all","percent":100,"resets_at":reset}
        ]}),
    );
    assert_eq!(send(&h, SONNET).await, "B");
    reply(&h, "A", 503, json!({}));
    let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
    assert!((2 * HOUR - 10_000..=2 * HOUR + 45_000).contains(&delay), "{delay}");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    let marks = &state.inner.lock().unwrap().marks;
    assert!(marks.has(CLAUDE, "A", SONNET, reset - 1));
    assert!(!marks.has(CLAUDE, "A", SONNET, reset));
}

#[tokio::test]
async fn measure_fresh_exhaustion_confirms_only_matching_lagging_usage() {
    for (kind, other) in [("session", "weekly_all"), ("weekly_all", "session"), ("weekly_scoped", "session")] {
        for hint in [None, Some(72 * HOUR)] {
            let h = setup(CLAUDE, SONNET).await;
            let start = now_ms();
            let mut row = json!({"kind":kind,"percent":96,"resets_at":start+HOUR,
                "scope":{"model":{"display_name":"Claude Sonnet"}}});
            reply(&h, "A", 200, json!({"limits":[row, {"kind":other,"percent":99,"resets_at":start+72*HOUR}]}));
            prime_usage(&h).await;
            row["percent"] = json!(100);
            row.as_object_mut().unwrap().remove("resets_at");
            reply(&h, "A", 200, json!({"limits":[row]}));
            reply(&h, "B", 403, json!({}));
            let delay = retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":hint})).await;
            assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{kind}: {delay}");
        }
    }
}

#[tokio::test]
async fn confirm_undated_usage_stops_retry_only_for_a_full_counter() {
    for (remaining, expected) in [(0, "stop"), (4, "keep")] {
        let h = setup(COPILOT, "gpt-5").await;
        reply(&h, "A", 200, json!({"quota_snapshots":{"chat":{"entitlement":100,"percent_remaining":remaining}}}));
        reply(&h, "B", 403, json!({}));
        h.state.lock().unwrap().next_quota_response.insert("token A".into(), (503, json!({})));
        let error = json!({"type":"provider.rate-limit","status":429,"message":"Chat quota exhausted"});
        assert_eq!(decision(&h, error).await["decision"], expected);
    }
}

#[tokio::test]
async fn confirm_preflight_survives_503_and_uses_only_the_matching_lagging_meter() {
    for hint in [None, Some(72 * HOUR)] {
        for (session, expected) in [(96, "retry"), (20, "stop")] {
            let h = setup(CLAUDE, SONNET).await;
            let start = now_ms();
            reply(
                &h,
                "A",
                200,
                json!({"limits":[
                    {"kind":"session","percent":session,"resets_at":start+HOUR},
                    {"kind":"weekly_all","percent":99,"resets_at":start+3*HOUR}
                ]}),
            );
            prime_usage(&h).await;
            reply(&h, "A", 200, json!({"limits":[{"kind":"session","percent":100}]}));
            reply(&h, "B", 403, json!({}));
            assert_eq!(send(&h, SONNET).await, "A");
            reply(&h, "A", 503, json!({}));
            let result = decision(&h, json!({"type":"provider.quota","retryAfterMs":hint})).await;
            assert_eq!(result["decision"], expected, "session {session}, hint {hint:?}");
            if expected == "retry" {
                assert!((HOUR - 10_000..=HOUR + 45_000).contains(&result["delayMs"].as_u64().unwrap()));
            }
        }
    }
}

#[tokio::test]
async fn confirm_repeated_unmeasured_429_is_not_a_meter_reading() {
    let h = setup(COPILOT, "gpt-5").await;
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 403, json!({}));
    for _ in 0..2 {
        let error = json!({"type":"provider.rate-limit","status":429,"message":"Chat quota exhausted"});
        assert_eq!(decision(&h, error).await["decision"], "keep");
    }
    let mut usage = copilot(0, 80, now_ms() + HOUR);
    usage["quota_snapshots"]["chat"].as_object_mut().unwrap().remove("quota_reset_at");
    reply(&h, "A", 200, usage);
    assert_eq!(send(&h, "gpt-5").await, "A");
    reply(&h, "A", 503, json!({}));
    let error = json!({"type":"provider.rate-limit","status":429,"message":"Chat quota exhausted"});
    assert_eq!(decision(&h, error.clone()).await["decision"], "stop");
    reply(&h, "A", 200, copilot(80, 80, now_ms() + HOUR));
    assert_eq!(send(&h, "gpt-5").await, "A");
    reply(&h, "A", 503, json!({}));
    assert_eq!(decision(&h, error).await["decision"], "keep");
}
