//! The proof apart from the requests that wait for it.
use super::{FileIdentity, RouteHarness, SessionReply, seed_default};
use crate::sessions::history::{WINDOW_POOL_TEST_LOCK, native::proof};
use serde_json::{Value, json};
use std::{sync::atomic::Ordering::Relaxed, time::Duration};
use tokio::time::Instant;

async fn prove(h: &RouteHarness, limit: u64) -> Result<(), &'static str> {
    let endpoint = h.app.native.endpoint().unwrap();
    let file_id = FileIdentity::read(&h.canonical_db).unwrap();
    let deadline = Instant::now() + Duration::from_secs(limit);
    proof::ensure(&h.app, &endpoint, &h.ep_key, &h.canonical_db, &file_id, deadline).await
}

async fn harness(label: &str) -> RouteHarness {
    RouteHarness::start(label, seed_default, vec![SessionReply { updated: 200, revert: None }]).await
}

#[tokio::test]
async fn a_write_slower_than_its_request_is_made_once_and_found_by_the_next() {
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    let h = harness("slow-proof").await;
    h.state.write_takes.store(5000, Relaxed);
    assert_eq!(prove(&h, 1).await, Err("proof_timeout"));
    assert_eq!(prove(&h, 30).await, Ok(()));
    assert_eq!(h.state.proof_writes.load(Relaxed), 1);
}

#[tokio::test]
async fn a_server_writing_at_the_same_moment_costs_one_more_write() {
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    let h = harness("overtaken-proof").await;
    // Its value covers ours twice: the second time is refused, and the next request starts again.
    h.state.overtaking.store(2, Relaxed);
    assert_eq!(prove(&h, 30).await, Err("database_not_proven"));
    assert_eq!(h.state.proof_writes.load(Relaxed), 4, "two of ours, two of theirs");
    // Once: the value written again is the one read back.
    h.state.overtaking.store(1, Relaxed);
    assert_eq!(prove(&h, 30).await, Ok(()));
    assert_eq!(h.state.proof_writes.load(Relaxed), 7);
}

#[tokio::test]
async fn without_a_plugin_a_window_waits_for_a_proof_slower_than_three_seconds() {
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    let h = harness("proof-without-plugin").await;
    h.state.write_takes.store(3500, Relaxed);
    let body = json!({ "sessionID": "ses_1", "target": { "kind": "latest" } });
    let reply = h.client.post(format!("{}/window", h.base)).json(&body).send().await.unwrap();
    assert_eq!(reply.json::<Value>().await.unwrap()["messages"][0]["text"], "hello native");
}
