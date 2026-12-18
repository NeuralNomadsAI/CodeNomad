use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::Request,
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use futures_util::StreamExt;
use serde_json::json;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{DropSignal, Harness, test_client};

#[tokio::test]
async fn synthesize_stream_relays_binary_audio_redacts_errors_and_cancels_upstream() {
    let secret = "tts-credential-sentinel";
    let mode: Arc<Mutex<&'static str>> = Arc::new(Mutex::new("binary"));
    let entered_hook: Arc<Mutex<Option<Arc<Notify>>>> = Arc::new(Mutex::new(None));
    let dropped_hook: Arc<Mutex<Option<Arc<Notify>>>> = Arc::new(Mutex::new(None));
    let redirect_hits = Arc::new(AtomicUsize::new(0));

    let r_hits = redirect_hits.clone();
    let redirect_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_addr = redirect_listener.local_addr().unwrap();
    let redirect_task = tokio::spawn(async move {
        let router = Router::new().fallback(any(move || {
            let hits = r_hits.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                Status::OK
            }
        }));
        axum::serve(redirect_listener, router).await.unwrap();
    });

    let m_ref = mode.clone();
    let e_ref = entered_hook.clone();
    let d_ref = dropped_hook.clone();
    let redirect_target = format!("http://{redirect_addr}/steal");
    let upstream_router = Router::new().fallback(any(move |req: Request| {
        let mode = m_ref.clone();
        let entered_hook = e_ref.clone();
        let dropped_hook = d_ref.clone();
        let redirect_target = redirect_target.clone();
        async move {
            assert_eq!(req.uri().path(), "/v1/audio/speech");
            let auth = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
            assert_eq!(auth, format!("Bearer {secret}"));
            let _ = axum::body::to_bytes(req.into_body(), 64 * 1024).await.unwrap();
            let cur = *mode.lock().unwrap();
            match cur {
                "binary" => Response::builder()
                    .status(Status::OK)
                    .header(header::CONTENT_TYPE, "audio/wav")
                    .body(Body::from(vec![0u8, 128u8, 255u8]))
                    .unwrap(),
                "no_content" => Status::NO_CONTENT.into_response(),
                "reset_content" => Status::RESET_CONTENT.into_response(),
                "redirect" => Response::builder()
                    .status(Status::TEMPORARY_REDIRECT)
                    .header(header::LOCATION, redirect_target)
                    .body(Body::empty())
                    .unwrap(),
                "echo_secret" => (Status::BAD_REQUEST, Json(json!({"error": {"message": secret}}))).into_response(),
                "stall_before_headers" => {
                    let _drop_guard = DropSignal(dropped_hook.lock().unwrap().clone());
                    if let Some(n) = entered_hook.lock().unwrap().clone() {
                        n.notify_one();
                    }
                    std::future::pending::<()>().await;
                    Status::OK.into_response()
                }
                "partial_stream" => {
                    let drop_notify = dropped_hook.lock().unwrap().clone();
                    let body = Body::from_stream(async_stream::stream! {
                        let _drop_guard = DropSignal(drop_notify);
                        yield Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"audio"));
                        std::future::pending::<()>().await;
                    });
                    Response::builder()
                        .status(Status::OK)
                        .header(header::CONTENT_TYPE, "audio/mpeg")
                        .body(body)
                        .unwrap()
                }
                _ => Status::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
    }));
    let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up_listener.local_addr().unwrap();
    let up_task = tokio::spawn(async move { axum::serve(up_listener, upstream_router).await.unwrap() });

    let h = Harness::new(
        "speech-tts",
        Some(&format!("server:\n  speech: {{apiKey: {secret}, baseUrl: 'http://{up_addr}/v1', ttsModel: test-tts}}\n")),
        false,
    );
    let cancel = CancellationToken::new();
    let (base, server) = h.serve_local(cancel.clone()).await;
    let client = test_client();

    // 1. Binary audio passthrough with provider Content-Type and Cache-Control: no-store.
    let res = client
        .post(format!("{base}/api/speech/synthesize/stream"))
        .json(&json!({"text": "Hello world", "format": "wav"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), Status::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "audio/wav");
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(res.bytes().await.unwrap().as_ref(), &[0u8, 128u8, 255u8]);

    // 2. Removed `/api/speech/synthesize` returns 404.
    assert_eq!(
        client
            .post(format!("{base}/api/speech/synthesize"))
            .json(&json!({"text": "Hello"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );

    // 3. Input validation (400) and credential redaction on upstream failure (502).
    for bad in [json!({"text": "   "}), json!({"text": "ok", "format": "flac"})] {
        assert_eq!(
            client.post(format!("{base}/api/speech/synthesize/stream")).json(&bad).send().await.unwrap().status(),
            Status::BAD_REQUEST
        );
    }
    *mode.lock().unwrap() = "echo_secret";
    let err_res = client
        .post(format!("{base}/api/speech/synthesize/stream"))
        .json(&json!({"text": "fixture"}))
        .send()
        .await
        .unwrap();
    assert_eq!(err_res.status(), Status::BAD_GATEWAY);
    assert!(!err_res.text().await.unwrap().contains(secret));

    // 3b. Upstream 204/205 empty-body responses and cross-origin redirects return 502.
    for upstream_mode in ["no_content", "reset_content", "redirect"] {
        *mode.lock().unwrap() = upstream_mode;
        assert_eq!(
            client
                .post(format!("{base}/api/speech/synthesize/stream"))
                .json(&json!({"text": "fixture"}))
                .send()
                .await
                .unwrap()
                .status(),
            Status::BAD_GATEWAY,
            "mode {upstream_mode}"
        );
    }
    assert_eq!(redirect_hits.load(Ordering::SeqCst), 0, "TTS cross-origin redirect must not be followed");

    // 4. Disconnecting before headers closes the upstream provider request.
    *mode.lock().unwrap() = "stall_before_headers";
    let (entered, dropped) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    *entered_hook.lock().unwrap() = Some(entered.clone());
    *dropped_hook.lock().unwrap() = Some(dropped.clone());
    let req_client = client.clone();
    let req_url = format!("{base}/api/speech/synthesize/stream");
    let req_task = tokio::spawn(async move {
        let _ = req_client.post(req_url).json(&json!({"text": "Classic summary"})).send().await;
    });
    tokio::time::timeout(Duration::from_secs(10), entered.notified()).await.unwrap();
    req_task.abort();
    tokio::time::timeout(Duration::from_secs(10), dropped.notified()).await.unwrap();

    // 5. Revoking principal mid-stream closes the upstream provider stream after the first chunk.
    *mode.lock().unwrap() = "partial_stream";
    let dropped_mid = Arc::new(Notify::new());
    *dropped_hook.lock().unwrap() = Some(dropped_mid.clone());
    let res = client
        .post(format!("{base}/api/speech/synthesize/stream"))
        .json(&json!({"text": "Streaming summary"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), Status::OK);
    let mut stream = res.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(10), stream.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(first.as_ref(), b"audio");
    cancel.cancel();
    // Next read fails or terminates because stream aborted, and upstream drops cleanly.
    let next_chunk = tokio::time::timeout(Duration::from_secs(10), stream.next()).await.unwrap();
    assert!(next_chunk.is_none() || next_chunk.unwrap().is_err());
    tokio::time::timeout(Duration::from_secs(10), dropped_mid.notified()).await.unwrap();

    server.abort();
    up_task.abort();
    redirect_task.abort();
}
