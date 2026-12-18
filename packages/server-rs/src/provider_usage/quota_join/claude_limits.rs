use super::*;
use crate::provider_usage::{include_model_windows, selection::read_credential_quota, subscriptions};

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

#[tokio::test]
async fn claude_agent_structured_window_targets_rejected_window_in_usage_and_resets() {
    let h = Harness::new("claude-agent", "claude-agent", SONNET, vec![]).await;
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "server",
        json!({"environmentVariables": {"CLAUDE_CODE_OAUTH_TOKEN": "host-token"}}),
    )
    .map_err(|e| e.message())
    .unwrap();

    // Rejected 5h window retries after ~1h even when 7d is lagging higher (98%).
    let start = now_ms();
    reply(
        &h,
        "host-token",
        200,
        json!({"limits":[
            {"kind":"session","percent":95,"resets_at":start + HOUR},
            {"kind":"weekly_all","percent":98,"resets_at":start + 72 * HOUR}
        ]}),
    );
    let five_hour_body = json!({
        "status": "rejected",
        "rateLimitType": "five_hour",
        "resetsAt": (start + HOUR) / 1000
    })
    .to_string();
    let delay = retry_delay(&h, json!({"type":"provider.quota","retryAfterMs":HOUR,"body":five_hour_body})).await;
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");

    // Rejected seven_day_sonnet stops even when 5h is 100% (+1h) and the Sonnet weekly meter is lagging.
    h.app.provider_usage.cache.lock().unwrap().clear();
    reply(
        &h,
        "host-token",
        200,
        json!({"limits":[
            {"kind":"session","percent":100,"resets_at":start + HOUR},
            {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Sonnet"}},"percent":90,"resets_at":start + 72 * HOUR}
        ]}),
    );
    let sonnet_body = json!({
        "status": "rejected",
        "rateLimitType": "seven_day_sonnet",
        "resetsAt": (start + 72 * HOUR) / 1000
    })
    .to_string();
    let stopped = decision(&h, json!({"type":"provider.quota","retryAfterMs":72 * HOUR,"body":sonnet_body})).await;
    assert_eq!(stopped["decision"], "stop", "{stopped}");

    // Undated seven_day_sonnet matches its lagging model meter instead of picking a higher lagging 5h meter.
    h.app.provider_usage.cache.lock().unwrap().clear();
    reply(
        &h,
        "host-token",
        200,
        json!({"limits":[
            {"kind":"session","percent":96,"resets_at":start + HOUR},
            {"kind":"weekly_scoped","scope":{"model":{"display_name":"Claude Sonnet"}},"percent":90,"resets_at":start + 72 * HOUR}
        ]}),
    );
    let undated_sonnet = json!({"status": "rejected", "rateLimitType": "seven_day_sonnet"}).to_string();
    let stopped = decision(&h, json!({"type":"provider.quota","body":undated_sonnet})).await;
    assert_eq!(stopped["decision"], "stop", "{stopped}");
}

#[tokio::test]
async fn structured_claude_window_body_scopes_multi_account_marks_when_usage_is_unavailable() {
    // five_hour applies across models (Opus and Sonnet) and expires at 5h when undated.
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, claude("", start + HOUR));
    let five_hour = json!({"status": "rejected", "rateLimitType": "five_hour"}).to_string();
    assert_eq!(retry_delay(&h, json!({"type":"provider.quota","body":five_hour})).await, 250);
    assert_eq!(active(&h), "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    {
        let marks = &state.inner.lock().unwrap().marks;
        assert!(marks.has(CLAUDE, "A", OPUS, start + 5 * HOUR - 1));
        assert!(!marks.has(CLAUDE, "A", OPUS, now_ms() + 5 * HOUR));
    }

    // seven_day_sonnet blocks Sonnet on A without blocking Opus.
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(&h, "A", 503, json!({}));
    reply(&h, "B", 200, claude("", start + HOUR));
    let sonnet = json!({
        "status": "rejected",
        "rateLimitType": "seven_day_sonnet",
        "resetsAt": (start + 2 * HOUR) / 1000
    })
    .to_string();
    assert_eq!(retry_delay(&h, json!({"type":"provider.quota","body":sonnet})).await, 250);
    assert_eq!(active(&h), "B");
    reply(&h, "B", 200, claude("opus", start + 3 * HOUR));
    assert_eq!(send(&h, OPUS).await, "A");
    assert_eq!(send(&h, SONNET).await, "B");
}

#[tokio::test]
async fn structured_claude_five_hour_lagging_meter_ignores_higher_weekly_lag() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(
        &h,
        "A",
        200,
        json!({"limits":[
            {"kind":"session","percent":96,"resets_at":start + HOUR},
            {"kind":"weekly_all","percent":98,"resets_at":start + 72 * HOUR}
        ]}),
    );
    reply(&h, "B", 403, json!({}));
    let five_hour = json!({"status": "rejected", "rateLimitType": "five_hour"}).to_string();
    let delay = retry_delay(&h, json!({"type":"provider.quota","body":five_hour})).await;
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
}
