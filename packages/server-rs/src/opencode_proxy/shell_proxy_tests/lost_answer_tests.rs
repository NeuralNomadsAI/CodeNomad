//! OpenCode takes a request and the connection closes before its answer.
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::Bytes,
    extract::{Request, State},
    http::StatusCode as Status,
    response::IntoResponse,
    routing::any,
};
use serde_json::Value;

use super::{Harness, fake_native};
use crate::opencode_proxy as proxy;

/// Relays one input to a daemon that drops the first one it receives, and reports the
/// answer, every body the daemon received and the messages it holds.
async fn lose_first_answer(label: &str, action: &str, body: &str) -> (Status, Vec<Bytes>, HashSet<String>) {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new(label).await;
    let path = format!("/api/session/ses_shell_owned/{action}");
    let received = Arc::new(Mutex::new(Vec::<Bytes>::new()));
    let messages = Arc::new(Mutex::new(HashSet::<String>::new()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let router = Router::new().fallback(any({
        let (native, target, received, messages) = (h.native.clone(), path.clone(), received.clone(), messages.clone());
        move |request: Request| {
            let (native, target, received, messages) =
                (native.clone(), target.clone(), received.clone(), messages.clone());
            async move {
                if request.uri().path() != target {
                    return fake_native(State(native), request).await;
                }
                let body = axum::body::to_bytes(request.into_body(), 4096).await.unwrap();
                let id = serde_json::from_slice::<Value>(&body).unwrap()["id"].as_str().map(str::to_owned);
                let first = {
                    let mut log = received.lock().unwrap();
                    log.push(body);
                    // OpenCode keeps one message per ID; a request without one is always new.
                    messages.lock().unwrap().insert(id.unwrap_or_else(|| log.len().to_string()));
                    log.len() == 1
                };
                // A panicking handler closes its connection without writing a response.
                assert!(!first, "fixture: the answer is lost");
                Status::OK.into_response()
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let request = h.post_req(&path, None, Some("application/json"), Some(body.as_bytes().to_vec()), None);
    let status = match proxy::relay(State(h.app.clone()), request).await {
        Ok(response) => response.status(),
        Err(error) => error.0,
    };
    server.abort();
    let received = received.lock().unwrap().clone();
    let messages = messages.lock().unwrap().clone();
    (status, received, messages)
}

#[tokio::test]
async fn a_prompt_with_an_id_is_sent_again_and_stays_one_message() {
    let (status, received, messages) =
        lose_first_answer("lost-prompt", "prompt", r#"{"id":"msg_lost","text":"hi"}"#).await;
    assert_eq!(status, Status::OK);
    assert_eq!(received.len(), 2);
    assert_eq!(received[0], received[1]);
    assert_eq!(messages, HashSet::from(["msg_lost".to_owned()]));
}

#[tokio::test]
async fn an_input_opencode_cannot_recognise_is_sent_once() {
    for (label, action, body) in [
        ("lost-anonymous", "prompt", r#"{"text":"hi"}"#),
        ("lost-shell", "shell", r#"{"id":"msg_lost","command":"pwd"}"#),
    ] {
        let (status, received, _) = lose_first_answer(label, action, body).await;
        assert_eq!(status, Status::BAD_GATEWAY, "{label}");
        assert_eq!(received.len(), 1, "{label}");
    }
}
