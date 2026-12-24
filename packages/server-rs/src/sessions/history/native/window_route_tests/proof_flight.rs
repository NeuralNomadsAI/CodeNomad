//! The proof apart from the requests that wait for it.
use super::{FileIdentity, RouteHarness, SessionReply, seed_default};
use crate::sessions::history::{
    WINDOW_POOL_TEST_LOCK,
    native::{
        binding::{Candidate, candidates},
        proof,
    },
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::atomic::Ordering::Relaxed, time::Duration};
use tokio::time::Instant;

async fn prove(h: &RouteHarness, limit: u64) -> Result<(), &'static str> {
    let endpoint = h.app.native.endpoint().unwrap();
    let file_id = FileIdentity::read(&h.canonical_db).unwrap();
    let deadline = Instant::now() + Duration::from_secs(limit);
    proof::ensure(&h.app, &endpoint, &h.ep_key, &h.canonical_db, &file_id, deadline).await
}

async fn pick(h: &RouteHarness, files: (Candidate, Candidate), limit: u64) -> Result<PathBuf, &'static str> {
    let endpoint = h.app.native.endpoint().unwrap();
    let deadline = Instant::now() + Duration::from_secs(limit);
    let found = proof::of_two(&h.app, &endpoint, &h.ep_key, files.0, files.1, deadline).await;
    found.map(|file| file.path)
}

/// The usual database and the one `OPENCODE_DB` names, which the daemon writes.
fn two_databases(h: &RouteHarness) -> (Candidate, Candidate) {
    let data = h.canonical_db.with_file_name("data");
    let usual = data.join("opencode").join("opencode.db");
    std::fs::create_dir_all(usual.parent().unwrap()).unwrap();
    std::fs::copy(&h.canonical_db, &usual).unwrap();
    let env = vec![("XDG_DATA_HOME".to_owned(), data.to_str().unwrap().to_owned())];
    let (usual, named) = candidates(env, h.canonical_db.to_str().map(str::to_owned), "latest").unwrap();
    (usual, named.unwrap())
}

#[tokio::test]
async fn of_two_databases_the_proof_picks_the_daemons_whatever_their_order() {
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    for (label, reversed) in [("two-databases", false), ("two-databases-reversed", true)] {
        let h = harness(label).await;
        let (usual, named) = two_databases(&h);
        let files = if reversed { (named, usual) } else { (usual, named) };
        assert_eq!(pick(&h, files, 30).await, Ok(h.canonical_db.clone()), "{label}");
    }
}

#[tokio::test]
async fn of_two_databases_a_proof_slower_than_its_request_is_found_by_the_next() {
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    let h = harness("two-databases-slow").await;
    h.state.write_takes.store(5000, Relaxed);
    // Both laid out before the write: a copy made after it would hold the value too.
    let (first, next) = (two_databases(&h), two_databases(&h));
    assert_eq!(pick(&h, first, 1).await, Err("proof_timeout"));
    assert_eq!(pick(&h, next, 30).await, Ok(h.canonical_db.clone()));
    assert_eq!(h.state.proof_writes.load(Relaxed), 1);
}
#[tokio::test]
async fn a_write_never_answered_is_given_up_and_the_next_request_writes_again() {
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    let h = harness("lost-proof").await;
    h.state.write_takes.store(3_600_000, Relaxed);
    let time_passes = async {
        while h.state.proof_writes.load(Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
        tokio::time::pause();
        tokio::time::advance(proof::PROOF_LIMIT).await;
        tokio::time::resume();
    };
    let (outcome, ()) = tokio::join!(prove(&h, 60), time_passes);
    assert_eq!(outcome, Err("proof_expired"));
    h.state.write_takes.store(0, Relaxed);
    assert_eq!(prove(&h, 30).await, Ok(()));
    assert_eq!(h.state.proof_writes.load(Relaxed), 2);
}

#[tokio::test]
async fn windows_waiting_for_a_proof_hold_no_navigation_slot() {
    let _pool_guard = WINDOW_POOL_TEST_LOCK.lock().await;
    let h = harness("proof-slots").await;
    h.state.write_takes.store(5000, Relaxed);
    let window = |session: &str| {
        let body = json!({ "sessionID": session, "target": { "kind": "latest" } });
        let request = h.client.post(format!("{}/window", h.base)).json(&body);
        async move { request.send().await.unwrap().json::<Value>().await.unwrap() }
    };
    let other = async {
        while h.state.proof_writes.load(Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        tokio::time::timeout(Duration::from_secs(3), window("ses_plugin")).await
    };
    let (first, second, other) = tokio::join!(window("ses_1"), window("ses_1"), other);
    let other = other.expect("a slot is free");
    assert_eq!(other["messages"][0]["text"], "from-plugin-fallback", "{other}");
    assert_eq!(first["messages"][0]["text"], "hello native", "{first}");
    assert_eq!(second["messages"][0]["text"], "hello native", "{second}");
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
