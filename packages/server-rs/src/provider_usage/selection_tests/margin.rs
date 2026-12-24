//! Leaving an account before its limit at the end of each step, and a full one at send admission too.
use super::super::{
    quota_recovery::{Ask, decide_retry},
    selection::{after_step, before_send},
};
use super::*;

const ACCOUNTS: [&str; 3] = ["one", "two", "three"];

/// Three Codex accounts, "one" active, with auto-select on and `used` percent of their window spent.
pub(super) async fn accounts(used: [f64; 3]) -> TestHarness {
    let entries = ACCOUNTS.iter().map(|id| codex_entry(id, *id == "one", "default")).collect();
    let h = setup_harness("openai", "openai", entries).await;
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "providerAccounts",
        json!({"autoSelect": {"openai": true}}),
    )
    .map_err(|e| e.message())
    .unwrap();
    for (id, used) in ACCOUNTS.into_iter().zip(used) {
        meter(&h, id, used);
    }
    h
}

pub(super) fn meter(h: &TestHarness, id: &str, used: f64) {
    let payload = codex_usage_payload(used, 3_600_000);
    h.state.lock().unwrap().quota_responses.insert(format!("acct-{id}"), (200, payload));
}

pub(super) fn active(h: &TestHarness) -> String {
    h.state.lock().unwrap().order[0].clone()
}

fn hang(h: &TestHarness, id: &str) {
    h.state.lock().unwrap().quota_hang.insert(format!("acct-{id}"));
}

async fn send(h: &TestHarness) {
    before_send(&h.app, &h.endpoint, &h.principal, "ses_1", |_| async { true }).await.unwrap();
}

/// Well under the 15 s a check or a send is allowed.
async fn promptly<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), work).await.expect("waited for a silent provider")
}

pub(super) async fn refusal(h: &TestHarness) -> Value {
    let session = json!({
        "id": "ses_1",
        "location": {"directory": h.directory},
        "model": {"providerID": "openai", "id": "model-1"}
    });
    decide_retry(
        &h.app,
        &h.endpoint,
        "ses_1",
        &session,
        &json!({"error": {"type": "provider.quota", "status": 429}}),
        h.app.provider_usage.http(),
        Ask::Stopped,
    )
    .await
}

/// A step end more than a minute after the previous one.
async fn step(h: &TestHarness) -> String {
    h.app.provider_usage.accounts.expire_readings();
    after_step(&h.app, &h.endpoint, "ses_1").await;
    active(h)
}

pub(super) fn event(h: &TestHarness, id: &str, kind: &str, data: Value) {
    h.app.provider_usage.accounts.observe_event(
        &h.app,
        &h.endpoint,
        &json!({"id": id, "type": kind, "created": crate::shared::now_ms(), "data": data}),
    );
}

/// The user, in any client, makes `id` the active account.
fn pick_by_hand(h: &TestHarness, event_id: &str, id: &str) {
    {
        let mut s = h.state.lock().unwrap();
        s.order.retain(|item| item != id);
        s.order.insert(0, id.into());
        for entry in &mut s.entries {
            entry["active"] = json!(entry["id"] == id);
        }
    }
    event(h, event_id, "credential.switched", json!({"integrationID": "openai", "credentialID": id}));
}

#[tokio::test]
async fn an_account_past_the_margin_is_left_for_one_under_it() {
    let h = accounts([96.0, 97.0, 20.0]).await;
    assert_eq!(step(&h).await, "three");
    // OpenCode reporting that switch back is not a choice of the user's.
    event(&h, "evt_own", "credential.switched", json!({"integrationID": "openai", "credentialID": "three"}));
    meter(&h, "three", 96.0);
    meter(&h, "one", 20.0);
    assert_eq!(step(&h).await, "one");
}

#[tokio::test]
async fn a_send_does_not_act_on_the_margin() {
    let h = accounts([96.0, 20.0, 20.0]).await;
    // Neither a silent spare account nor an unconfirmed activation can touch this send.
    hang(&h, "two");
    h.state.lock().unwrap().activate_status = Status::ACCEPTED;
    promptly(send(&h)).await;
    assert_eq!(active(&h), "one");
    assert_eq!(h.state.lock().unwrap().quota_calls, vec!["acct-one"]);
}

#[tokio::test]
async fn a_step_end_leaves_the_account_at_the_margin_exactly() {
    assert_eq!(step(&accounts([95.0, 20.0, 20.0]).await).await, "two");
    assert_eq!(step(&accounts([94.0, 20.0, 20.0]).await).await, "one");
}

#[tokio::test]
async fn accounts_past_the_margin_are_used_up_and_never_traded_back() {
    let h = accounts([96.0, 97.0, 99.0]).await;
    assert_eq!(step(&h).await, "one");
    meter(&h, "one", 100.0);
    assert_eq!(step(&h).await, "two", "first usable account in native order");
    meter(&h, "two", 99.0);
    assert_eq!(step(&h).await, "two");
    meter(&h, "two", 100.0);
    assert_eq!(step(&h).await, "three");
}

#[tokio::test]
async fn two_nearly_full_accounts_do_not_swap() {
    let h = accounts([96.0, 20.0, 99.0]).await;
    assert_eq!(step(&h).await, "two");
    meter(&h, "two", 97.0);
    for _ in 0..3 {
        assert_eq!(step(&h).await, "two");
    }
}

#[tokio::test]
async fn a_full_account_takes_the_first_usable_one_without_asking_further() {
    let h = accounts([100.0, 96.0, 20.0]).await;
    hang(&h, "three");
    promptly(send(&h)).await;
    assert_eq!(active(&h), "two");
    assert_eq!(h.state.lock().unwrap().quota_calls, vec!["acct-one", "acct-two"]);
    // The margin then leads to the account with room.
    h.state.lock().unwrap().quota_hang.clear();
    assert_eq!(step(&h).await, "three");
}

/// Leaves a step check waiting on a usage call for "one" that never answers.
async fn stuck_check(h: &TestHarness) {
    hang(h, "one");
    event(h, "evt_end", "session.step.ended", json!({"sessionID": "ses_1", "finish": "tool-calls"}));
    promptly(async {
        while h.state.lock().unwrap().quota_calls.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    h.state.lock().unwrap().quota_hang.clear();
}

#[tokio::test]
async fn a_send_does_not_wait_for_a_step_check() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    stuck_check(&h).await;
    promptly(send(&h)).await;
    assert_eq!(active(&h), "two");
}

#[tokio::test]
async fn a_refusal_does_not_wait_for_a_step_check() {
    let h = accounts([100.0, 20.0, 20.0]).await;
    stuck_check(&h).await;
    assert_eq!(promptly(refusal(&h)).await["decision"], "retry");
    assert_eq!(active(&h), "two");
}

#[tokio::test]
async fn a_cancelled_call_leaves_the_last_answer() {
    let h = accounts([96.0, 97.0, 20.0]).await;
    h.state.lock().unwrap().needs_auth.insert("three".into());
    after_step(&h.app, &h.endpoint, "ses_1").await;
    h.state.lock().unwrap().needs_auth.clear();
    hang(&h, "one");
    assert!(tokio::time::timeout(Duration::from_secs(1), send(&h)).await.is_err());
    assert_eq!(h.state.lock().unwrap().quota_calls, vec!["acct-one", "acct-two", "acct-one"]);
    after_step(&h.app, &h.endpoint, "ses_1").await;
    assert_eq!(active(&h), "three");
}

#[tokio::test]
async fn a_switch_whose_confirmation_was_lost_is_still_ours() {
    let h = accounts([96.0, 20.0, 20.0]).await;
    h.state.lock().unwrap().activate_status = Status::ACCEPTED;
    assert_eq!(step(&h).await, "two");
    h.state.lock().unwrap().activate_status = Status::NO_CONTENT;
    event(&h, "evt_two", "credential.switched", json!({"integrationID": "openai", "credentialID": "two"}));
    meter(&h, "two", 96.0);
    meter(&h, "one", 20.0);
    assert_eq!(step(&h).await, "one");
}

#[tokio::test]
async fn a_step_end_in_a_native_workspace_starts_no_check() {
    let h = accounts([96.0, 20.0, 20.0]).await;
    h.app.provider_usage.accounts.observe_event(
        &h.app,
        &h.endpoint,
        &json!({
            "id": "evt_end",
            "type": "session.step.ended",
            "location": {"directory": h.directory, "workspaceID": "wrk_1"},
            "data": {"sessionID": "ses_1", "finish": "tool-calls"}
        }),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.state.lock().unwrap().calls.is_empty());
}

/// Puts `sessions` in a turn on the provider.
fn at_work(h: &TestHarness, sessions: &[&str]) {
    for id in sessions {
        let started = json!({"sessionID": id, "model": {"providerID": "openai", "id": "model-1"}});
        event(h, &format!("evt_start_{id}"), "session.step.started", started);
    }
}

#[tokio::test]
async fn three_conversations_at_work_lower_the_margin_for_both_accounts() {
    let h = accounts([91.0, 92.0, 99.0]).await;
    at_work(&h, &["ses_1", "ses_2"]);
    assert_eq!(step(&h).await, "one");
    at_work(&h, &["ses_3"]);
    // "two" is past the lower margin too: moving there would trade back and forth.
    assert_eq!(step(&h).await, "one");
    meter(&h, "two", 89.0);
    assert_eq!(step(&h).await, "two");

    let h = accounts([91.0, 20.0, 20.0]).await;
    at_work(&h, &["ses_1", "ses_2", "ses_3"]);
    event(&h, "evt_done", "session.execution.succeeded", json!({"sessionID": "ses_3"}));
    assert_eq!(step(&h).await, "one", "an ended turn no longer counts");
}

#[tokio::test]
async fn missing_figures_change_nothing() {
    let h = accounts([96.0, 20.0, 20.0]).await;
    h.state.lock().unwrap().quota_responses.remove("acct-two");
    h.state.lock().unwrap().quota_responses.remove("acct-three");
    assert_eq!(step(&h).await, "one");
}

#[tokio::test]
async fn a_user_choice_past_the_margin_is_kept_until_the_account_is_full() {
    let h = accounts([20.0, 97.0, 20.0]).await;
    pick_by_hand(&h, "evt_two", "two");
    assert_eq!(step(&h).await, "two");
    meter(&h, "two", 99.0);
    assert_eq!(step(&h).await, "two");
    meter(&h, "two", 100.0);
    assert_eq!(step(&h).await, "one");

    // Chosen while it had room, the account is left at the margin like any other.
    meter(&h, "two", 20.0);
    pick_by_hand(&h, "evt_two_again", "two");
    assert_eq!(step(&h).await, "two");
    meter(&h, "two", 97.0);
    assert_eq!(step(&h).await, "one");
}

#[tokio::test]
async fn a_running_turn_reads_each_account_once_a_minute() {
    let h = accounts([96.0, 97.0, 98.0]).await;
    after_step(&h.app, &h.endpoint, "ses_1").await;
    after_step(&h.app, &h.endpoint, "ses_1").await;
    let mut calls = h.state.lock().unwrap().quota_calls.clone();
    calls.sort();
    assert_eq!(calls, vec!["acct-one", "acct-three", "acct-two"]);
}

#[tokio::test]
async fn nothing_is_read_with_auto_select_off() {
    let h = setup_harness("openai", "openai", vec![codex_entry("one", true, "default")]).await;
    event(&h, "evt_end", "session.step.ended", json!({"sessionID": "ses_1", "finish": "tool-calls"}));
    after_step(&h.app, &h.endpoint, "ses_1").await;
    assert!(h.state.lock().unwrap().calls.is_empty());
    assert!(h.state.lock().unwrap().quota_calls.is_empty());
}

#[tokio::test]
async fn a_step_end_event_switches_with_every_project_closed() {
    let h = accounts([96.0, 20.0, 20.0]).await;
    h.app.inner.lock().unwrap().workspaces.clear();
    event(&h, "evt_end", "session.step.ended", json!({"sessionID": "ses_1", "finish": "tool-calls"}));
    tokio::time::timeout(Duration::from_secs(10), async {
        while active(&h) != "two" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_refusal_of_the_step_sent_before_the_switch_does_not_switch_again() {
    let h = accounts([96.0, 20.0, 20.0]).await;
    let sent = crate::shared::now_ms();
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(step(&h).await, "two");
    // Reported after the switch, but dispatched before it.
    let started = json!({"sessionID": "ses_1", "started": sent, "model": {"providerID": "openai", "id": "model-1"}});
    event(&h, "evt_start", "session.step.started", started);
    assert_eq!(refusal(&h).await["decision"], "retry");
    assert_eq!(active(&h), "two");
}
