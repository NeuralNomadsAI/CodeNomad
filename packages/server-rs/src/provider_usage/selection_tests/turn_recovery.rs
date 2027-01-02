//! Refusals seen only on the event stream.
use super::margin::{accounts, active, event, meter};
use super::*;
use crate::{provider_usage::quota_wait::Wait, shared::now_ms};
use axum::http::{Method, StatusCode as Status};
use std::sync::{Arc, atomic::Ordering};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

fn paused(h: &TestHarness, event_id: &str) {
    let data = json!({"sessionID": "ses_1", "error": {"type": "provider.quota", "status": 429}});
    event(h, event_id, "session.retry.scheduled", data);
}

#[tokio::test]
async fn a_pause_on_quota_changes_the_account() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    paused(&h, "evt_pause");
    tokio::time::timeout(Duration::from_secs(10), async {
        while active(&h) != "two" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_root_turn_failed_on_quota_is_restarted_under_one_message_id() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    // With no project open, the guarded send asks the fake daemon for nothing it lacks.
    h.app.inner.lock().unwrap().workspaces.clear();
    let failure = json!({"sessionID": "ses_1", "error": {"type": "provider.quota", "status": 429}});
    // Two reports the event dedupe cannot tell apart: both ask, with the one ID OpenCode accepts once.
    event(&h, "evt_failed", "session.execution.failed", failure.clone());
    event(&h, "evt_failed_again", "session.execution.failed", failure);
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    tokio::time::timeout(Duration::from_secs(10), async {
        while state.recoveries.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let sent = h.state.lock().unwrap().synthetics.clone();
    let ids: Vec<_> = sent.iter().map(|body| body["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["msg_2_quota", "msg_2_quota"]);
}

const SESSION: &str = "ses_1";

fn refused(h: &TestHarness) {
    let failure = json!({"sessionID": SESSION, "error": {"type": "provider.quota", "status": 429}});
    event(h, "evt_refused", "session.execution.failed", failure);
}

fn start_timer(h: &TestHarness) -> (CancellationToken, tokio::task::JoinHandle<()>) {
    let stop = CancellationToken::new();
    (stop.clone(), tokio::spawn(crate::provider_usage::quota_wait::run(h.app.clone(), stop)))
}

/// The next announcement of the waits.
async fn announced(h: &TestHarness, sub: &crate::events::Sub) -> Value {
    let next = async {
        loop {
            match h.app.events.pop(sub) {
                crate::events::Next::Frame(text) => {
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    if frame["owner"] == "quotaWaits" {
                        return frame["value"].clone();
                    }
                }
                _ => sub.ready.notified().await,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), next).await.unwrap()
}

async fn settled(h: &TestHarness) {
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    tokio::time::timeout(Duration::from_secs(10), async {
        while state.recoveries.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

/// A turn refused with all three accounts full, each announcing a reset in an hour.
async fn all_full(event_id: &str) -> (TestHarness, Wait) {
    let h = accounts([100.0, 100.0, 100.0]).await;
    h.app.inner.lock().unwrap().workspaces.clear();
    let failure = json!({"sessionID": SESSION, "error": {"type": "provider.quota", "status": 429}});
    event(&h, event_id, "session.execution.failed", failure);
    settled(&h).await;
    let wait = h.app.provider_usage.waits.get(SESSION).expect("no wait");
    (h, wait)
}

fn sent(h: &TestHarness) -> usize {
    h.state.lock().unwrap().synthetics.len()
}

#[tokio::test]
async fn every_account_full_restarts_once_at_the_reset_and_not_before() {
    let before = now_ms();
    let (h, wait) = all_full("evt_full").await;
    // The announced reset, fifteen seconds and a stagger of under thirty.
    assert!(wait.at > before + 3_600_000 && wait.at < now_ms() + 3_600_000 + 45_000, "{}", wait.at - before);
    assert_eq!(sent(&h), 0);
    meter(&h, "one", 5.0);
    h.app.provider_usage.waits.restart_server(&h.app.data);
    h.app.provider_usage.waits.wake(&h.app, wait.at - 1).await;
    assert_eq!(sent(&h), 0);
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    assert_eq!(sent(&h), 1);
    assert_eq!(h.state.lock().unwrap().synthetics[0]["metadata"]["waited"], true);
    h.app.provider_usage.waits.wake(&h.app, wait.at + 60_000).await;
    assert_eq!(sent(&h), 1);
}

#[tokio::test]
async fn an_account_free_at_the_reset_takes_over_before_the_restart() {
    let (h, wait) = all_full("evt_other").await;
    meter(&h, "two", 5.0);
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    assert_eq!((active(&h).as_str(), sent(&h)), ("two", 1));
}

#[tokio::test]
async fn accounts_still_full_at_the_reset_wait_for_the_next_one() {
    let (h, wait) = all_full("evt_still").await;
    let later = now_ms() + 2 * 3_600_000;
    for id in ["one", "two", "three"] {
        let payload = codex_usage_payload(100.0, 3 * 3_600_000);
        h.state.lock().unwrap().quota_responses.insert(format!("acct-{id}"), (200, payload));
    }
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    assert_eq!(sent(&h), 0);
    assert!(h.app.provider_usage.waits.get(SESSION).unwrap().at > later);
}

#[tokio::test]
async fn a_conversation_that_moves_or_an_account_the_user_picks_ends_the_wait() {
    for (kind, data) in [
        ("session.execution.started", json!({"sessionID": SESSION})),
        ("session.deleted", json!({"sessionID": SESSION})),
        ("session.archived", json!({"sessionID": SESSION})),
        ("credential.switched", json!({"integrationID": "openai", "credentialID": "two"})),
    ] {
        let (h, _) = all_full("evt_end").await;
        event(&h, "evt_next", kind, data);
        assert_eq!(h.app.provider_usage.waits.get(SESSION), None, "{kind}");
    }
}

/// Only an account that is ready takes the one restart.
#[tokio::test]
async fn at_the_hour_a_busy_choice_is_tried_again_and_auto_select_off_gives_up() {
    let (h, wait) = all_full("evt_busy").await;
    meter(&h, "one", 5.0);
    // The user is choosing an account.
    let choosing = h.app.provider_usage.accounts.manual_fence(&h.endpoint).await;
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    let put_off = h.app.provider_usage.waits.get(SESSION).unwrap();
    assert_eq!((put_off.at, put_off.due, sent(&h)), (wait.at + 60_000, wait.due, 0));
    drop(choosing);
    h.app.provider_usage.waits.wake(&h.app, put_off.at).await;
    assert_eq!(sent(&h), 1);

    let (h, wait) = all_full("evt_off").await;
    let off = json!({"autoSelect": {"openai": false}});
    crate::settings::patch_owner(&h.app, crate::settings::Kind::Config, "providerAccounts", off)
        .map_err(|e| e.message())
        .unwrap();
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    assert_eq!((h.app.provider_usage.waits.get(SESSION), sent(&h)), (None, 0));
}

/// A provider an extension brings has no account to change: its stopped turn waits for the reset its Usage reading
/// announces, then restarts once.
#[tokio::test]
async fn a_provider_without_accounts_waits_for_its_reset_and_restarts_once() {
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness("agy-agent", "agy-agent", vec![]).await;
    h.state.lock().unwrap().model = "gemini-neon".into();
    let reading = |used: f64, reset: u64| {
        let windows = json!({"5h": {"usedPercent": used, "resetAt": reset}});
        let output = json!({"providerName": "Antigravity Agent", "configured": true, "ok": true, "windows": windows});
        h.state.lock().unwrap().plugin_response = Some((Status::OK, json!({"output": output})));
    };
    let first = now_ms() + 3_600_000;
    reading(100.0, first);
    let failure = json!({"sessionID": SESSION, "error": {"type": "provider.quota", "status": 429}});
    event(&h, "evt_usage", "session.execution.failed", failure);
    settled(&h).await;
    let wait = h.app.provider_usage.waits.get(SESSION).expect("no wait");
    assert_eq!((wait.integration.as_str(), wait.usage_only), ("agy-agent", true));
    assert!(wait.at > first && wait.at < first + 45_000, "{}", wait.at);
    // Still spent at that hour: the next reset.
    reading(100.0, first + 3_600_000);
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    let wait = h.app.provider_usage.waits.get(SESSION).unwrap();
    assert!(sent(&h) == 0 && wait.at > first + 3_600_000);
    reading(5.0, first + 7_200_000);
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    assert_eq!((h.app.provider_usage.waits.get(SESSION), sent(&h)), (None, 1));
}

#[tokio::test]
async fn an_unreadable_quota_at_the_hour_restarts_the_turn() {
    let h = accounts([100.0, 100.0, 100.0]).await;
    h.app.inner.lock().unwrap().workspaces.clear();
    h.state.lock().unwrap().quota_responses.clear();
    let at = now_ms();
    let [integration, provider, model] = ["openai", "openai", "model-1"].map(str::to_owned);
    let waits = &h.app.provider_usage.waits;
    let mut wait =
        Wait { at, due: at, tries: 0, integration, usage_only: false, provider, model, immediate: false, write: 0 };
    drop(waits.set(&h.app, SESSION, &mut wait, waits.mark()));
    waits.wake(&h.app, at).await;
    assert_eq!(sent(&h), 1);
}

#[tokio::test]
async fn a_reset_already_passed_is_tried_less_and_less_often() {
    let (h, wait) = all_full("evt_passed").await;
    // Still ahead for the reading, behind the hour the server woke at.
    for id in ["one", "two", "three"] {
        let payload = codex_usage_payload(100.0, 1_800_000);
        h.state.lock().unwrap().quota_responses.insert(format!("acct-{id}"), (200, payload));
    }
    let mut at = wait.at;
    for minutes in [1, 2, 4, 8, 16, 30, 30] {
        h.app.provider_usage.waits.wake(&h.app, at).await;
        let next = h.app.provider_usage.waits.get(SESSION).unwrap().at;
        assert_eq!(next - at, minutes * 60_000);
        at = next;
    }
    assert_eq!(sent(&h), 0);
}

#[tokio::test]
async fn an_unreachable_opencode_is_tried_again_for_26_hours() {
    let (h, wait) = all_full("evt_down").await;
    h.state.lock().unwrap().fail_native = true;
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    assert_eq!(h.app.provider_usage.waits.get(SESSION).unwrap().at, wait.at + 60_000);
    h.app.provider_usage.waits.wake(&h.app, wait.due + 26 * 3_600_000 + 1).await;
    assert_eq!((h.app.provider_usage.waits.get(SESSION), sent(&h)), (None, 0));
}

#[tokio::test]
async fn what_arrives_while_the_refusal_is_handled_cancels_the_restart() {
    let full = [100.0; 3];
    for (used, kind, data) in [
        (full, "session.execution.interrupted", json!({"sessionID": SESSION})),
        (full, "session.archived", json!({"sessionID": SESSION})),
        (full, "session.deleted", json!({"sessionID": SESSION})),
        (full, "credential.switched", json!({"integrationID": "openai", "credentialID": "two"})),
        // Another account takes over at once: the restart is stopped on its way out.
        ([100.0, 20.0, 20.0], "session.execution.interrupted", json!({"sessionID": SESSION})),
        ([100.0, 20.0, 20.0], "credential.switched", json!({"integrationID": "openai", "credentialID": "two"})),
    ] {
        let h = accounts(used).await;
        h.app.inner.lock().unwrap().workspaces.clear();
        let failure = json!({"sessionID": SESSION, "error": {"type": "provider.quota", "status": 429}});
        // The test's one thread takes both events before the refusal is looked at.
        event(&h, "evt_refused", "session.execution.failed", failure);
        event(&h, "evt_then", kind, data);
        settled(&h).await;
        assert_eq!((h.app.provider_usage.waits.get(SESSION), sent(&h)), (None, 0), "{kind}");
    }
}

#[tokio::test]
async fn a_model_picked_while_the_refusal_is_handled_gets_no_restart_and_no_wait() {
    // Another account takes over at once, then every account full.
    for used in [[100.0, 20.0, 20.0], [100.0; 3]] {
        let h = accounts(used).await;
        h.app.inner.lock().unwrap().workspaces.clear();
        let (captured, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        h.state.lock().unwrap().credential_hold = Some((1, captured.clone(), release.clone()));
        let failure = json!({"sessionID": SESSION, "error": {"type": "provider.quota", "status": 429}});
        event(&h, "evt_refused", "session.execution.failed", failure);
        captured.notified().await;
        h.state.lock().unwrap().model = "model-2".into();
        release.notify_one();
        settled(&h).await;
        assert_eq!((h.app.provider_usage.waits.get(SESSION), sent(&h)), (None, 0), "{used:?}");
    }
}

#[tokio::test]
async fn a_second_refusal_sent_before_the_change_does_not_leave_the_new_account() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    h.app.inner.lock().unwrap().workspaces.clear();
    let (captured, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    h.state.lock().unwrap().credential_hold = Some((1, captured.clone(), release.clone()));
    let failure = json!({"sessionID": SESSION, "error": {"type": "provider.quota", "status": 429}});
    event(&h, "evt_first", "session.execution.failed", failure.clone());
    captured.notified().await;
    // The same conversation sends again and is refused while the first refusal is being dealt with.
    let step = json!({"sessionID": SESSION, "started": now_ms(), "model": {"providerID": "openai", "id": "model-1"}});
    event(&h, "evt_step", "session.step.started", step);
    event(&h, "evt_second", "session.execution.failed", failure);
    release.notify_one();
    settled(&h).await;
    assert_eq!(active(&h), "two");
}

#[tokio::test]
async fn the_waits_are_announced_and_cancelling_one_removes_it() {
    let (h, wait) = all_full("evt_shown").await;
    let sub = h.app.events.subscribe();
    let (stop, timer) = start_timer(&h);
    assert_eq!(announced(&h, &sub).await[SESSION]["at"], wait.at);
    let uri = format!("/api/quota-waits/{SESSION}");
    let (status, ..) = send_route(h.app.clone(), h.principal.clone(), Method::DELETE, &uri, None).await;
    assert_eq!(status, Status::NO_CONTENT);
    assert_eq!(announced(&h, &sub).await, json!({}));
    stop.cancel();
    timer.await.unwrap();
}

#[tokio::test]
async fn a_server_killed_while_the_account_changes_still_restarts_the_turn() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    h.app.inner.lock().unwrap().workspaces.clear();
    let (seen, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    h.state.lock().unwrap().activate_seen = Some(seen.clone());
    h.state.lock().unwrap().activate_release = Some(release.clone());
    let sub = h.app.events.subscribe();
    let (stop, timer) = start_timer(&h);
    assert_eq!(announced(&h, &sub).await, json!({}));
    refused(&h);
    seen.notified().await;
    // What a server killed now leaves behind.
    let file = h.app.data.join("quota-waits.json");
    let left = std::fs::read(&file).ok();
    release.notify_one();
    settled(&h).await;
    stop.cancel();
    timer.await.unwrap();
    // A normal switch shows no quota notice.
    while let crate::events::Next::Frame(text) = h.app.events.pop(&sub) {
        let frame: Value = serde_json::from_str(&text).unwrap();
        assert!(frame["owner"] != "quotaWaits" || frame["value"] == json!({}), "{text}");
    }
    match left {
        Some(bytes) => std::fs::write(&file, bytes).unwrap(),
        None => drop(std::fs::remove_file(&file)),
    }
    h.state.lock().unwrap().synthetics.clear();
    h.app.provider_usage.waits.restart_server(&h.app.data);
    let later = now_ms() + 120_000;
    h.app.provider_usage.waits.wake(&h.app, later).await;
    h.app.provider_usage.waits.wake(&h.app, later).await;
    assert_eq!(sent(&h), 1);
    let restart = h.state.lock().unwrap().synthetics[0].clone();
    assert_eq!((&restart["id"], &restart["metadata"]["waited"]), (&json!("msg_2_quota"), &json!(false)));
}

#[tokio::test]
async fn a_restart_that_could_not_be_sent_is_tried_again() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    h.app.inner.lock().unwrap().workspaces.clear();
    h.state.lock().unwrap().fail_synthetic = true;
    refused(&h);
    settled(&h).await;
    let wait = h.app.provider_usage.waits.get(SESSION).expect("no restart owed");
    // Put off: the notice shows it at once, with Cancel.
    let sub = h.app.events.subscribe();
    let (stop, timer) = start_timer(&h);
    assert_eq!(announced(&h, &sub).await[SESSION]["at"], wait.at);
    stop.cancel();
    timer.await.unwrap();
    h.app.provider_usage.waits.wake(&h.app, wait.at).await;
    let put_off = h.app.provider_usage.waits.get(SESSION).unwrap();
    assert_eq!(put_off.at, wait.at + 120_000);
    h.state.lock().unwrap().fail_synthetic = false;
    h.app.provider_usage.waits.wake(&h.app, put_off.at).await;
    assert_eq!((h.app.provider_usage.waits.get(SESSION), sent(&h)), (None, 1));
    assert_eq!(h.state.lock().unwrap().synthetics[0]["metadata"]["waited"], false);
}

#[tokio::test]
async fn what_the_user_does_cancels_the_restart_past_a_server_restart() {
    for (kind, data) in [
        ("session.execution.interrupted", json!({"sessionID": SESSION})),
        ("session.archived", json!({"sessionID": SESSION})),
        ("credential.switched", json!({"integrationID": "openai", "credentialID": "three"})),
    ] {
        // Waiting for the reset, and owed at once.
        for used in [[100.0; 3], [100.0, 20.0, 20.0]] {
            let h = accounts(used).await;
            h.app.inner.lock().unwrap().workspaces.clear();
            h.state.lock().unwrap().fail_synthetic = true;
            refused(&h);
            settled(&h).await;
            let sub = h.app.events.subscribe();
            let (stop, timer) = start_timer(&h);
            announced(&h, &sub).await;
            stop.cancel();
            timer.await.unwrap();
            // Killed as soon as the event's own write is done: the timer gets no turn to write.
            event(&h, "evt_then", kind, data.clone());
            let file = h.app.data.join("quota-waits.json");
            tokio::time::timeout(Duration::from_secs(10), async {
                while std::fs::read_to_string(&file).is_ok_and(|text| text.contains(SESSION)) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            h.state.lock().unwrap().fail_synthetic = false;
            h.app.provider_usage.waits.restart_server(&h.app.data);
            h.app.provider_usage.waits.wake(&h.app, now_ms() + 2 * 3_600_000).await;
            assert_eq!((h.app.provider_usage.waits.get(SESSION), sent(&h)), (None, 0), "{kind} {used:?}");
        }
    }
}

#[tokio::test]
async fn a_second_refusal_that_comes_to_nothing_keeps_the_restart_already_owed() {
    let (h, wait) = all_full("evt_first").await;
    // The account now asks to sign in again: nothing can take over.
    h.state.lock().unwrap().needs_auth.insert("one".into());
    refused(&h);
    settled(&h).await;
    assert_eq!(h.app.provider_usage.waits.get(SESSION), Some(wait));
}

#[tokio::test]
async fn a_server_killed_while_usage_is_read_waits_for_the_announced_reset() {
    let _git = crate::git::test_git_serial().await;
    let h = setup_harness("agy-agent", "agy-agent", vec![]).await;
    let (seen, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    h.state.lock().unwrap().model = "gemini-neon".into();
    h.state.lock().unwrap().plugin_hold = Some((seen.clone(), release.clone()));
    let error = json!({"type": "provider.quota", "status": 429, "retryAfterMs": 3_600_000});
    let refused_at = now_ms();
    event(&h, "evt_usage", "session.execution.failed", json!({"sessionID": SESSION, "error": error}));
    seen.notified().await;
    // What a server killed now leaves behind.
    let file = h.app.data.join("quota-waits.json");
    let left = std::fs::read(&file).expect("nothing owed on disk");
    release.notify_one();
    settled(&h).await;
    std::fs::write(&file, left).unwrap();
    h.app.provider_usage.waits.restart_server(&h.app.data);
    h.app.provider_usage.waits.wake(&h.app, refused_at + 120_000).await;
    assert_eq!(sent(&h), 0);
    h.app.provider_usage.waits.wake(&h.app, refused_at + 3_600_000 + 60_000).await;
    assert_eq!(sent(&h), 1);
    assert_eq!(h.state.lock().unwrap().synthetics[0]["metadata"]["waited"], true);
}

#[tokio::test]
async fn a_cancellation_that_cannot_be_saved_says_so_and_keeps_the_wait() {
    let (h, wait) = all_full("evt_full").await;
    let file = h.app.data.join("quota-waits.json");
    // A folder in its place refuses the write.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let uri = format!("/api/quota-waits/{SESSION}");
    let cancel = || send_route(h.app.clone(), h.principal.clone(), Method::DELETE, &uri, None);
    assert_eq!(cancel().await.0, Status::SERVICE_UNAVAILABLE);
    assert_eq!(h.app.provider_usage.waits.get(SESSION), Some(wait));
    std::fs::remove_dir(&file).unwrap();
    assert_eq!(cancel().await.0, Status::NO_CONTENT);
    assert_eq!(
        (h.app.provider_usage.waits.get(SESSION), std::fs::read_to_string(&file).unwrap().as_str()),
        (None, "{}")
    );
}

#[tokio::test]
async fn a_file_that_cannot_be_read_or_parsed_is_never_written_over() {
    let (h, wait) = all_full("evt_full").await;
    let file = h.app.data.join("quota-waits.json");
    let kept = std::fs::read(&file).unwrap();
    // It cannot be read: nothing is taken in, and a later read finds it.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    h.app.provider_usage.waits.restart_server(&h.app.data);
    assert_eq!(h.app.provider_usage.waits.get(SESSION), None);
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, &kept).unwrap();
    let sub = h.app.events.subscribe();
    let (stop, timer) = start_timer(&h);
    assert_eq!(announced(&h, &sub).await[SESSION]["at"], wait.at);
    stop.cancel();
    timer.await.unwrap();
    // It does not parse: set aside.
    std::fs::write(&file, "{broken").unwrap();
    h.app.provider_usage.waits.restart_server(&h.app.data);
    assert_eq!(std::fs::read_to_string(file.with_extension("json.unreadable")).unwrap(), "{broken");
    assert!(!file.exists());
}

#[tokio::test]
async fn a_row_written_again_is_not_the_one_read_before() {
    let (h, wait) = all_full("evt_full").await;
    let waits = &h.app.provider_usage.waits;
    // A reset wait dated by the error can have the very values of the row noted before it.
    let mut again = wait.clone();
    let _ = waits.set(&h.app, SESSION, &mut again, waits.mark()).1.await;
    let _ = waits.replace(&h.app, SESSION, &wait, None).await;
    assert!(waits.get(SESSION).is_some());
}

#[tokio::test]
async fn a_cancellation_of_a_file_that_cannot_be_read_changes_nothing() {
    let (h, wait) = all_full("evt_full").await;
    let file = h.app.data.join("quota-waits.json");
    let kept = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    h.app.provider_usage.waits.restart_server(&h.app.data);
    let cancel = async |session: &str| {
        let uri = format!("/api/quota-waits/{session}");
        send_route(h.app.clone(), h.principal.clone(), Method::DELETE, &uri, None).await.0
    };
    assert_eq!(cancel(SESSION).await, Status::SERVICE_UNAVAILABLE);
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(&file, &kept).unwrap();
    // Another cancellation reads the file: the refused one left the wait there.
    assert_eq!(cancel("ses_other").await, Status::NO_CONTENT);
    assert_eq!(h.app.provider_usage.waits.get(SESSION).map(|kept| kept.at), Some(wait.at));
    assert!(std::fs::read_to_string(&file).unwrap().contains(SESSION));
}

#[tokio::test]
async fn a_second_refusal_killed_midway_keeps_the_restart_owed_at_the_reset() {
    let (h, _) = all_full("evt_first").await;
    let (seen, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    h.state.lock().unwrap().restarted_once = true;
    h.state.lock().unwrap().quota_hold = Some((seen.clone(), release.clone()));
    let refused_at = now_ms();
    refused(&h);
    seen.notified().await;
    // What a server killed now leaves behind.
    let file = h.app.data.join("quota-waits.json");
    let left = std::fs::read(&file).unwrap();
    release.notify_one();
    settled(&h).await;
    std::fs::write(&file, left).unwrap();
    meter(&h, "one", 5.0);
    h.app.provider_usage.waits.restart_server(&h.app.data);
    h.app.provider_usage.waits.wake(&h.app, refused_at + 120_000).await;
    assert_eq!(sent(&h), 1);
}

#[tokio::test]
async fn an_event_of_a_conversation_without_a_wait_wakes_nothing() {
    let (h, _) = all_full("evt_full").await;
    let waits = &h.app.provider_usage.waits;
    waits.woken().await;
    event(&h, "evt_other", "session.archived", json!({"sessionID": "ses_other"}));
    assert!(!waits.woken().await);
    event(&h, "evt_gone", "session.archived", json!({"sessionID": SESSION}));
    assert!(waits.woken().await);
}

#[tokio::test]
async fn a_second_refusal_an_account_can_serve_restarts_after_an_immediate_restart_got_nowhere() {
    let (h, _) = all_full("evt_first").await;
    h.state.lock().unwrap().restarted_once = true;
    meter(&h, "two", 5.0);
    refused(&h);
    settled(&h).await;
    assert_eq!(sent(&h), 1);
}

#[tokio::test]
async fn a_row_the_server_has_not_read_yet_is_still_owed() {
    // The file is readable again when the refusal arrives, or still not.
    for readable in [true, false] {
        let (h, wait) = all_full("evt_first").await;
        let file = h.app.data.join("quota-waits.json");
        let kept = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        h.app.provider_usage.waits.restart_server(&h.app.data);
        let restore = || {
            std::fs::remove_dir(&file).unwrap();
            std::fs::write(&file, &kept).unwrap();
        };
        if readable {
            restore();
        }
        // Nothing comes of this refusal.
        h.state.lock().unwrap().needs_auth.insert("one".into());
        refused(&h);
        settled(&h).await;
        let owed = h.app.provider_usage.waits.get(SESSION).expect("the owed restart is gone");
        assert!(!owed.immediate);
        if readable {
            assert_eq!(owed.at, wait.at);
        }
    }
}

#[tokio::test]
async fn a_conversation_never_restarted_gets_no_wait_when_it_cannot_be_checked() {
    let h = accounts([100.0, 100.0, 100.0]).await;
    h.app.inner.lock().unwrap().workspaces.clear();
    h.state.lock().unwrap().subagent = true;
    h.state.lock().unwrap().fail_inbox = true;
    refused(&h);
    settled(&h).await;
    assert_eq!(h.app.provider_usage.waits.get(SESSION), None);
}
