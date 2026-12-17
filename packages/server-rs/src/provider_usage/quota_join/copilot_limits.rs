use super::*;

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
