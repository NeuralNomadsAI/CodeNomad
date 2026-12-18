use std::sync::Mutex;

use axum::http::HeaderMap;
use reqwest::Url;
use tokio_util::sync::CancellationToken;

use super::super::{
    Generation, Lane, PROOF,
    credentials::{Destination, normalize},
    proof, sound_proof,
};

#[test]
fn queued_operations_keep_their_revocable_destination_generation() {
    let lane = Lane::default();
    let a = Destination {
        origin: Url::parse("http://a.test/").unwrap(),
        skip: false,
        tls_pin: None,
        ssh: Some("a".into()),
    };
    let b = Destination { origin: Url::parse("http://b.test/").unwrap(), ..a.clone() };
    let staged = lane.admit(None).unwrap();
    lane.revoke(|target| target == Some(&a));
    assert!(staged.is_cancelled());
    let first = lane.admit(Some(&a)).unwrap();
    let queued = lane.admit(Some(&a)).unwrap();
    lane.revoke(|target| target == Some(&b));
    assert!(first.is_cancelled() && queued.is_cancelled());
    let removed = lane.admit(Some(&a)).unwrap();
    lane.revoke(|target| target.is_none());
    assert!(removed.is_cancelled());
    let fresh = lane.admit(None).unwrap();
    let forgetting = lane.forget();
    assert!(fresh.is_cancelled() && lane.admit(Some(&a)).is_none());
    drop(forgetting);
    assert!(!lane.admit(Some(&a)).unwrap().is_cancelled());
}

#[test]
fn saved_origins_and_proofs_retain_their_exact_scope() {
    assert_eq!(normalize("HTTPS://127.0.0.1:3000/").unwrap().as_str(), "https://127.0.0.1:3000/");
    for input in [
        "https://localhost/.",
        "https://localhost?",
        "https://localhost#",
        "https://user@localhost",
        "https://localhost\\path",
        "https://*.localhost",
        "file:///C:/test",
    ] {
        assert!(normalize(input).is_none(), "{input}");
    }
    assert!(sound_proof(&"x".repeat(43)));
    assert!(!sound_proof("bootstrap"));
    let mut headers = HeaderMap::new();
    headers.append(PROOF, "bootstrap".parse().unwrap());
    headers.append(PROOF, "other".parse().unwrap());
    assert_eq!(proof(&headers), None);
}

#[test]
fn detach_cancels_existing_transfers_only() {
    let signal = CancellationToken::new();
    let g = Generation {
        id: "fixture".into(),
        origin: normalize("https://127.0.0.1:3000").unwrap(),
        skip_tls: false,
        tls_pin: None,
        proof: "x".repeat(43),
        server: "fixture".into(),
        identity: [0; 32],
        transfers: Mutex::new(signal.child_token()),
        signal,
        cookie: Mutex::new(None),
        ssh: None,
        forward: Mutex::new(None),
    };
    let first = g.preview_lifetime();
    g.detach();
    assert!(first.is_cancelled());
    let second = g.preview_lifetime();
    assert!(!second.is_cancelled());
    g.signal.cancel();
    assert!(second.is_cancelled());
}
