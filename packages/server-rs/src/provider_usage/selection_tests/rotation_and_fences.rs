use super::super::{
    quota_marks::{FailureKind, QuotaFailure},
    selection::before_send,
};
use super::*;

#[tokio::test]
async fn before_send_rotates_exhausted_codex_serializes_and_fences_manual_and_policy_changes() {
    let h = setup_harness(
        "openai",
        "openai",
        vec![
            codex_entry("one", true, "default"),
            codex_entry("two", false, "default"),
            codex_entry("three", false, "default"),
        ],
    )
    .await;
    {
        let mut s = h.state.lock().unwrap();
        s.quota_responses.insert("acct-one".into(), (200, codex_usage_payload(100.0, 3_600_000)));
        s.quota_responses.insert("acct-two".into(), (200, codex_usage_payload(20.0, 3_600_000)));
        s.quota_responses.insert("acct-three".into(), (200, codex_usage_payload(30.0, 3_600_000)));
    }

    // Disabled policy never reads credentials or activates.
    before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }).await.unwrap();
    assert!(h.state.lock().unwrap().calls.is_empty());

    // Enable policy: concurrent sends serialize so only one activation runs.
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "providerAccounts",
        json!({"autoSelect": {"openai": true}}),
    )
    .map_err(|e| e.message())
    .unwrap();
    let (r1, r2) = tokio::join!(
        before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }),
        before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }),
    );
    r1.unwrap();
    r2.unwrap();
    assert_eq!(h.state.lock().unwrap().order, vec!["two", "one", "three"]);
    assert_eq!(h.state.lock().unwrap().calls.iter().filter(|c| c.ends_with("/activate")).count(), 1);

    // Reset back to "one" active; manual fence blocks activation.
    {
        let mut s = h.state.lock().unwrap();
        s.order = vec!["one".into(), "two".into(), "three".into()];
        for e in &mut s.entries {
            e["active"] = json!(e["id"] == "one");
        }
    }
    let guard = h.app.provider_usage.accounts.manual_fence(&h.endpoint).await;
    before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }).await.unwrap();
    drop(guard);
    assert_eq!(h.state.lock().unwrap().order[0], "one");

    // Policy revision change mid-flight fences activation.
    let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app_clone = Arc::clone(&h.app);
    let checks_clone = Arc::clone(&checks);
    before_send(&h.app, &h.endpoint, &h.principal, "ses_1", move |_| {
        let app = Arc::clone(&app_clone);
        let checks = Arc::clone(&checks_clone);
        async move {
            if checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                app.provider_usage.accounts.note_policy_change();
            }
            true
        }
    })
    .await
    .unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "one");

    // Inconclusive 202 Accepted activation is treated as failed (502) and invalidates cached active.
    h.state.lock().unwrap().activate_status = Status::ACCEPTED;
    let err = before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }).await.unwrap_err();
    assert_eq!(err.0, Status::BAD_GATEWAY);
    assert_eq!(err.1.0["error"], "PROVIDER_ACCOUNT_SELECTION_FAILED");
    assert_eq!(
        h.app.provider_usage.accounts.active_at(&h.endpoint, "openai", crate::shared::now_ms() as f64 + 10.0).flatten(),
        None
    );
    {
        let mut s = h.state.lock().unwrap();
        s.activate_status = Status::NO_CONTENT;
        s.order = vec!["one".into(), "two".into(), "three".into()];
        for e in &mut s.entries {
            e["active"] = json!(e["id"] == "one");
        }
    }

    // Ambiguous activation failure returns 502 PROVIDER_ACCOUNT_SELECTION_FAILED without secret or retry.
    h.state.lock().unwrap().fail_activation = true;
    let err = before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }).await.unwrap_err();
    assert_eq!(err.0, Status::BAD_GATEWAY);
    assert_eq!(err.1.0["error"], "PROVIDER_ACCOUNT_SELECTION_FAILED");
    assert!(!err.1.0.to_string().contains("secret-provider-error"));
    assert_eq!(h.state.lock().unwrap().calls.iter().filter(|c| c.ends_with("/activate")).count(), 3);
}

#[tokio::test]
async fn reactive_go_rotation_respects_marks_definite_4xx_and_console_scope() {
    let h = setup_harness(
        "opencode-go",
        "opencode-go",
        vec![
            go_key_entry("opencode-go", "one", true),
            go_key_entry("opencode-go", "two", false),
            go_key_entry("opencode-go", "three", false),
        ],
    )
    .await;
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "providerAccounts",
        json!({"autoSelect": {"opencode-go": true}}),
    )
    .map_err(|e| e.message())
    .unwrap();

    // Unknown current quota does not rotate without a mark.
    before_send(&h.app, &h.endpoint, &h.principal, "ses_go", |_| async { true }).await.unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "one");

    // Definite 402 on "two" rules it out; "three" stays unknown (503) so reactive adapter picks "three".
    {
        let mut s = h.state.lock().unwrap();
        s.quota_responses.insert("secret-one".into(), (200, go_usage_payload(100.0)));
        s.quota_responses.insert("secret-two".into(), (402, json!({"error": "no go plan"})));
        s.quota_responses.insert("secret-three".into(), (503, json!({"error": "retry"})));
    }
    before_send(&h.app, &h.endpoint, &h.principal, "ses_go", |_| async { true }).await.unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "three");

    // Reactive failure mark rotates unknown "three" back to unmarked "one" (once "one" is unknown too).
    {
        let mut s = h.state.lock().unwrap();
        s.quota_responses.remove("secret-one");
    }
    let started = crate::shared::now_ms() as f64 + 10.0;
    h.app.provider_usage.accounts.observe_event(
        &h.app,
        &h.endpoint,
        &json!({
            "id": "evt_step_1",
            "type": "session.step.started",
            "created": started,
            "data": {"sessionID": "ses_go", "model": {"providerID": "opencode-go", "id": "m"}}
        }),
    );
    let failure = QuotaFailure {
        session_id: "ses_go".into(),
        failed_at: started + 5.0,
        kind: FailureKind::Quota,
        limit_name: Some("5 hour".into()),
        reset_at: None,
        watermark: None,
    };
    assert!(h.app.provider_usage.accounts.mark_quota_failure(&h.app, &h.endpoint, &failure).await);
    before_send(&h.app, &h.endpoint, &h.principal, "ses_go", |_| async { true }).await.unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "one");

    // Manual change clears existing marks AND fences earlier step attribution.
    tokio::time::sleep(Duration::from_millis(5)).await;
    let started2 = crate::shared::now_ms() as f64;
    tokio::time::sleep(Duration::from_millis(5)).await;
    h.app.provider_usage.accounts.observe_event(
        &h.app,
        &h.endpoint,
        &json!({
            "id": "evt_step_2",
            "type": "session.step.started",
            "created": started2,
            "data": {"sessionID": "ses_go", "model": {"providerID": "opencode-go", "id": "m"}}
        }),
    );
    let failure_before_manual = QuotaFailure {
        session_id: "ses_go".into(),
        failed_at: started2 + 1.0,
        kind: FailureKind::Quota,
        limit_name: Some("5 hour".into()),
        reset_at: None,
        watermark: None,
    };
    assert!(h.app.provider_usage.accounts.mark_quota_failure(&h.app, &h.endpoint, &failure_before_manual).await);
    let _g = h.app.provider_usage.accounts.manual_fence(&h.endpoint).await;
    drop(_g);
    // Because manual_fence cleared the mark on "one", before_send stays on "one" instead of rotating.
    before_send(&h.app, &h.endpoint, &h.principal, "ses_go", |_| async { true }).await.unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "one");
    let failure2 = QuotaFailure {
        session_id: "ses_go".into(),
        failed_at: crate::shared::now_ms() as f64,
        kind: FailureKind::Quota,
        limit_name: Some("weekly".into()),
        reset_at: None,
        watermark: None,
    };
    assert!(
        !h.app.provider_usage.accounts.mark_quota_failure(&h.app, &h.endpoint, &failure2).await,
        "manual change since step start fences attribution"
    );
}

#[tokio::test]
async fn before_send_returns_502_and_clears_active_on_stalled_activation() {
    let h = setup_harness_with_timeout(
        "openai",
        "openai",
        vec![codex_entry("one", true, "default"), codex_entry("two", false, "default")],
        Duration::from_millis(800),
    )
    .await;
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "providerAccounts",
        json!({"autoSelect": {"openai": true}}),
    )
    .map_err(|e| e.message())
    .unwrap();
    {
        let mut s = h.state.lock().unwrap();
        s.quota_responses.insert("acct-one".into(), (200, codex_usage_payload(100.0, 3_600_000)));
        s.quota_responses.insert("acct-two".into(), (200, codex_usage_payload(10.0, 3_600_000)));
    }

    // First rotation succeeds and records "two" as active in marks.
    before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }).await.unwrap();
    assert_eq!(h.state.lock().unwrap().order[0], "two");
    let now = crate::shared::now_ms() as f64 + 10.0;
    assert_eq!(h.app.provider_usage.accounts.active_at(&h.endpoint, "openai", now).flatten().as_deref(), Some("two"));

    // Flip quota so "two" is exhausted and "one" is available, then hold POST .../activate until timeout.
    let received = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = h.state.lock().unwrap();
        s.quota_responses.insert("acct-two".into(), (200, codex_usage_payload(100.0, 3_600_000)));
        s.quota_responses.insert("acct-one".into(), (200, codex_usage_payload(10.0, 3_600_000)));
        s.activate_release = Some(Arc::clone(&release));
        s.activate_received = Some(Arc::clone(&received));
        s.activate_seen = Some(Arc::clone(&seen));
    }
    let err = before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }).await.unwrap_err();
    release.notify_waiters();
    tokio::time::timeout(Duration::from_secs(2), seen.notified())
        .await
        .expect("POST .../activate must have arrived upstream");
    assert!(
        received.load(std::sync::atomic::Ordering::SeqCst),
        "timeout must have happened after POST .../activate reached upstream"
    );
    assert_eq!(err.0, Status::BAD_GATEWAY);
    assert_eq!(err.1.0["error"], "PROVIDER_ACCOUNT_SELECTION_FAILED");
    let after = crate::shared::now_ms() as f64 + 10.0;
    assert_eq!(
        h.app.provider_usage.accounts.active_at(&h.endpoint, "openai", after).flatten(),
        None,
        "timed-out activation must invalidate cached active account"
    );
}
