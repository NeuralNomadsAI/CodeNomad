use super::*;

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
