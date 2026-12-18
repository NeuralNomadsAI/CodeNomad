use super::super::{
    quota_marks::{FailureKind, Limit, parse_quota_failure, quota_mark_ttl},
    selection::{
        ReadState, adapter, adapter_for_provider, build_credential, definite_rejection, parse_codex_selection_quota,
        quota_state,
    },
    shared::{Fields, window},
};
use super::*;

#[tokio::test]
async fn audit_prefs_copilot_completions_alone_cannot_qualify_a_premium_candidate() {
    let h = setup_harness("github-copilot", "github-copilot", vec![]).await;
    let entry = json!({"integrationID":"github-copilot", "id":"two", "value":{"type":"oauth","access":"two"}});
    let candidate = build_credential(adapter("github-copilot").unwrap(), &entry, crate::shared::now_ms()).unwrap();
    let usage = &h.app.provider_usage;
    for (pool, eligible) in [("premium_interactions", true), ("completions", false), ("chat", false)] {
        let payload = json!({"quota_snapshots":{(pool):{"entitlement":100,"percent_remaining":80}}});
        h.state.lock().unwrap().quota_responses.insert("token two".into(), (200, payload));
        let read = super::super::selection::read_credential_quota(usage, &candidate, usage.http(), Some("gpt-5")).await;
        assert_eq!(read.outcome.state == ReadState::Available, eligible, "{pool}");
    }
}

#[tokio::test]
async fn audit_prefs_claude_rotation_observes_the_selected_models_weekly_limit() {
    let h = setup_harness("anthropic", "anthropic", vec![]).await;
    let entry = json!({"integrationID":"anthropic", "id":"one", "value":{"type":"oauth","access":"one"}});
    let account = build_credential(adapter("anthropic").unwrap(), &entry, crate::shared::now_ms()).unwrap();
    let limits = json!([
        {"kind":"session","percent":20},
        {"kind":"weekly_scoped","percent":100,"scope":{"model":{"display_name":"Claude Sonnet"}}}
    ]);
    h.state.lock().unwrap().quota_responses.insert("one".into(), (200, json!({"limits":limits})));
    let usage = &h.app.provider_usage;
    let read = async |model: &'static str| {
        super::super::selection::read_credential_quota(usage, &account, usage.http(), Some(model)).await.outcome.state
    };
    assert_eq!(read("claude-opus-4").await, ReadState::Available);
    assert_eq!(read("claude-sonnet-4").await, ReadState::Exhausted);
}

#[tokio::test]
async fn audit_prefs_zai_full_token_limit_survives_same_duration_credit_limit() {
    let id = "zai-coding-plan";
    let h = setup_harness(id, id, vec![]).await;
    let entry = go_key_entry(id, "one", true);
    let account = build_credential(adapter(id).unwrap(), &entry, crate::shared::now_ms()).unwrap();
    let limits = json!([
        {"type":"TOKENS_LIMIT","unit":3,"number":5,"percentage":100},
        {"type":"CREDIT_LIMIT","unit":3,"number":5,"percentage":20}
    ]);
    h.state.lock().unwrap().quota_responses.insert("secret-one".into(), (200, json!({"data":{"limits":limits}})));
    let usage = &h.app.provider_usage;
    let read = super::super::selection::read_credential_quota(usage, &account, usage.http(), None).await;
    assert_eq!(read.outcome.state, ReadState::Exhausted);
}

#[test]
fn selection_registry_parsers_and_quota_marks_match_ts_contracts() {
    // Registry scope: 11 subscription integrations (including google); Console rotates only opencode-go.
    for pay_as_you_go in ["openrouter", "deepinfra", "zai", "minimax", "deepseek", "cursor"] {
        assert!(adapter_for_provider(&json!({"id": pay_as_you_go})).is_none());
    }
    assert!(adapter("google").is_some());
    assert_eq!(
        adapter_for_provider(&json!({"id": "opencode-go", "integrationID": "opencode"})).map(|a| a.integration_id),
        Some("opencode")
    );
    assert!(adapter_for_provider(&json!({"id": "opencode", "integrationID": "opencode"})).is_none());
    assert!(adapter_for_provider(&json!({"id": "opencode-free", "integrationID": "opencode"})).is_none());
    assert_eq!(
        adapter_for_provider(&json!({"id": "alias", "integrationID": "opencode", "canonical": "opencode-go"}))
            .map(|a| a.integration_id),
        Some("opencode")
    );
    assert!(adapter("kimi").is_none());
    assert!(adapter("kimi-for-coding").is_some());

    // Strict Codex parser rejects malformed/contradictory payloads.
    let now = crate::shared::now_ms();
    assert!(parse_codex_selection_quota(&json!({}), now).is_err());
    assert!(parse_codex_selection_quota(&json!({"rate_limit": {"allowed": "yes", "primary_window": {"used_percent": 10, "limit_window_seconds": 18000, "reset_at": (now + 60_000) / 1000}}}), now).is_err());
    assert!(parse_codex_selection_quota(&json!({"rate_limit": {"allowed": false, "primary_window": {"used_percent": 10, "limit_window_seconds": 18000, "reset_at": (now + 60_000) / 1000}}}), now).is_err());
    assert!(parse_codex_selection_quota(&json!({"rate_limit": {"primary_window": {"used_percent": 10, "limit_window_seconds": 18000, "reset_at": (now - 1_000) / 1000}}}), now).is_err());
    assert!(parse_codex_selection_quota(&codex_usage_payload(40.0, 60_000), now).is_ok());

    // quota_state: monthly & monthly-code decisive, past resets unknown.
    let mut monthly = Fields::new();
    monthly.insert("monthly".into(), window(Some(100.0), None, None, None));
    assert_eq!(quota_state(&monthly, now), ReadState::Exhausted);
    let mut past = Fields::new();
    past.insert("5h".into(), window(Some(100.0), Some(18000.0), Some(1.0), None));
    assert_eq!(quota_state(&past, now), ReadState::Unknown);

    // Definite rejection statuses.
    for s in [400, 401, 402, 404, 451] {
        assert!(definite_rejection(s), "{s}");
    }
    for s in [408, 429, 500, 503] {
        assert!(!definite_rejection(s), "{s}");
    }

    // Quota failure parser & TTLs.
    let body = json!({"metadata": {"limitName": "5 hour"}}).to_string();
    let parsed = parse_quota_failure(&json!({
        "type": "session.step.failed",
        "created": 42,
        "data": {"sessionID": "ses_1", "error": {"type": "provider.quota", "response": {"body": body}}}
    }))
    .unwrap();
    assert_eq!(parsed.session_id, "ses_1");
    assert_eq!(parsed.limit_name.as_deref(), Some("5 hour"));
    assert_eq!(quota_mark_ttl(Some("5 hour")), 5 * 3_600_000);
    assert_eq!(quota_mark_ttl(Some("five_hour")), 5 * 3_600_000);
    assert_eq!(quota_mark_ttl(Some("five hour")), 5 * 3_600_000);
    assert_eq!(quota_mark_ttl(Some("weekly")), 24 * 3_600_000);
    assert_eq!(quota_mark_ttl(Some("seven_day")), 24 * 3_600_000);
    assert_eq!(quota_mark_ttl(None), 24 * 3_600_000);

    // Structured Claude Code provider.quota response bodies (rateLimitType, resetsAt, overageResetsAt).
    let reset_sec = (now + 3_600_000) / 1000;
    let parse_body = |payload: Value| {
        parse_quota_failure(&json!({
            "type": "session.step.failed",
            "created": now,
            "data": {"sessionID": "ses_claude", "error": {"type": "provider.quota", "response": {"body": payload.to_string()}}}
        }))
        .unwrap()
    };
    let five_hour = parse_body(json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": reset_sec}));
    assert_eq!(five_hour.kind, FailureKind::Session);
    assert_eq!(five_hour.limit_name.as_deref(), Some("five_hour"));
    assert_eq!(five_hour.reset_at, Some(reset_sec * 1000));
    assert_eq!(five_hour.kind.claude_limit_for("claude-sonnet-4"), Some(Limit::Session));

    let sonnet_weekly = parse_body(json!({"status": "rejected", "rateLimitType": "seven_day_sonnet"}));
    assert_eq!(sonnet_weekly.kind, FailureKind::SonnetWeekly);
    assert_eq!(sonnet_weekly.limit_name.as_deref(), Some("seven_day_sonnet"));
    assert_eq!(sonnet_weekly.kind.claude_limit_for("claude-sonnet-4"), Some(Limit::ModelWeekly("sonnet".into())));
    assert_eq!(sonnet_weekly.kind.claude_limit_for("claude-opus-4"), None);

    let opus_weekly = parse_body(json!({"status": "rejected", "rateLimitType": "seven_day_opus"}));
    assert_eq!(opus_weekly.kind, FailureKind::OpusWeekly);
    assert_eq!(opus_weekly.kind.claude_limit_for("claude-opus-4"), Some(Limit::ModelWeekly("opus".into())));

    let allowed = parse_body(json!({"status": "allowed", "rateLimitType": "five_hour"}));
    assert_eq!(allowed.kind, FailureKind::Quota);
    assert_eq!(allowed.limit_name, None);

    let overage_rejected = parse_body(json!({
        "status": "rejected",
        "rateLimitType": "overage",
        "overageStatus": "rejected",
        "overageResetsAt": reset_sec
    }));
    assert_eq!(overage_rejected.kind, FailureKind::Quota);
    assert_eq!(overage_rejected.limit_name.as_deref(), Some("overage"));
    assert_eq!(overage_rejected.reset_at, Some(reset_sec * 1000));

    let overage_allowed = parse_body(json!({
        "status": "rejected",
        "rateLimitType": "five_hour",
        "overageStatus": "allowed",
        "overageResetsAt": reset_sec
    }));
    assert_eq!(overage_allowed.kind, FailureKind::Session);
    assert_eq!(overage_allowed.reset_at, None);

    // Enterprise Copilot credential builds (eligible) but stays unread; Codex rejects token-sharing.
    let token_sharing = json!({
        "id": "ts",
        "integrationID": "openai",
        "value": {"type": "oauth", "methodID": "chatgpt-token-sharing", "access": "tok", "expires": now + 3_600_000, "metadata": {"accountID": "a"}}
    });
    assert!(build_credential(adapter("openai").unwrap(), &token_sharing, now).is_none());
}
