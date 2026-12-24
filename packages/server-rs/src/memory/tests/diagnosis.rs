use super::{Scope, decide, entry, memory_app, model, routes, temp, yaml};
use crate::memory::store::{Mutation, Namespace, Store};
use axum::{Json, Router, routing::get};
use serde_json::json;
use std::fs;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn quoted_title_round_trips_at_the_code_point_limit() {
    for prefix in ["xx", "#x"] {
        let note = entry("note", &format!("{prefix}{}", "😀".repeat(58)), "Body");
        let encoded = yaml::encode_entry(&note).unwrap();
        let actual = yaml::decode_entry(&encoded);
        assert_eq!(actual.as_ref(), Ok(&note), "encoded header: {encoded}");
    }
}

#[test]
fn folded_title_preserves_unicode_separators() {
    let mut failures = Vec::new();
    for separator in ['\u{00a0}', '\u{2028}', '\u{2029}'] {
        let note = entry("note", &format!("{} {separator}", "😀".repeat(39)), "Body");
        let encoded = yaml::encode_entry(&note).unwrap();
        let actual = yaml::decode_entry(&encoded);
        if actual.as_ref() != Ok(&note) {
            failures.push(format!("U+{:04X}: {actual:?}", separator as u32));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn first_memory_needs_no_dictionary_comparison() {
    let content = json!({"title":"Build", "type":"fact", "text":"日本語のテキスト"});
    let other = entry("other", "Other", "alpha bravo charlie delta");
    let comparison = decide(Scope::Global, &[other], content.clone(), None);
    assert_eq!(comparison.unwrap_err().code, model::Code::Invalid);
    let existing = entry("note", "Build", "Saved");
    let edited = decide(Scope::Global, &[existing], content.clone(), None).unwrap();
    assert_eq!(edited.text, "日本語のテキスト");
    let first = decide(Scope::Global, &[], content, None).expect("no existing entry to compare");
    assert_eq!(first.text, "日本語のテキスト");
}

#[tokio::test]
async fn committed_title_keeps_the_whole_scope_readable() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("quoted-title");
    let store = Store::new(&base);
    let save = |note| move |_| async move { Ok(Mutation::Save(note, ())) };
    let witness = entry("a", "Witness", "Saved");
    store.mutate(&Namespace::Global, None, save(witness.clone())).await.unwrap();
    let title = format!("#x{}", "😀".repeat(58));
    let quoted = entry("b", &title, "Body");
    store.mutate(&Namespace::Global, None, save(quoted.clone())).await.unwrap();
    let result = store.list(&Namespace::Global, None).await;
    let committed = store.is_committed(&Namespace::Global, &witness).await.unwrap();
    let quoted_committed = store.is_committed(&Namespace::Global, &quoted).await.unwrap();
    fs::remove_dir_all(base).unwrap();
    assert!(committed);
    assert!(quoted_committed);
    assert_eq!(result.expect("both writes succeeded"), [witness, quoted]);
}

#[tokio::test]
async fn cleanup_availability_requires_the_same_repository_layout_as_saving() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("cleanup-layout");
    let store = Store::new(&base);
    let note = entry("note", "Note", "Saved");
    let seed = note.clone();
    store.mutate(&Namespace::Global, None, move |_| async move { Ok(Mutation::Save(seed, ())) }).await.unwrap();
    assert!(store.cleanup_writable(&Namespace::Global, None).await);
    fs::write(store.directory.join(".git/commondir"), ".\n").unwrap();
    let offered = store.cleanup_writable(&Namespace::Global, None).await;
    let write = store.mutate(&Namespace::Global, None, move |_| async move { Ok(Mutation::Save(note, ())) }).await;
    fs::remove_dir_all(base).unwrap();
    assert_eq!(write.unwrap_err().code, model::Code::Conflict);
    assert!(!offered, "cleanup offered for a repository refusing writes");
}

#[tokio::test]
async fn a_replaced_native_endpoint_requalifies_instruction_support_before_event_reconnect() {
    let base = temp("instruction-reconnect");
    let first = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = memory_app(&base, crate::opencode::Native::test_connection(first.local_addr().unwrap()));
    app.inner.lock().unwrap().generation = u64::MAX;
    let replacement = second.local_addr().unwrap();
    let absent = Router::new().route("/openapi.json", get(|| async { Json(json!({"openapi":"3.1.0","paths":{}})) }));
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let unavailable = Router::new().route(
        "/openapi.json",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { axum::http::StatusCode::SERVICE_UNAVAILABLE }
        }),
    );
    let a = tokio::spawn(async move { axum::serve(first, absent).await.unwrap() });
    let b = tokio::spawn(async move { axum::serve(second, unavailable).await.unwrap() });
    let original = routes::prepare_with_enabled(&app, "ses_fixture", true).await;
    app.native.replace_test_endpoint(replacement);
    let context = routes::prepare_with_enabled(&app, "ses_fixture", true).await;
    let hits = calls.load(Ordering::SeqCst);
    let refreshed = routes::prepare_with_enabled(&app, "ses_fixture", true).await;
    drop(app);
    a.abort();
    b.abort();
    let _ = tokio::join!(a, b);
    let _ = fs::remove_dir_all(base);
    assert_eq!(original, json!({"supported":false}));
    assert_eq!(refreshed, json!({"supported":true,"value":null}));
    assert_eq!(calls.load(Ordering::SeqCst), hits + 1);
    assert_eq!((context, hits), (refreshed, 1), "replacement must requalify before event reconnection");
}

#[tokio::test]
async fn instruction_support_ignores_replies_from_a_retired_connection_or_generation() {
    let base = temp("instruction-inflight");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    let original = app.native.endpoint().unwrap();
    let generation = app.inner.lock().unwrap().generation;
    let changing = app.clone();
    let router = Router::new().route(
        "/openapi.json",
        get(move || {
            let mut state = changing.inner.lock().unwrap();
            if state.generation == generation {
                state.generation += 1;
            } else {
                changing.native.replace_test_endpoint(address);
            }
            async { Json(json!({"openapi":"3.1.0","paths":{}})) }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let after_reconnect = routes::prepare_with_enabled(&app, "ses_fixture", true).await;
    let after_replacement = routes::prepare_with_enabled(&app, "ses_fixture", true).await;
    server.abort();
    let _ = server.await;
    let _ = fs::remove_dir_all(base);
    assert_eq!(app.inner.lock().unwrap().generation, generation + 1);
    assert!(!app.native.current(&original));
    assert_eq!(after_reconnect, json!({"supported":true,"value":null}));
    assert_eq!(after_replacement, after_reconnect);
}
