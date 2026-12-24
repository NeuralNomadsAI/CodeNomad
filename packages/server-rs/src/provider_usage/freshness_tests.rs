use super::*;
use crate::provider_usage::{quota_marks::parse_quota_failure, read_snapshot_for_session};
use crate::shared::now_ms;

const HOUR: u64 = 3_600_000;
const CLAUDE: &str = "anthropic";
const COPILOT: &str = "github-copilot";
const SONNET: &str = "claude-sonnet-4";

async fn setup_accounts(provider: &str, model: &str, ids: &[&str], auto_select: bool) -> Harness {
    let entries = ids
        .iter()
        .enumerate()
        .map(|(idx, id)| {
            json!({
                "id": id,
                "active": idx == 0,
                "integrationID": provider,
                "value": { "type": "oauth", "access": id }
            })
        })
        .collect();
    let h = Harness::new(provider, provider, model, entries).await;
    if auto_select {
        crate::settings::patch_owner(
            &h.app,
            crate::settings::Kind::Config,
            "providerAccounts",
            json!({ "autoSelect": { (provider): true } }),
        )
        .map_err(|e| e.message())
        .unwrap();
        h.app.provider_usage.accounts.note_policy_change();
    }
    h
}

fn set_active(h: &Harness, id: &str) {
    let mut s = h.state.lock().unwrap();
    s.order.retain(|item| item != id);
    s.order.insert(0, id.to_owned());
    for entry in &mut s.entries {
        entry["active"] = json!(entry["id"] == id);
    }
}

fn active_id(h: &Harness) -> String {
    h.state.lock().unwrap().order[0].clone()
}

fn set_reply(h: &Harness, key: &str, status: u16, body: Value) {
    h.state.lock().unwrap().quota_responses.insert(key.to_owned(), (status, body));
}

fn claude_session(percent: u32, reset: u64) -> Value {
    json!({ "limits": [{ "kind": "session", "percent": percent, "resets_at": reset }] })
}

async fn read_usage(h: &Harness) -> Value {
    let session = h.session_record("ses_test");
    read_snapshot_for_session(
        &h.app,
        &h.endpoint,
        "ses_test",
        session["location"]["directory"].as_str().unwrap(),
        session["model"]["providerID"].as_str().unwrap(),
        session["model"]["id"].as_str(),
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap()
}

async fn send_model(h: &Harness, model: &str) -> String {
    h.state.lock().unwrap().model_id = model.to_owned();
    before_send(&h.app, &h.endpoint, &h.principal, "ses_test", |_| async { true }).await.unwrap();
    active_id(h)
}

#[tokio::test]
async fn two_accounts_partial_success_preserves_display_cache_and_claude_fallback() {
    let h = setup_accounts(CLAUDE, SONNET, &["A", "B"], false).await;
    let reset = now_ms() + HOUR;
    set_reply(&h, "A", 200, claude_session(20, reset));
    set_reply(&h, "B", 503, json!({}));

    let first_a = read_usage(&h).await;
    assert_eq!(first_a["ok"], true);
    assert_eq!(first_a["windows"]["5h"]["usedPercent"].as_f64(), Some(20.0));

    // Failing read for B must not evict A's cached display reading.
    set_active(&h, "B");
    let failed_b = read_usage(&h).await;
    assert_eq!(failed_b["ok"], false);
    assert_eq!(h.state.lock().unwrap().quota_calls, vec!["A", "B"]);

    set_active(&h, "A");
    let cached_a = read_usage(&h).await;
    assert_eq!(cached_a["ok"], true);
    assert_eq!(cached_a["windows"]["5h"]["usedPercent"].as_f64(), Some(20.0));
    assert_eq!(h.state.lock().unwrap().quota_calls, vec!["A", "B"]);

    // Expiring the short display cache and hitting 429 on B must still preserve A's 429 fallback.
    for cached in h.app.provider_usage.cache.lock().unwrap().iter_mut() {
        cached.expires = 0;
    }
    set_reply(&h, "A", 429, json!({}));
    set_reply(&h, "B", 429, json!({}));

    set_active(&h, "B");
    assert_eq!(read_usage(&h).await["ok"], false);

    set_active(&h, "A");
    let fallback_a = read_usage(&h).await;
    assert_eq!(fallback_a["ok"], true);
    assert_eq!(fallback_a["windows"]["5h"]["usedPercent"].as_f64(), Some(20.0));
}

#[tokio::test]
async fn late_failure_for_other_account_cannot_evict_newer_cached_success() {
    let h = setup_accounts(CLAUDE, SONNET, &["A", "B"], false).await;
    let reset = now_ms() + HOUR;
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    set_reply(&h, "A", 503, json!({}));
    set_reply(&h, "B", 200, claude_session(35, reset));
    h.state.lock().unwrap().quota_hold.insert("A".into(), (Arc::clone(&entered), Arc::clone(&release)));

    let app_a = Arc::clone(&h.app);
    let endpoint_a = Arc::clone(&h.endpoint);
    let dir = h.state.lock().unwrap().directory.clone();
    let late_a = tokio::spawn(async move {
        read_snapshot_for_session(
            &app_a,
            &endpoint_a,
            "ses_a",
            &dir,
            CLAUDE,
            Some(SONNET),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified()).await.unwrap();

    // Switch to B and complete B's read while A's failing request is still in flight.
    let guard = h.app.provider_usage.accounts.manual_fence(&h.endpoint).await;
    set_active(&h, "B");
    drop(guard);

    let fresh_b = read_usage(&h).await;
    assert_eq!(fresh_b["ok"], true);
    assert_eq!(fresh_b["windows"]["5h"]["usedPercent"].as_f64(), Some(35.0));

    // Release A's late 503; B's newer cached success must remain intact even if B's upstream flips to 503.
    set_reply(&h, "B", 503, json!({}));
    release.notify_one();
    assert_eq!(late_a.await.unwrap()["ok"], false);

    let still_b = read_usage(&h).await;
    assert_eq!(still_b["ok"], true);
    assert_eq!(still_b["windows"]["5h"]["usedPercent"].as_f64(), Some(35.0));
}

#[tokio::test]
async fn manual_switch_during_inflight_read_fences_display_and_rotation() {
    // Part A: display read started on A refuses publication after manual switch to B,
    // while an unrelated manual fence that keeps A active still publishes A.
    let h = setup_accounts(CLAUDE, SONNET, &["A", "B"], false).await;
    let reset = now_ms() + HOUR;
    set_reply(&h, "A", 200, claude_session(15, reset));
    set_reply(&h, "B", 200, claude_session(60, reset));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    h.state.lock().unwrap().quota_hold.insert("A".into(), (Arc::clone(&entered), Arc::clone(&release)));

    let app_a = Arc::clone(&h.app);
    let endpoint_a = Arc::clone(&h.endpoint);
    let dir = h.state.lock().unwrap().directory.clone();
    let inflight = tokio::spawn(async move {
        read_snapshot_for_session(
            &app_a,
            &endpoint_a,
            "ses_a",
            &dir,
            CLAUDE,
            Some(SONNET),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified()).await.unwrap();

    let guard = h.app.provider_usage.accounts.manual_fence(&h.endpoint).await;
    set_active(&h, "B");
    drop(guard);
    release.notify_one();

    let stale = inflight.await.unwrap();
    assert_eq!(stale["ok"], false);
    assert_eq!(stale["windows"], json!({}));

    let current_b = read_usage(&h).await;
    assert_eq!(current_b["ok"], true);
    assert_eq!(current_b["windows"]["5h"]["usedPercent"].as_f64(), Some(60.0));

    // Unrelated manual fence leaving B active does not drop B's in-flight read.
    for cached in h.app.provider_usage.cache.lock().unwrap().iter_mut() {
        cached.expires = 0;
    }
    let entered_b = Arc::new(tokio::sync::Notify::new());
    let release_b = Arc::new(tokio::sync::Notify::new());
    h.state.lock().unwrap().quota_hold.insert("B".into(), (Arc::clone(&entered_b), Arc::clone(&release_b)));
    let app_b = Arc::clone(&h.app);
    let endpoint_b = Arc::clone(&h.endpoint);
    let dir_b = h.state.lock().unwrap().directory.clone();
    let inflight_b = tokio::spawn(async move {
        read_snapshot_for_session(
            &app_b,
            &endpoint_b,
            "ses_b",
            &dir_b,
            CLAUDE,
            Some(SONNET),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(5), entered_b.notified()).await.unwrap();
    let unrelated = h.app.provider_usage.accounts.manual_fence(&h.endpoint).await;
    drop(unrelated);
    release_b.notify_one();
    let ok_b = inflight_b.await.unwrap();
    assert_eq!(ok_b["ok"], true);
    assert_eq!(ok_b["windows"]["5h"]["usedPercent"].as_f64(), Some(60.0));

    // Part B: manual switch to C during before_send's quota read on A aborts rotation early.
    let h = setup_accounts(CLAUDE, SONNET, &["A", "B", "C"], true).await;
    set_reply(&h, "A", 200, claude_session(100, reset));
    set_reply(&h, "B", 200, claude_session(20, reset));
    set_reply(&h, "C", 200, claude_session(20, reset));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    h.state.lock().unwrap().quota_hold.insert("A".into(), (Arc::clone(&entered), Arc::clone(&release)));

    let app_s = Arc::clone(&h.app);
    let endpoint_s = Arc::clone(&h.endpoint);
    let principal_s = h.principal.clone();
    let send_task =
        tokio::spawn(
            async move { before_send(&app_s, &endpoint_s, &principal_s, "ses_test", |_| async { true }).await },
        );
    tokio::time::timeout(Duration::from_secs(5), entered.notified()).await.unwrap();

    let guard = h.app.provider_usage.accounts.manual_fence(&h.endpoint).await;
    set_active(&h, "C");
    drop(guard);
    release.notify_one();

    send_task.await.unwrap().unwrap();
    assert_eq!(active_id(&h), "C", "manual switch to C must survive in-flight rotation");
    assert_eq!(h.state.lock().unwrap().quota_calls, vec!["A"], "fenced preflight must not probe candidates");
}

#[tokio::test]
async fn incomplete_reads_preserve_confirmed_failures_across_claude_copilot_and_google() {
    // Part A: Claude generic quota failure survives a partial weekly_scoped-only read.
    let h = setup_accounts(CLAUDE, SONNET, &["A", "B"], true).await;
    let reset = now_ms() + HOUR;
    set_reply(&h, "A", 503, json!({}));
    set_reply(&h, "B", 200, claude_session(20, reset));
    let retry = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_test",
        &h.session_record("ses_test"),
        &json!({ "error": { "type": "provider.quota" } }),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(retry["decision"], "retry");
    assert_eq!(active_id(&h), "B");

    set_reply(&h, "B", 200, claude_session(100, reset));
    set_reply(
        &h,
        "A",
        200,
        json!({ "limits": [{ "kind": "weekly_scoped", "scope": { "model": { "display_name": "Claude Sonnet" } }, "percent": 20 }] }),
    );
    assert_eq!(send_model(&h, SONNET).await, "B", "partial model-only read must not clear generic quota failure");

    set_reply(
        &h,
        "A",
        200,
        json!({ "limits": [
            { "kind": "session", "percent": 20, "resets_at": reset },
            { "kind": "weekly_all", "percent": 20, "resets_at": reset }
        ] }),
    );
    assert_eq!(send_model(&h, SONNET).await, "A");

    // Part B: Copilot generic quota failure survives premium-only partial read, and recovers when
    // chat is explicitly unlimited alongside available premium.
    let h = setup_accounts(COPILOT, "gpt-5", &["A", "B"], true).await;
    let full_copilot = json!({ "quota_snapshots": {
        "chat": { "entitlement": 100, "percent_remaining": 80, "quota_reset_at": reset },
        "premium_interactions": { "entitlement": 100, "percent_remaining": 80, "quota_reset_at": reset }
    } });
    set_reply(&h, "token A", 503, json!({}));
    set_reply(&h, "token B", 200, full_copilot);
    let retry = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_test",
        &h.session_record("ses_test"),
        &json!({ "error": { "type": "provider.quota" } }),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(retry["decision"], "retry");
    assert_eq!(active_id(&h), "B");

    set_reply(
        &h,
        "token B",
        200,
        json!({ "quota_snapshots": {
            "chat": { "entitlement": 100, "percent_remaining": 80, "quota_reset_at": reset },
            "premium_interactions": { "entitlement": 100, "percent_remaining": 0, "quota_reset_at": reset }
        } }),
    );
    set_reply(
        &h,
        "token A",
        200,
        json!({ "quota_snapshots": {
            "premium_interactions": { "entitlement": 100, "percent_remaining": 80, "quota_reset_at": reset }
        } }),
    );
    assert_eq!(send_model(&h, "gpt-5").await, "B", "premium-only partial read must not clear generic Copilot failure");

    set_reply(
        &h,
        "token A",
        200,
        json!({ "quota_snapshots": {
            "chat": { "unlimited": true, "quota_reset_at": reset },
            "premium_interactions": { "entitlement": 100, "percent_remaining": 80, "quota_reset_at": reset }
        } }),
    );
    assert_eq!(send_model(&h, "gpt-5").await, "A");

    // Part C: Google Antigravity scoped failure survives an unscoped partial read, and a later 503
    // candidate read preserves its confirmed reset deadline.
    let h = Harness::new(
        "google",
        "google",
        "claude-sonnet-5",
        vec![
            google_entry("A", "antigravity", true, Some("proj-a"), false),
            google_entry("B", "antigravity", false, Some("proj-b"), false),
        ],
    )
    .await;
    h.enable_google_auto_select();
    set_reply(&h, "access-A", 200, antigravity_quota(0.8, 0.0, HOUR as i64));
    set_reply(&h, "access-B", 403, json!({}));
    let first = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_a",
        &h.session_record("ses_a"),
        &json!({ "error": { "type": "provider.quota" } }),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(first["decision"], "wait");
    assert_eq!(active_id(&h), "A");

    let gemini_only = json!({
        "groups": [{
            "displayName": "Gemini",
            "buckets": [{
                "window": "5h",
                "remainingFraction": 0.8,
                "resetTime": jiff::Timestamp::from_millisecond((now_ms() + HOUR) as i64)
                    .unwrap()
                    .to_string()
            }]
        }]
    });
    set_reply(&h, "access-A", 200, gemini_only);
    assert_eq!(send_model(&h, "custom-model").await, "A");
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    assert!(
        state.inner.lock().unwrap().marks.has("google", "A", "claude/gpt", now_ms()),
        "unscoped partial read must not clear confirmed claude/gpt mark"
    );

    set_reply(&h, "access-A", 503, json!({}));
    set_reply(&h, "access-B", 200, antigravity_quota(0.8, 0.8, HOUR as i64));
    assert_eq!(send_model(&h, "claude-sonnet-5").await, "B");

    tokio::time::sleep(Duration::from_millis(5)).await;
    state.inner.lock().unwrap().marks.step_started(
        "ses_b",
        now_ms() as f64,
        Some("google".into()),
        Some("claude-sonnet-5".into()),
    );
    set_reply(&h, "access-B", 503, json!({}));
    let second = decide_retry(
        &h.app,
        &h.endpoint,
        "ses_b",
        &h.session_record("ses_b"),
        &json!({ "error": { "type": "provider.quota" } }),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await;
    assert_eq!(active_id(&h), "B", "503 candidate read must not rotate back to marked A");
    assert_eq!(second["decision"], "retry", "503 candidate read must preserve A's confirmed reset");
    let delay = second["delayMs"].as_u64().unwrap();
    assert!((HOUR - 10_000..=HOUR + 45_000).contains(&delay), "unexpected delay: {delay}");

    // Part D: observer rejects partial (providerID without model.id) step metadata instead of splicing.
    let h = setup_accounts(CLAUDE, SONNET, &["A", "B"], true).await;
    let service = &h.app.provider_usage.accounts;
    let now = now_ms();
    service.observe_event(
        &h.app,
        &h.endpoint,
        &json!({
            "type": "session.step.started",
            "created": now - 1000,
            "data": { "sessionID": "ses_partial", "model": { "providerID": CLAUDE } }
        }),
    );
    let failure = parse_quota_failure(&json!({
        "type": "session.step.failed",
        "created": now,
        "data": { "sessionID": "ses_partial", "error": { "type": "provider.quota", "retryAfterMs": HOUR } }
    }))
    .unwrap();
    assert!(!service.mark_quota_failure(&h.app, &h.endpoint, &failure).await);
}
