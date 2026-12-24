use super::*;
use crate::provider_usage::quota_marks::{QuotaMarks, parse_quota_failure};
use crate::provider_usage::quota_recovery::{SnapshotReset, schedule_retry};

#[tokio::test]
async fn attribution_after_budget_reset_keeps_the_available_account() {
    async fn after_settle(kind: &str, delay: u64) -> String {
        let mut h = setup(CLAUDE, SONNET).await;
        // Use the production observer's 500 ms settle instead of the fixture's zero delay.
        let app = Arc::get_mut(&mut h.app).unwrap();
        Arc::get_mut(&mut app.provider_usage).unwrap().accounts = Default::default();
        let service = &h.app.provider_usage.accounts;
        let failure = parse_quota_failure(&json!({
            "type":"session.step.failed","created":now_ms(),
            "data":{"sessionID":"ses_test","error":{"type":kind,"retryAfterMs":delay}}
        }))
        .unwrap();
        let reset = failure.reset_at.unwrap();
        assert!(service.mark_quota_failure(&h.app, &h.endpoint, &failure).await);
        assert!(now_ms() >= reset);
        for id in ["A", "B"] {
            reply(&h, id, 200, claude("", now_ms() + HOUR));
        }
        send(&h, SONNET).await
    }

    let (account, model) =
        tokio::join!(after_settle("provider.budget-limit", 100), after_settle("provider.model-budget-limit", 250),);
    assert_eq!((account.as_str(), model.as_str()), ("A", "A"));
}

#[test]
fn attribution_only_marks_before_the_reported_reset() {
    let reset = 1_800_000_000_250;
    for now in [reset - 1, reset, reset + 1] {
        let mut marks = QuotaMarks::default();
        marks.mark_failure(CLAUDE, "A", Limit::Budget(SONNET.into()), Some(reset), None, now);
        marks.mark_until(CLAUDE, "B", Limit::Session, Some(reset), None, now);
        for id in ["A", "B"] {
            assert_eq!(marks.has(CLAUDE, id, SONNET, now), now < reset, "{id} at {now}");
            assert!(!marks.has(CLAUDE, id, SONNET, reset));
        }
    }
}

#[test]
fn attribution_does_not_replace_newer_marks_or_extend_undated_ones() {
    let now = 1_800_000_000_500;
    let mut marks = QuotaMarks::default();
    let budget = Limit::Budget(SONNET.into());
    marks.mark_failure(CLAUDE, "A", budget.clone(), Some(now + HOUR), None, now - 1);
    marks.mark_until(CLAUDE, "A", Limit::Weekly, Some(now + 2 * HOUR), None, now - 1);
    marks.mark_failure(CLAUDE, "A", budget, Some(now - 250), None, now);
    marks.mark_failure(CLAUDE, "A", Limit::Budget(String::new()), Some(now), None, now);
    assert!(marks.has(CLAUDE, "A", OPUS, now + 2 * HOUR - 1));
    assert!(!marks.has(CLAUDE, "A", SONNET, now + 2 * HOUR));
    marks.clear_exact(CLAUDE, "A", Limit::Weekly);
    assert!(!marks.has(CLAUDE, "A", OPUS, now));
    assert!(marks.has(CLAUDE, "A", SONNET, now + HOUR - 1));
    assert!(!marks.has(CLAUDE, "A", SONNET, now + HOUR));
    for (name, ttl) in [(Some("5 hour"), 5 * HOUR), (None, 24 * HOUR)] {
        let mut marks = QuotaMarks::default();
        let limit = Limit::Scope(String::new());
        marks.mark_failure("opencode-go", "A", limit.clone(), None, name, now);
        marks.mark_failure("opencode-go", "A", limit, Some(now + 100), name, now + 500);
        assert!(marks.has("opencode-go", "A", "", now + ttl - 1));
        assert!(!marks.has("opencode-go", "A", "", now + ttl));
    }
}

#[test]
fn elapsed_candidate_reset_during_usage_gets_the_short_retry_margin() {
    let start = 1_800_000_000_000;
    let budget = start + HOUR;
    let active = SnapshotReset { exhausted: false, reset_at: Some(budget) };
    // B was full when checked. Usage for A finishes two seconds later.
    for (offset, delay) in [(1_000, 2_000), (1_500, 2_000), (2_000, 2_000), (3_500, 3_500)] {
        let result = schedule_retry("ses_test", true, Some(start + offset), active, Some(budget), start, start + 2_000);
        assert_eq!(result, json!({"decision":"retry","delayMs":delay}), "B +{offset} ms");
    }
}

#[test]
fn elapsed_active_reset_during_usage_also_precedes_a_future_candidate() {
    let start = 1_800_000_000_000;
    let active = SnapshotReset { exhausted: true, reset_at: Some(start + 1_500) };
    let result = schedule_retry("ses_test", false, Some(start + HOUR), active, None, start, start + 2_000);
    assert_eq!(result, json!({"decision":"retry","delayMs":2_000}));
}

#[test]
fn elapsed_wait_preserves_stale_unknown_and_long_wait_rules() {
    let start = 1_800_000_000_000;
    let end = start + 2_000;
    let unknown = SnapshotReset { exhausted: false, reset_at: None };
    let schedule = |confirmed, candidate, fallback| {
        schedule_retry("ses_test", confirmed, candidate, unknown, fallback, start, end)
    };
    assert_eq!(schedule(true, Some(start - 1), Some(start))["decision"], "stop");
    assert_eq!(schedule(false, Some(start + 1_000), None)["decision"], "keep");
    assert_eq!(schedule(true, None, Some(start + 1_000)), json!({"decision":"retry","delayMs":2_000}));
    assert_reset(&schedule(true, Some(end + 26 * HOUR), None), 26, "retry");
    assert_eq!(schedule(true, Some(end + 26 * HOUR + 1), None)["decision"], "stop");
}

fn sonnet_meter(label: &str, percent: u64, reset: Option<u64>) -> Value {
    json!({"limits":[{"kind":"weekly_scoped","scope":{"model":{"display_name":label}},
        "percent":percent,"resets_at":reset}]})
}

#[tokio::test]
async fn binding_version_precedes_family_with_or_without_vendor_and_date() {
    for (model, version) in [
        (SONNET, "Sonnet 4"),
        ("claude-sonnet-4-20250514", "Sonnet 4"),
        ("claude-sonnet-4-5-20250929", "Sonnet 4.5"),
        ("claude-sonnet-4-5-20250929", "Claude Sonnet 4.5"),
    ] {
        let h = setup(CLAUDE, model).await;
        reply(&h, "A", 200, sonnet_meter(version, 100, None));
        reply(&h, "B", 403, json!({}));
        assert_eq!(send(&h, model).await, "A");
        let family = sonnet_meter("Claude Sonnet", 20, None);
        h.state.lock().unwrap().next_quota_response.insert("A".into(), (200, family));
        reply(&h, "A", 200, sonnet_meter(version, 100, Some(now_ms() + HOUR)));
        let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
        assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{model}: {delay}");

        let mut usage = sonnet_meter("Claude Sonnet", 100, Some(now_ms() + 72 * HOUR));
        usage["limits"].as_array_mut().unwrap().push(sonnet_meter(version, 20, None)["limits"][0].clone());
        reply(&h, "A", 200, usage);
        reply(&h, "B", 200, claude("", now_ms() + HOUR));
        assert_eq!(send(&h, model).await, "A", "{model}");
        reply(&h, "A", 503, json!({}));
        assert_eq!(send(&h, model).await, "A", "{model}");
        assert_eq!(send(&h, "claude-sonnet-5").await, "B");
    }
}

async fn session_failure(h: &Harness, session: &str, kind: &str, hours: u64) -> Value {
    decide_retry(
        &h.app,
        &h.endpoint,
        session,
        &h.session_record(session),
        &json!({"error":{"type":kind,"retryAfterMs":hours*HOUR}}),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await
}

/// A refusal the server holds until the reset.
fn assert_wait(result: &Value, hours: u64) {
    assert_reset(result, hours, "wait");
}

fn assert_reset(result: &Value, hours: u64, held: &str) {
    if hours > 26 {
        assert_eq!(result["decision"], "stop", "{result}");
    } else {
        assert_eq!(result["decision"], held, "{result}");
        assert!(
            (hours * HOUR - 10_000..=hours * HOUR + 45_000).contains(&result["delayMs"].as_u64().unwrap()),
            "{result}"
        );
    }
}

#[tokio::test]
async fn binding_budget_and_generic_quota_wait_for_both_sessions_in_either_order() {
    for (budget, quota) in [(1, 3), (1, 72), (3, 1), (72, 1)] {
        for reverse in [false, true] {
            let h = setup(CLAUDE, SONNET).await;
            reply(&h, "A", 503, json!({}));
            reply(&h, "B", 403, json!({}));
            let mut failures =
                [("ses_budget", "provider.budget-limit", budget), ("ses_quota", "provider.quota", quota)];
            if reverse {
                failures.reverse();
            }
            let mut expected = 0;
            for (session, kind, hours) in failures {
                expected = expected.max(hours);
                assert_wait(&session_failure(&h, session, kind, hours).await, expected);
                assert_eq!(active(&h), "A");
            }
        }
    }
}

#[tokio::test]
async fn budget_read_checks_usage_before_scheduling_the_first_budget_error() {
    for (measured, expected) in [(3, 3), (72, 72)] {
        let h = setup(CLAUDE, SONNET).await;
        reply(&h, "A", 200, claude("weekly_all", now_ms() + measured * HOUR));
        prime_usage(&h).await;
        reply(&h, "A", 503, json!({}));
        reply(&h, "B", 403, json!({}));
        assert_wait(&session_failure(&h, "ses_test", "provider.budget-limit", 1).await, expected);
        assert_eq!(active(&h), "A");
    }
}

#[tokio::test]
async fn budget_read_resolves_the_active_account_before_comparing_candidates() {
    for (budget, measured, candidate, expected) in [
        (1, None, None, 1),
        (3, Some(1), None, 3),
        (1, Some(72), Some(4), 4),
        (1, Some(3), Some(4), 3),
        (3, None, Some(2), 2),
    ] {
        let h = setup(CLAUDE, SONNET).await;
        if let Some(hours) = measured {
            reply(&h, "A", 200, claude("weekly_all", now_ms() + hours * HOUR));
            prime_usage(&h).await;
        }
        reply(&h, "A", 503, json!({}));
        if let Some(hours) = candidate {
            reply(&h, "B", 200, claude("session", now_ms() + hours * HOUR));
        } else {
            reply(&h, "B", 403, json!({}));
        }
        assert_wait(&session_failure(&h, "ses_test", "provider.model-budget-limit", budget).await, expected);
        assert_eq!(active(&h), "A");
        // The cached weekly reading is only for scheduling; Opus has no fresh exhausted window.
        reply(&h, "B", 200, claude("", now_ms() + HOUR));
        assert_eq!(send(&h, OPUS).await, "A");
    }
}

#[tokio::test]
async fn binding_usage_supersedes_only_the_quota_hint_before_account_comparison() {
    for (budget, quota, measured, expected) in [(1, 72, 2, 2), (3, 72, 1, 3), (1, 2, 72, 4)] {
        let h = setup(CLAUDE, SONNET).await;
        reply(&h, "A", 503, json!({}));
        reply(&h, "B", 403, json!({}));
        assert_wait(&session_failure(&h, "ses_budget", "provider.budget-limit", budget).await, budget);
        // The next session refreshes Usage after the failed display read's five-second cache expires.
        for cached in h.app.provider_usage.cache.lock().unwrap().iter_mut() {
            cached.expires = 0;
        }
        reply(&h, "A", 200, claude("session", now_ms() + measured * HOUR));
        prime_usage(&h).await;
        reply(&h, "A", 503, json!({}));
        reply(&h, "B", 200, claude("session", now_ms() + 4 * HOUR));
        assert_wait(&session_failure(&h, "ses_quota", "provider.quota", quota).await, expected);
        assert_eq!(active(&h), "A");
    }
}

#[tokio::test]
async fn exact_usage_can_date_a_known_full_version_despite_an_available_family() {
    for (fresh, snapshot, expected) in [
        ("Claude Sonnet", "Claude Sonnet 4", "wait"),
        ("Claude Sonnet", "Claude Sonnet", "stop"),
        ("Claude Sonnet 4", "Claude Sonnet", "stop"),
    ] {
        let h = setup(CLAUDE, SONNET).await;
        reply(&h, "A", 200, sonnet_meter("Claude Sonnet 4", 100, None));
        reply(&h, "B", 403, json!({}));
        assert_eq!(send(&h, SONNET).await, "A");
        let next = sonnet_meter(fresh, 20, None);
        h.state.lock().unwrap().next_quota_response.insert("A".into(), (200, next));
        reply(&h, "A", 200, sonnet_meter(snapshot, 100, Some(now_ms() + HOUR)));
        let result = decision(&h, json!({"type":"provider.quota"})).await;
        assert_eq!(result["decision"], expected, "{fresh}, {snapshot}");
        if expected == "wait" {
            assert!((HOUR - 10_000..=HOUR + 45_000).contains(&result["delayMs"].as_u64().unwrap()));
        }
    }
}

#[tokio::test]
async fn explicit_quota_can_use_the_same_lagging_session_meter() {
    let h = setup(CLAUDE, SONNET).await;
    reply(&h, "A", 200, json!({"five_hour":{"utilization":96,"resets_at":now_ms()+HOUR}}));
    reply(&h, "B", 403, json!({}));
    let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{delay}");
}

#[tokio::test]
async fn custom_provider_uses_plugin_for_wait_and_native_integration_for_rotation() {
    for key in ["weekly", "plan:Team"] {
        let h = setup(CLAUDE, SONNET).await;
        let reset = now_ms() + HOUR;
        {
            let mut s = h.state.lock().unwrap();
            s.provider = "custom-claude".into();
            s.plugin_usage = Some(json!({"ok":true,"configured":true,"windows":{
                (key):{"usedPercent":100,"resetAt":reset},
                "credits_balance":{"usedPercent":100,"resetAt":reset+72*HOUR}
            }}));
        }
        reply(&h, "A", 200, json!({"limits":[{"kind":"weekly_all","percent":100}]}));
        reply(&h, "B", 403, json!({}));
        let delay = retry_delay(&h, json!({"type":"provider.quota"})).await;
        assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "{key}: {delay}");
        assert_eq!(active(&h), "A");
        let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
        assert!(state.inner.lock().unwrap().marks.has(CLAUDE, "A", SONNET, reset));
        reply(&h, "B", 200, claude("", reset));
        assert_eq!(send(&h, SONNET).await, "B");
        assert_eq!(send(&h, SONNET).await, "B");
    }
}

#[tokio::test]
async fn rolling_session_expires_at_five_hours_without_shortening_reported_or_weekly_limits() {
    let h = setup(CLAUDE, SONNET).await;
    let start = now_ms();
    reply(&h, "A", 200, json!({"five_hour":{"utilization":100}}));
    reply(&h, "B", 200, claude("", start + HOUR));
    assert_eq!(send(&h, SONNET).await, "B");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    {
        let marks = &mut state.inner.lock().unwrap().marks;
        assert!(marks.has(CLAUDE, "A", SONNET, start + 5 * HOUR - 1));
        assert!(!marks.has(CLAUDE, "A", SONNET, now_ms() + 5 * HOUR));
        // Replay the preflight mark at a deterministic age for the real candidate lookup.
        let observed = now_ms() - 6 * HOUR;
        marks.mark_until(CLAUDE, "A", Limit::Session, None, None, observed);
        marks.mark_until(CLAUDE, "A", Limit::ModelWeekly(OPUS.into()), None, None, observed);
        assert!(marks.has(CLAUDE, "A", SONNET, observed + 5 * HOUR - 1));
        assert!(!marks.has(CLAUDE, "A", SONNET, observed + 5 * HOUR));
        assert!(marks.has(CLAUDE, "A", OPUS, observed + 24 * HOUR - 1));
        assert!(!marks.has(CLAUDE, "A", OPUS, observed + 24 * HOUR));
        marks.mark_until(CLAUDE, "C", Limit::Session, Some(observed + 8 * HOUR), None, observed);
        assert!(marks.has(CLAUDE, "C", SONNET, observed + 8 * HOUR - 1));
        assert!(!marks.has(CLAUDE, "C", SONNET, observed + 8 * HOUR));
    }
    reply(&h, "B", 200, claude("session", start + HOUR));
    reply(&h, "A", 503, json!({}));
    assert_eq!(send(&h, OPUS).await, "B");
    assert_eq!(send(&h, SONNET).await, "A");
}
