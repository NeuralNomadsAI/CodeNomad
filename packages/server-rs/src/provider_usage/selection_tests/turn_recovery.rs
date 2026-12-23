//! Refusals seen only on the event stream.
use super::super::quota_recovery::handle_retry;
use super::margin::{accounts, active, event};
use super::*;
use std::sync::atomic::Ordering;

fn paused(h: &TestHarness, event_id: &str) {
    let data = json!({"sessionID": "ses_1", "error": {"type": "provider.quota", "status": 429}});
    event(h, event_id, "session.retry.scheduled", data);
}

#[tokio::test]
async fn a_pause_the_hook_did_not_handle_changes_the_account() {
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
async fn the_pause_of_a_hook_retry_does_not_leave_the_new_account() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    let session = json!({
        "id": "ses_1",
        "location": {"directory": h.directory},
        "model": {"providerID": "openai", "id": "model-1"}
    });
    handle_retry(&h.app, "ses_1", &session, &json!({"error": {"type": "provider.quota", "status": 429}})).await;
    assert_eq!(active(&h), "two");
    paused(&h, "evt_pause");
    // Nothing was started: a second change would leave the account the hook just chose.
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    assert_eq!(state.recoveries.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_root_turn_failed_on_quota_is_restarted_with_one_message() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    // With no project open, the guarded send asks the fake daemon for nothing it lacks.
    h.app.inner.lock().unwrap().workspaces.clear();
    let failure = json!({"sessionID": "ses_1", "error": {"type": "provider.quota", "status": 429}});
    event(&h, "evt_failed", "session.execution.failed", failure.clone());
    event(&h, "evt_failed", "session.execution.failed", failure);
    let state = h.app.provider_usage.accounts.connection_state(&h.endpoint);
    assert_eq!(state.recoveries.load(Ordering::SeqCst), 1, "the second report starts nothing");
    tokio::time::timeout(Duration::from_secs(10), async {
        while state.recoveries.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let sent = h.state.lock().unwrap().synthetics.clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["id"], "msg_2_quota");
}
